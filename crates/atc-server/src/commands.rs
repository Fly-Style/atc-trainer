pub(crate) mod airborne;
mod flight_path;
pub(crate) mod ground;
mod lifecycle;
pub(crate) mod pattern;
pub(crate) mod runway;
mod student_marks;
pub(crate) mod transfers;

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use atc_shared::ground::GroundState;
use atc_shared::ids::{AircraftId, SessionId};
use atc_shared::protocol::{ClientEvent, StudentCommand, TrainerCommand};
use atc_shared::session::StudentPosition;

use crate::app::AppState;
use crate::auth::TokenSubject;
use crate::error::AppError;
use crate::logging::{LogActor, PhaseChangeRecord, PositionEvent};
use crate::phase::{AircraftPhase, AircraftTelemetry};
use crate::sessions::{lock_session, publish_session_events, SessionRecord};

pub fn handle_client_event(
    state: &AppState,
    session_id: &SessionId,
    subject: &TokenSubject,
    event: ClientEvent,
) -> Result<(), AppError> {
    let arc = state
        .registry
        .get(session_id)
        .ok_or(AppError::SessionNotFound)?;
    match (subject, event) {
        (TokenSubject::Trainer { trainer_id }, ClientEvent::TrainerCommand(env)) => {
            handle_trainer_command(&arc, trainer_id.as_str(), env.command)
        }
        (TokenSubject::Student { .. }, ClientEvent::StudentCommand(env)) => {
            handle_student_command(&arc, env.command)
        }
        (TokenSubject::Trainer { .. }, ClientEvent::StudentCommand(_))
        | (TokenSubject::Student { .. }, ClientEvent::TrainerCommand(_)) => Err(AppError::Forbidden),
    }
}

pub(super) enum CommandLog {
    Text {
        callsign: Option<String>,
        message: Cow<'static, str>,
    },
    Position {
        position: StudentPosition,
        event: PositionEvent,
    },
}

fn on_session(
    arc: &Arc<Mutex<SessionRecord>>,
    actor: LogActor,
    apply: impl FnOnce(&mut SessionRecord) -> Result<CommandLog, AppError>,
) -> Result<(), AppError> {
    let (log, entry) = {
        let mut rec = lock_session(arc)?;
        let entry = apply(&mut rec)?;
        (Arc::clone(&rec.log), entry)
    };
    publish_session_events(arc)?;
    match entry {
        CommandLog::Text { callsign, message } => {
            log.write_command(actor, callsign.as_deref(), message);
        }
        CommandLog::Position { position, event } => {
            log.write_position_active(actor, &position, event);
        }
    }
    Ok(())
}

fn on_aircraft(
    arc: &Arc<Mutex<SessionRecord>>,
    actor: LogActor,
    aircraft_id: &AircraftId,
    apply: impl FnOnce(&mut SessionRecord, usize) -> Result<Cow<'static, str>, AppError>,
) -> Result<(), AppError> {
    run_aircraft_command(arc, actor, aircraft_id, false, apply)
}

fn on_flight_aircraft(
    arc: &Arc<Mutex<SessionRecord>>,
    actor: LogActor,
    aircraft_id: &AircraftId,
    apply: impl FnOnce(&mut SessionRecord, usize) -> Result<Cow<'static, str>, AppError>,
) -> Result<(), AppError> {
    run_aircraft_command(arc, actor, aircraft_id, true, apply)
}

fn run_aircraft_command(
    arc: &Arc<Mutex<SessionRecord>>,
    actor: LogActor,
    aircraft_id: &AircraftId,
    require_flight: bool,
    apply: impl FnOnce(&mut SessionRecord, usize) -> Result<Cow<'static, str>, AppError>,
) -> Result<(), AppError> {
    let (log, callsign, message, phase_change) = {
        let mut rec = lock_session(arc)?;
        let idx = if require_flight {
            flight_aircraft_index(&rec, aircraft_id)?
        } else {
            aircraft_index(&rec, aircraft_id)?
        };
        let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
        let message = apply(&mut rec, idx)?;
        let phase_after = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
        let callsign = rec.aircraft[idx].callsign.clone();
        let telemetry = AircraftTelemetry::from(&rec.aircraft[idx].physical);
        let aircraft_id = rec.queue_aircraft_updated(idx);
        let phase_change = (phase_before != phase_after).then(|| PhaseChangeRecord {
            aircraft_id,
            callsign: callsign.clone(),
            from: phase_before,
            to: phase_after,
            telemetry,
        });
        (Arc::clone(&rec.log), callsign, message, phase_change)
    };
    publish_session_events(arc)?;
    log.write_command(actor, Some(&callsign), message);
    if let Some(change) = &phase_change {
        log.write_phase_change(actor, change);
    }
    Ok(())
}

fn on_ground(
    arc: &Arc<Mutex<SessionRecord>>,
    aircraft_id: &AircraftId,
    command: ground::GroundCommand<'_>,
) -> Result<(), AppError> {
    on_aircraft(arc, LogActor::Instructor, aircraft_id, |rec, idx| {
        ground::apply(rec, idx, command)
    })
}

fn handle_trainer_command(
    arc: &Arc<Mutex<SessionRecord>>,
    _actor: &str,
    command: TrainerCommand,
) -> Result<(), AppError> {
    use ground::GroundCommand as G;
    use TrainerCommand as T;

    let i = LogActor::Instructor;
    match command {
        T::SpawnAircraft(payload) => {
            on_session(arc, i, |rec| lifecycle::spawn_aircraft(rec, *payload))
        }
        T::RemoveAircraft { aircraft_id } => {
            on_session(arc, i, |rec| lifecycle::remove_aircraft(rec, aircraft_id))
        }
        T::SetActiveRunway { runway } => {
            on_session(arc, i, |rec| Ok(lifecycle::set_active_runway(rec, runway)))
        }
        T::PauseSession => on_session(arc, i, |rec| Ok(lifecycle::pause_session(rec))),
        T::ResumeSession => on_session(arc, i, |rec| Ok(lifecycle::resume_session(rec))),
        T::SetEmulatedNeighbors { positions } => {
            on_session(arc, i, |rec| transfers::set_emulated_neighbors(rec, &positions))
        }
        T::SetPath { aircraft_id, path } => on_flight_aircraft(arc, i, &aircraft_id, |rec, idx| {
            flight_path::set_path(rec, idx, path)
        }),
        T::LaunchPath { aircraft_id } => {
            on_flight_aircraft(arc, i, &aircraft_id, flight_path::launch_path)
        }
        T::MarkClearanceReceived { aircraft_id } => {
            on_ground(arc, &aircraft_id, G::MarkClearanceReceived)
        }
        T::StartPushback {
            aircraft_id,
            anchor_id,
            facing_deg,
            with_startup,
        } => on_ground(
            arc,
            &aircraft_id,
            G::StartPushback {
                anchor_id: &anchor_id,
                facing_deg,
                with_startup,
            },
        ),
        T::ApproveStartup { aircraft_id } => on_ground(arc, &aircraft_id, G::ApproveStartup),
        T::SetGroundRoute {
            aircraft_id,
            anchor_ids,
        } => on_ground(arc, &aircraft_id, G::SetGroundRoute { anchor_ids: &anchor_ids }),
        T::MoveGroundAircraft { aircraft_id } => on_ground(arc, &aircraft_id, G::MoveGroundAircraft),
        T::StopGroundAircraft { aircraft_id } => on_ground(arc, &aircraft_id, G::StopGroundAircraft),
        T::MarkDepReady { aircraft_id } => on_ground(arc, &aircraft_id, G::MarkDepReady),
        T::MarkShutdown { aircraft_id } => on_ground(arc, &aircraft_id, G::MarkShutdown),
        T::Takeoff { aircraft_id } => on_aircraft(arc, i, &aircraft_id, runway::takeoff),
        T::TakeoffIntoPattern {
            aircraft_id,
            direction,
        } => on_aircraft(arc, i, &aircraft_id, |rec, idx| {
            pattern::takeoff_into_pattern(rec, idx, direction)
        }),
        T::JoinTrafficPattern {
            aircraft_id,
            runway,
            direction,
            join,
        } => on_flight_aircraft(arc, i, &aircraft_id, |rec, idx| {
            pattern::join_traffic_pattern(rec, idx, &runway, direction, join)
        }),
        T::ExtendUpwind { aircraft_id } => {
            on_flight_aircraft(arc, i, &aircraft_id, pattern::extend_upwind)
        }
        T::ExtendDownwind { aircraft_id } => {
            on_flight_aircraft(arc, i, &aircraft_id, pattern::extend_downwind)
        }
        T::OrbitPattern {
            aircraft_id,
            direction,
        } => on_flight_aircraft(arc, i, &aircraft_id, |rec, idx| {
            pattern::orbit_pattern(rec, idx, direction)
        }),
        T::ResumePattern { aircraft_id } => {
            on_flight_aircraft(arc, i, &aircraft_id, pattern::resume_pattern)
        }
        T::DepartTrafficPattern {
            aircraft_id,
            departure,
        } => on_flight_aircraft(arc, i, &aircraft_id, |rec, idx| {
            pattern::depart_traffic_pattern(rec, idx, departure)
        }),
        T::Land {
            aircraft_id,
            anchor_id,
            option,
        } => on_flight_aircraft(arc, i, &aircraft_id, |rec, idx| {
            runway::land(rec, idx, &anchor_id, option)
        }),
        T::TriggerGoAround { aircraft_id } => {
            on_flight_aircraft(arc, i, &aircraft_id, runway::trigger_go_around)
        }
        T::TriggerRejectedTakeoff { aircraft_id } => {
            on_aircraft(arc, i, &aircraft_id, runway::reject_takeoff)
        }
        T::AssignHeading {
            aircraft_id,
            heading_deg,
            turn_direction,
        } => on_flight_aircraft(arc, i, &aircraft_id, |rec, idx| {
            airborne::assign_heading(rec, idx, heading_deg, turn_direction)
        }),
        T::AssignAltitude {
            aircraft_id,
            altitude_ft,
        } => on_flight_aircraft(arc, i, &aircraft_id, |rec, idx| {
            airborne::assign_altitude(rec, idx, altitude_ft)
        }),
        T::AssignSpeed {
            aircraft_id,
            speed_kt,
        } => on_flight_aircraft(arc, i, &aircraft_id, |rec, idx| {
            airborne::assign_speed(rec, idx, speed_kt)
        }),
        T::InitiateInboundTransfer {
            aircraft_id,
            from_position,
        } => on_aircraft(arc, i, &aircraft_id, |rec, idx| {
            transfers::initiate_inbound_transfer(rec, idx, from_position.as_str())
        }),
        T::CancelInboundTransfer { aircraft_id } => {
            on_aircraft(arc, i, &aircraft_id, transfers::cancel_inbound_transfer)
        }
        T::AcceptOutboundTransfer { aircraft_id } => {
            on_aircraft(arc, i, &aircraft_id, transfers::accept_outbound_transfer)
        }
        T::RejectOutboundTransfer { aircraft_id } => {
            on_aircraft(arc, i, &aircraft_id, transfers::reject_outbound_transfer)
        }
    }
}

fn handle_student_command(
    arc: &Arc<Mutex<SessionRecord>>,
    command: StudentCommand,
) -> Result<(), AppError> {
    let s = LogActor::Student;
    match command {
        StudentCommand::SelectPosition { callsign } => {
            on_session(arc, s, |rec| transfers::select_position(rec, callsign.as_str()))
        }
        StudentCommand::AssumeAircraft { aircraft_id } => {
            on_aircraft(arc, s, &aircraft_id, transfers::assume_aircraft)
        }
        StudentCommand::ReleaseAircraft { aircraft_id } => {
            on_aircraft(arc, s, &aircraft_id, transfers::release_aircraft)
        }
        StudentCommand::UpdateAircraft {
            aircraft_id,
            changes,
        } => on_aircraft(arc, s, &aircraft_id, |rec, idx| {
            student_marks::update_aircraft(rec, idx, changes)
        }),
        StudentCommand::AcceptTransfer { aircraft_id } => {
            on_aircraft(arc, s, &aircraft_id, transfers::accept_transfer)
        }
        StudentCommand::RejectTransfer { aircraft_id } => {
            on_aircraft(arc, s, &aircraft_id, transfers::reject_transfer)
        }
        StudentCommand::InitiateTransfer {
            aircraft_id,
            target_position,
        } => on_aircraft(arc, s, &aircraft_id, |rec, idx| {
            transfers::initiate_outbound_transfer(rec, idx, target_position.as_str())
        }),
        StudentCommand::CancelTransfer { aircraft_id } => {
            on_aircraft(arc, s, &aircraft_id, transfers::cancel_outbound_transfer)
        }
    }
}

fn flight_aircraft_index(rec: &SessionRecord, aircraft_id: &AircraftId) -> Result<usize, AppError> {
    let idx = aircraft_index(rec, aircraft_id)?;
    if rec.aircraft[idx].physical.ground_state != GroundState::Flight {
        return Err(AppError::BadRequest(
            "Command requires an aircraft in flight".into(),
        ));
    }
    Ok(idx)
}

pub(super) fn aircraft_index(
    rec: &SessionRecord,
    aircraft_id: &AircraftId,
) -> Result<usize, AppError> {
    rec.aircraft
        .iter()
        .position(|aircraft| aircraft.aircraft_id == *aircraft_id)
        .ok_or(AppError::AircraftNotFound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logging::SessionLog;
    use atc_shared::aircraft::{FlightPath, LabelControlState, MovementMode, StudentStatus};
    use atc_shared::ids::{PositionId, SectorId, SessionHash, SessionId, TrainerId};
    use atc_shared::protocol::{ServerEvent, StudentAircraftChanges};
    use atc_shared::role::StudentPositionType;
    use atc_shared::session::{
        ConnectionState, SessionCatalog, SessionStatus, StudentPosition, TrainerInfo,
    };
    use std::sync::Arc;
    use tokio::sync::broadcast;

    pub(super) fn sample_record(position_type: StudentPositionType) -> Arc<Mutex<SessionRecord>> {
        let (broadcaster, _) = broadcast::channel(8);
        Arc::new(Mutex::new(SessionRecord {
            catalog: SessionCatalog::default(),
            runways: atc_shared::runway::RunwayCatalog::default(),
            motions: Default::default(),
            session_id: SessionId::new("sess_t"),
            session_hash: SessionHash::new("join-T"),
            name: "test".into(),
            status: SessionStatus::Running,
            sector_id: SectorId::new("airport_v1"),
            sector_name: "Training Airport".into(),
            airport_icao: Some("AAAA".into()),
            emulated_neighbors: Vec::new(),
            student_position: Some(StudentPosition {
                position_id: PositionId::new("pos_t"),
                position_type,
                position_callsign: None,
                frequency_mhz: None,
                occupied: true,
                connection_state: ConnectionState::Connected,
            }),
            trainers: vec![TrainerInfo {
                trainer_id: TrainerId::new("tr_t"),
                connected: true,
            }],
            aircraft: {
                let file = atc_shared::scenario::ScenarioFile::from_toml_str(include_str!(
                    "../../../docs/scenario-gnd-36-medium.toml"
                ))
                .unwrap();
                let mut aircraft = crate::scenario::resolve_standalone_scenario(&file)
                    .unwrap()
                    .aircraft
                    .swap_remove(1);
                aircraft.aircraft_id = AircraftId::new("ac_t");
                aircraft.student.assigned_runway = Some("18".into());
                vec![aircraft]
            },
            active_runway: "18".into(),
            metar: String::new(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            revision: 1,
            broadcaster,
            log: Arc::new(SessionLog::new(SessionId::new("sess_t"), None).expect("log")),
            sim_task: None,
            events: Default::default(),
            position_track_elapsed_secs: 0.0,
        }))
    }

    #[test]
    fn delayed_aircraft_update_is_delivered_before_later_removal() {
        let arc = sample_record(StudentPositionType::Gnd);
        let mut receiver = {
            let mut rec = arc.lock().unwrap();
            let _ = rec.queue_aircraft_updated(0);
            rec.broadcaster.subscribe()
        };
        handle_trainer_command(
            &arc,
            "trainer",
            TrainerCommand::RemoveAircraft {
                aircraft_id: AircraftId::new("ac_t"),
            },
        )
        .unwrap();

        assert!(matches!(
            &*receiver.try_recv().unwrap(),
            ServerEvent::AircraftUpdated(_)
        ));
        assert!(matches!(
            &*receiver.try_recv().unwrap(),
            ServerEvent::AircraftRemoved(_)
        ));
    }

    #[test]
    fn student_marks_leave_physical_state_unchanged() {
        let arc = sample_record(StudentPositionType::Gnd);
        let aircraft_id = AircraftId::new("ac_t");
        let before = arc.lock().unwrap().aircraft[0].physical.clone();
        let update = StudentCommand::UpdateAircraft {
            aircraft_id: aircraft_id.clone(),
            changes: StudentAircraftChanges {
                status: Some(StudentStatus::TaxiOut),
                assigned_squawk: Some(Some("4123".into())),
                scratchpad: Some(Some(" HP B ".into())),
                ..StudentAircraftChanges::default()
            },
        };
        assert!(matches!(
            handle_student_command(&arc, update.clone()),
            Err(AppError::Forbidden)
        ));
        handle_student_command(
            &arc,
            StudentCommand::AssumeAircraft {
                aircraft_id: aircraft_id.clone(),
            },
        )
        .unwrap();
        assert!(matches!(
            handle_student_command(
                &arc,
                StudentCommand::UpdateAircraft {
                    aircraft_id: aircraft_id.clone(),
                    changes: StudentAircraftChanges {
                        scratchpad: Some(Some("TOO_LONG_9".into())),
                        ..StudentAircraftChanges::default()
                    },
                }
            ),
            Err(AppError::BadRequest(_))
        ));
        assert!(matches!(
            handle_student_command(
                &arc,
                StudentCommand::UpdateAircraft {
                    aircraft_id: aircraft_id.clone(),
                    changes: StudentAircraftChanges {
                        assigned_altitude_ft: Some(Some(75_000)),
                        ..StudentAircraftChanges::default()
                    },
                }
            ),
            Err(AppError::BadRequest(_))
        ));
        handle_student_command(&arc, update).unwrap();

        let rec = arc.lock().unwrap();
        let aircraft = &rec.aircraft[0];
        assert_eq!(aircraft.physical, before);
        assert_eq!(
            aircraft.student.label_control,
            LabelControlState::Assumed
        );
        assert_eq!(aircraft.student.status, StudentStatus::TaxiOut);
        assert_eq!(aircraft.student.assigned_runway.as_deref(), Some("18"));
        assert_eq!(aircraft.student.assigned_squawk.as_deref(), Some("4123"));
        assert_eq!(aircraft.student.scratchpad.as_deref(), Some("HP B"));
    }

    #[test]
    fn step_session_auto_stops_for_occupied_anchor_and_resumes_after_blocker_removed() {
        use atc_shared::fixtures::ground_anchor;
        use atc_shared::geo::METRES_PER_DEGREE;
        use atc_shared::{AnchorCapability, GroundAnchorId, PhysicalAircraftState};

        let arc = sample_record(StudentPositionType::Gnd);
        let taxi_id = AircraftId::new("ac_t");
        let blocker_id = AircraftId::new("ac_blocker");
        {
            let mut rec = arc.lock().unwrap();
            rec.set_anchors(vec![
                ground_anchor("B", 0.0, 65.0 / METRES_PER_DEGREE, vec![AnchorCapability::Taxi]),
                ground_anchor("C", 0.0, 120.0 / METRES_PER_DEGREE, vec![AnchorCapability::Taxi]),
            ]);
            let mut blocker = rec.aircraft[0].clone();
            blocker.aircraft_id = blocker_id.clone();
            blocker.callsign = "BLOCK1".into();
            blocker.physical = PhysicalAircraftState::parked_at(
                10.0 / METRES_PER_DEGREE,
                65.0 / METRES_PER_DEGREE,
                180.0,
            );
            let taxi = &mut rec.aircraft[0];
            taxi.physical = PhysicalAircraftState::parked_at(0.0, 0.0, 90.0);
            taxi.physical.ground_state = GroundState::Startup;
            taxi.physical.movement_mode = MovementMode::Holding;
            rec.aircraft.push(blocker);
        }

        handle_trainer_command(
            &arc,
            "trainer",
            TrainerCommand::SetGroundRoute {
                aircraft_id: taxi_id.clone(),
                anchor_ids: vec![GroundAnchorId::new("B"), GroundAnchorId::new("C")],
            },
        )
        .unwrap();
        handle_trainer_command(
            &arc,
            "trainer",
            TrainerCommand::MoveGroundAircraft {
                aircraft_id: taxi_id.clone(),
            },
        )
        .unwrap();

        for _ in 0..30 {
            let mut rec = arc.lock().unwrap();
            let _ = crate::sim::step_session(&mut rec, crate::sim::SIM_TICK_SECS);
            if rec.aircraft[0].physical.auto_stopped_for_occupancy {
                break;
            }
        }
        let stopped_lon = {
            let rec = arc.lock().unwrap();
            let taxi = &rec.aircraft[0].physical;
            assert!(taxi.auto_stopped_for_occupancy);
            let standoff_m = 65.0 - taxi.lon_deg * METRES_PER_DEGREE;
            assert!((standoff_m - 35.0).abs() < 0.1, "standoff_m={standoff_m}");
            assert_eq!(taxi.ground_speed_kt, 0.0);
            assert_eq!(taxi.movement_mode, MovementMode::Holding);
            taxi.lon_deg
        };

        assert!(matches!(
            handle_trainer_command(
                &arc,
                "trainer",
                TrainerCommand::MoveGroundAircraft {
                    aircraft_id: taxi_id.clone(),
                },
            ),
            Err(AppError::BadRequest(_))
        ));

        handle_trainer_command(
            &arc,
            "trainer",
            TrainerCommand::RemoveAircraft {
                aircraft_id: blocker_id,
            },
        )
        .unwrap();
        for _ in 0..3 {
            let mut rec = arc.lock().unwrap();
            let _ = crate::sim::step_session(&mut rec, crate::sim::SIM_TICK_SECS);
            assert_eq!(rec.aircraft[0].physical.lon_deg, stopped_lon);
            assert!(rec.aircraft[0].physical.auto_stopped_for_occupancy);
        }

        handle_trainer_command(
            &arc,
            "trainer",
            TrainerCommand::MoveGroundAircraft {
                aircraft_id: taxi_id,
            },
        )
        .unwrap();
        for _ in 0..3 {
            let mut rec = arc.lock().unwrap();
            let _ = crate::sim::step_session(&mut rec, crate::sim::SIM_TICK_SECS);
        }
        let rec = arc.lock().unwrap();
        assert!(!rec.aircraft[0].physical.auto_stopped_for_occupancy);
        assert!(rec.aircraft[0].physical.lon_deg > stopped_lon);
    }

    #[test]
    fn pushback_is_atomic_and_completes_with_the_requested_startup() {
        use atc_shared::{AnchorCapability, GroundAnchor};
        use TrainerCommand::{
            ApproveStartup, MarkClearanceReceived, MoveGroundAircraft, SetGroundRoute,
            StartPushback, StopGroundAircraft,
        };
        for with_startup in [false, true] {
            let arc = sample_record(StudentPositionType::Gnd);
            let aircraft_id = AircraftId::new("ac_t");
            let id = || aircraft_id.clone();
            let student = {
                let mut rec = arc.lock().unwrap();
                let p = &rec.aircraft[0].physical;
                let anchor = GroundAnchor {
                    id: "PB".into(),
                    lat_deg: p.lat_deg,
                    lon_deg: p.lon_deg - 0.0005,
                    speed_class: Default::default(),
                    capabilities: vec![AnchorCapability::PushbackFacing(90)],
                };
                rec.catalog.anchors.push(anchor);
                rec.aircraft[0].student.clone()
            };
            let send = |cmd| handle_trainer_command(&arc, "trainer", cmd);
            send(MarkClearanceReceived { aircraft_id: id() }).unwrap();
            send(StartPushback {
                aircraft_id: id(),
                anchor_id: "pb".into(),
                facing_deg: 90,
                with_startup,
            })
            .unwrap();
            let before = arc.lock().unwrap().aircraft[0].clone();
            assert_eq!(before.physical.ground_state, GroundState::Pushback);
            for cmd in [
                StopGroundAircraft { aircraft_id: id() },
                ApproveStartup { aircraft_id: id() },
                MoveGroundAircraft { aircraft_id: id() },
                SetGroundRoute {
                    aircraft_id: id(),
                    anchor_ids: vec![],
                },
            ] {
                assert!(send(cmd).is_err());
                assert_eq!(arc.lock().unwrap().aircraft[0], before);
            }
            {
                let mut rec = arc.lock().unwrap();
                for _ in 0..100 {
                    let _ = crate::sim::step_session(&mut rec, crate::sim::SIM_TICK_SECS);
                }
                let physical = &rec.aircraft[0].physical;
                assert!(physical.active_pushback.is_none());
                assert_eq!(
                    physical.ground_state,
                    if with_startup {
                        GroundState::Startup
                    } else {
                        GroundState::Pushback
                    }
                );
            }
            if !with_startup {
                send(ApproveStartup { aircraft_id: id() }).unwrap();
            }
            let rec = arc.lock().unwrap();
            assert_eq!(rec.aircraft[0].physical.ground_state, GroundState::Startup);
            assert_eq!(rec.aircraft[0].student, student);
        }
    }

    #[test]
    fn taxi_can_stop_edit_resume_and_finish_only_when_stationary() {
        use atc_shared::{AnchorCapability, GroundAnchor};
        use GroundState::{Arrived, DepReady, Shutdown, Startup, TaxiIn, TaxiOut};
        use TrainerCommand::{
            MarkDepReady, MarkShutdown, MoveGroundAircraft, SetGroundRoute, StopGroundAircraft,
        };
        for (initial, moving, terminal) in
            [(Startup, TaxiOut, DepReady), (Arrived, TaxiIn, Shutdown)]
        {
            let arc = sample_record(StudentPositionType::Gnd);
            let id = || AircraftId::new("ac_t");
            let student = {
                let mut rec = arc.lock().unwrap();
                let p = &mut rec.aircraft[0].physical;
                p.ground_state = initial;
                let anchor = GroundAnchor {
                    id: "B".into(),
                    lat_deg: p.lat_deg + 0.001,
                    lon_deg: p.lon_deg,
                    speed_class: Default::default(),
                    capabilities: vec![AnchorCapability::Taxi],
                };
                rec.catalog.anchors.push(anchor);
                rec.aircraft[0].student.clone()
            };
            let send = |cmd| handle_trainer_command(&arc, "trainer", cmd);
            let route = || SetGroundRoute {
                aircraft_id: id(),
                anchor_ids: vec!["b".into()],
            };
            let go = || MoveGroundAircraft { aircraft_id: id() };
            let finish = || {
                if terminal == Shutdown {
                    MarkShutdown { aircraft_id: id() }
                } else {
                    MarkDepReady { aircraft_id: id() }
                }
            };
            let step = || {
                let mut rec = arc.lock().unwrap();
                let _ = crate::sim::step_session(&mut rec, crate::sim::SIM_TICK_SECS);
            };
            send(route()).unwrap();
            send(SetGroundRoute {
                aircraft_id: id(),
                anchor_ids: vec![],
            })
            .unwrap();
            assert!(send(go()).is_err());
            send(route()).unwrap();
            send(go()).unwrap();
            assert_eq!(
                arc.lock().unwrap().aircraft[0].physical.ground_state,
                moving
            );
            assert!(send(go()).is_err());
            assert!(send(finish()).is_err()); // Taxiing precedes the first nonzero speed sample.
            step();
            send(route()).unwrap();
            send(StopGroundAircraft { aircraft_id: id() }).unwrap();
            step();
            assert_eq!(
                arc.lock().unwrap().aircraft[0].physical.active_ground_route,
                ["B".into()]
            );
            // Rejected takeoff is refused during ordinary ground taxi holding.
            assert!(matches!(
                send(TrainerCommand::TriggerRejectedTakeoff { aircraft_id: id() }),
                Err(AppError::BadRequest(_))
            ));
            send(go()).unwrap();
            send(SetGroundRoute {
                aircraft_id: id(),
                anchor_ids: vec![],
            })
            .unwrap();
            step();
            send(route()).unwrap();
            send(finish()).unwrap();
            let rec = arc.lock().unwrap();
            assert_eq!(rec.aircraft[0].physical.ground_state, terminal);
            assert!(rec.aircraft[0].physical.active_ground_route.is_empty());
            assert_eq!(rec.aircraft[0].student, student);
        }
    }

    #[test]
    fn commands_outside_the_authorized_states_leave_aircraft_and_revision_unchanged() {
        use GroundState::{
            Arrived, Cleared, DepReady, Flight, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
        };
        use TrainerCommand::{
            ApproveStartup, LaunchPath, MarkClearanceReceived, MarkDepReady, MarkShutdown,
            MoveGroundAircraft, SetGroundRoute, SetPath, StartPushback, StopGroundAircraft,
            Takeoff, TriggerGoAround,
        };
        let arc = sample_record(StudentPositionType::Gnd);
        let id = || AircraftId::new("ac_t");
        let path = FlightPath {
            points: vec![atc_shared::aircraft::PathPoint {
                seq: 1,
                lat_deg: 0.1,
                lon_deg: 0.1,
                target_speed_kt: 140.0,
                target_altitude: atc_shared::aircraft::TargetAltitude::MslFt { value_ft: 2_000 },
            }],
            launched: false,
        };
        let commands: &[(TrainerCommand, &[GroundState])] = &[
            (MarkClearanceReceived { aircraft_id: id() }, &[New]),
            (
                StartPushback {
                    aircraft_id: id(),
                    anchor_id: "PB".into(),
                    facing_deg: 90,
                    with_startup: true,
                },
                &[Cleared],
            ),
            (ApproveStartup { aircraft_id: id() }, &[Cleared, Pushback]),
            (
                SetGroundRoute {
                    aircraft_id: id(),
                    anchor_ids: vec![],
                },
                &[Startup, Arrived, TaxiOut, TaxiIn],
            ),
            (
                MoveGroundAircraft { aircraft_id: id() },
                &[Startup, Arrived, TaxiOut, TaxiIn],
            ),
            (StopGroundAircraft { aircraft_id: id() }, &[TaxiOut, TaxiIn]),
            (MarkDepReady { aircraft_id: id() }, &[TaxiOut]),
            (MarkShutdown { aircraft_id: id() }, &[TaxiIn]),
            (
                SetPath {
                    aircraft_id: id(),
                    path: path.clone(),
                },
                &[Flight],
            ),
            (LaunchPath { aircraft_id: id() }, &[Flight]),
            (TriggerGoAround { aircraft_id: id() }, &[Flight]),
            (Takeoff { aircraft_id: id() }, &[TaxiOut, DepReady]),
            (
                TrainerCommand::Land {
                    aircraft_id: id(),
                    anchor_id: "PB".into(),
                    option: atc_shared::aircraft::LandingOption::FullStop,
                },
                &[Flight],
            ),
        ];
        for state in [
            New, Cleared, Pushback, Startup, TaxiOut, DepReady, Arrived, TaxiIn, Shutdown, Flight,
        ] {
            let (before, revision) = {
                let mut rec = arc.lock().unwrap();
                rec.aircraft[0].physical.ground_state = state;
                rec.aircraft[0].draft_path = Some(path.clone());
                (rec.aircraft[0].clone(), rec.revision)
            };
            for (cmd, allowed) in commands
                .iter()
                .filter(|(_, allowed)| !allowed.contains(&state))
            {
                assert!(
                    matches!(
                        handle_trainer_command(&arc, "trainer", cmd.clone()),
                        Err(AppError::BadRequest(_))
                    ),
                    "{state:?}: {cmd:?} allowed only in {allowed:?}"
                );
                let rec = arc.lock().unwrap();
                assert_eq!(rec.aircraft[0], before);
                assert_eq!(rec.revision, revision);
            }
        }
    }

    #[test]
    fn trainer_commands_leave_student_marks_unchanged() {
        let arc = sample_record(StudentPositionType::Twr);
        let before = arc.lock().unwrap().aircraft[0].student.clone();

        handle_trainer_command(
            &arc,
            "trainer:test",
            TrainerCommand::SetActiveRunway {
                runway: "36".into(),
            },
        )
        .unwrap();
        handle_trainer_command(
            &arc,
            "trainer:test",
            TrainerCommand::MarkClearanceReceived {
                aircraft_id: AircraftId::new("ac_t"),
            },
        )
        .unwrap();

        let rec = arc.lock().unwrap();
        let aircraft = &rec.aircraft[0];
        assert_eq!(rec.active_runway, "36");
        assert_eq!(aircraft.physical.ground_state, GroundState::Cleared);
        assert_eq!(aircraft.student, before);
    }
}
