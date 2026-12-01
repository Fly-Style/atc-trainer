pub(crate) mod ground;

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPath, LabelControlState, MovementMode, PathPoint,
    PhysicalAircraftState, StudentAircraftState, TargetAltitude,
};
use atc_shared::ground::GroundState;
use atc_shared::ids::{AircraftId, SessionId};
use atc_shared::protocol::{
    AircraftEventPayload, AircraftRemovedPayload, ClientEvent, ServerEvent, SpawnAircraftPayload,
    StudentAircraftChanges, StudentCommand, TrainerCommand,
};
use atc_shared::role::StudentPositionType;
use atc_shared::session::SessionStatus;
use atc_shared::validation::{is_valid_coordinates, is_valid_squawk};
use tokio::sync::broadcast;
use tokio::time::sleep;

use crate::app::AppState;
use crate::auth::TokenSubject;
use crate::error::AppError;
use crate::logging::SessionLog;
use crate::sessions::{lock_session, prefixed_id, SessionRecord};

pub async fn handle_client_event(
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

struct PendingEmit {
    log: Arc<SessionLog>,
    broadcaster: broadcast::Sender<Arc<ServerEvent>>,
    aircraft_id: Option<AircraftId>,
    event: Arc<ServerEvent>,
}

impl PendingEmit {
    fn finish(self, actor: &str, action: &str, result: impl fmt::Display) {
        self.log
            .write(actor, self.aircraft_id.as_ref(), action, result);
        let _ = self.broadcaster.send(self.event);
    }
}

fn handle_trainer_command(
    arc: &Arc<Mutex<SessionRecord>>,
    actor: &str,
    command: TrainerCommand,
) -> Result<(), AppError> {
    match command {
        TrainerCommand::SpawnAircraft(payload) => spawn_aircraft(arc, actor, *payload),
        TrainerCommand::RemoveAircraft { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                rec.aircraft.remove(idx);
                rec.ground_motions.remove(&aircraft_id);
                rec.revision = rec.revision.saturating_add(1);
                PendingEmit {
                    log: Arc::clone(&rec.log),
                    broadcaster: rec.broadcaster.clone(),
                    aircraft_id: Some(aircraft_id.clone()),
                    event: Arc::new(ServerEvent::AircraftRemoved(AircraftRemovedPayload {
                        aircraft_id,
                        revision: rec.revision,
                    })),
                }
            };
            emit.finish(actor, "remove_aircraft", "removed");
            Ok(())
        }
        TrainerCommand::SetActiveRunway { runway } => {
            lock_session(arc)?.bump_and_broadcast(None, Some(runway));
            Ok(())
        }
        TrainerCommand::SetSpeed {
            aircraft_id,
            target_speed_kt,
        } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let physical = &mut rec.aircraft[idx].physical;
                if physical.movement_mode == MovementMode::Airborne {
                    physical.air_speed_kt = Some(target_speed_kt);
                }
                physical.ground_speed_kt = target_speed_kt;
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(actor, "set_speed", format_args!("{target_speed_kt} kt"));
            Ok(())
        }
        TrainerCommand::SetPath {
            aircraft_id,
            mut path,
        } => {
            validate_path(&path)?;
            let point_count = path.points.len();
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                path.launched = false;
                rec.aircraft[idx].draft_path = Some(path);
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(
                actor,
                "set_path",
                format_args!("{point_count} points, launch pending"),
            );
            Ok(())
        }
        TrainerCommand::LaunchPath { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let aircraft = &mut rec.aircraft[idx];
                let path = aircraft
                    .draft_path
                    .take()
                    .ok_or_else(|| AppError::BadRequest("no draft path".into()))?;
                start_path(arc, aircraft, path);
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(actor, "launch_path", "movement started");
            Ok(())
        }
        TrainerCommand::MarkClearanceReceived { aircraft_id } => apply_ground_command(
            arc,
            actor,
            &aircraft_id,
            ground::GroundCommand::MarkClearanceReceived,
        ),
        TrainerCommand::StartPushback {
            aircraft_id,
            anchor_id,
            facing_deg,
            with_startup,
        } => apply_ground_command(
            arc,
            actor,
            &aircraft_id,
            ground::GroundCommand::StartPushback {
                anchor_id: &anchor_id,
                facing_deg,
                with_startup,
            },
        ),
        TrainerCommand::ApproveStartup { aircraft_id } => apply_ground_command(
            arc,
            actor,
            &aircraft_id,
            ground::GroundCommand::ApproveStartup,
        ),
        TrainerCommand::SetGroundRoute {
            aircraft_id,
            anchor_ids,
        } => apply_ground_command(
            arc,
            actor,
            &aircraft_id,
            ground::GroundCommand::SetGroundRoute {
                anchor_ids: &anchor_ids,
            },
        ),
        TrainerCommand::MoveGroundAircraft { aircraft_id } => apply_ground_command(
            arc,
            actor,
            &aircraft_id,
            ground::GroundCommand::MoveGroundAircraft,
        ),
        TrainerCommand::StopGroundAircraft { aircraft_id } => apply_ground_command(
            arc,
            actor,
            &aircraft_id,
            ground::GroundCommand::StopGroundAircraft,
        ),
        TrainerCommand::MarkDepReady { aircraft_id } => apply_ground_command(
            arc,
            actor,
            &aircraft_id,
            ground::GroundCommand::MarkDepReady,
        ),
        TrainerCommand::MarkShutdown { aircraft_id } => apply_ground_command(
            arc,
            actor,
            &aircraft_id,
            ground::GroundCommand::MarkShutdown,
        ),
        TrainerCommand::TriggerGoAround { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let path = go_around_path(&rec.aircraft[idx].physical, &rec.active_runway);
                start_path(arc, &mut rec.aircraft[idx], path);
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(actor, "trigger_go_around", "runway heading");
            Ok(())
        }
        TrainerCommand::TriggerRejectedTakeoff { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let aircraft = &mut rec.aircraft[idx];
                if aircraft.physical.active_pushback.is_some()
                    || aircraft.physical.movement_mode == MovementMode::Taxiing
                {
                    return Err(AppError::BadRequest(
                        "Cannot reject takeoff during ground movement".into(),
                    ));
                }
                aircraft.active_path = None;
                aircraft.draft_path = None;
                aircraft.path_run_id = aircraft.path_run_id.saturating_add(1);
                aircraft.physical.ground_speed_kt = 0.0;
                aircraft.physical.movement_mode = MovementMode::Holding;
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(actor, "trigger_rejected_takeoff", "rejected");
            Ok(())
        }
        TrainerCommand::PauseSession => {
            let log = {
                let mut rec = lock_session(arc)?;
                rec.bump_and_broadcast(Some(SessionStatus::Paused), None);
                Arc::clone(&rec.log)
            };
            log.write(actor, None, "pause_session", "paused");
            Ok(())
        }
        TrainerCommand::ResumeSession => {
            let log = {
                let mut rec = lock_session(arc)?;
                rec.bump_and_broadcast(Some(SessionStatus::Running), None);
                Arc::clone(&rec.log)
            };
            log.write(actor, None, "resume_session", "running");
            Ok(())
        }
    }
}

fn apply_ground_command(
    arc: &Arc<Mutex<SessionRecord>>,
    actor: &str,
    aircraft_id: &AircraftId,
    command: ground::GroundCommand<'_>,
) -> Result<(), AppError> {
    let (emit, action) = {
        let mut rec = lock_session(arc)?;
        let idx = aircraft_index(&rec, aircraft_id)?;
        let action = ground::apply(&mut rec, idx, command)?;
        (prepare_aircraft_updated(&mut rec, idx), action)
    };
    emit.finish(actor, action, "accepted");
    Ok(())
}

fn spawn_aircraft(
    arc: &Arc<Mutex<SessionRecord>>,
    actor: &str,
    payload: SpawnAircraftPayload,
) -> Result<(), AppError> {
    let SpawnAircraftPayload {
        callsign,
        aircraft_type,
        wake_turbulence,
        flight_plan,
        lat_deg,
        lon_deg,
        heading_deg,
        movement_mode,
        squawk_mode,
        initial_path,
    } = payload;
    if !is_valid_coordinates(lat_deg, lon_deg) || !(0.0..=360.0).contains(&heading_deg) {
        return Err(AppError::BadRequest(
            "invalid aircraft position or heading".into(),
        ));
    }
    if let Some(path) = &initial_path {
        validate_path(path)?;
    }
    let emit = {
        let mut rec = lock_session(arc)?;
        let aircraft_id = AircraftId::new(prefixed_id("ac_", 6));
        let mut aircraft = AircraftState {
            aircraft_id,
            origin: AircraftOrigin::Manual,
            callsign,
            aircraft_type,
            wake_turbulence,
            flight_plan,
            physical: PhysicalAircraftState {
                lat_deg,
                lon_deg,
                heading_deg: heading_deg.rem_euclid(360.0),
                altitude_ft: 0.0,
                ground_speed_kt: 0.0,
                air_speed_kt: None,
                movement_mode,
                squawk_mode,
                squawk_code: None,
                stand_label: None,
                ground_state: if movement_mode == MovementMode::Airborne {
                    GroundState::Flight
                } else {
                    GroundState::New
                },
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                auto_stopped_for_occupancy: false,
            },
            student: StudentAircraftState::default(),
            draft_path: initial_path,
            active_path: None,
            path_run_id: 0,
            revision: 1,
        };
        if movement_mode == MovementMode::Airborne {
            if let Some(path) = aircraft.draft_path.take() {
                start_path(arc, &mut aircraft, path);
            }
        }
        rec.revision = rec.revision.saturating_add(1);
        aircraft.revision = rec.revision;
        let aircraft_id = aircraft.aircraft_id.clone();
        rec.aircraft.push(aircraft.clone());
        PendingEmit {
            log: Arc::clone(&rec.log),
            broadcaster: rec.broadcaster.clone(),
            aircraft_id: Some(aircraft_id),
            event: Arc::new(ServerEvent::AircraftCreated(Box::new(
                AircraftEventPayload { aircraft },
            ))),
        }
    };
    emit.finish(actor, "spawn_aircraft", "spawned");
    Ok(())
}

fn handle_student_command(
    arc: &Arc<Mutex<SessionRecord>>,
    command: StudentCommand,
) -> Result<(), AppError> {
    let (actor, action, result, emit) = {
        let mut rec = lock_session(arc)?;
        let actor = match rec.student_position.as_ref().map(|p| p.position_type) {
            Some(StudentPositionType::Gnd) => "student:position_gnd",
            Some(StudentPositionType::Twr) => "student:position_twr",
            None => "student",
        };
        match command {
            StudentCommand::AssumeAircraft { aircraft_id } => {
                let idx = aircraft_index(&rec, &aircraft_id)?;
                rec.aircraft[idx].student.label_control = LabelControlState::Assumed;
                (
                    actor,
                    "assume_aircraft",
                    "assumed",
                    prepare_aircraft_updated(&mut rec, idx),
                )
            }
            StudentCommand::UpdateAircraft {
                aircraft_id,
                changes,
            } => {
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let student = &mut rec.aircraft[idx].student;
                if student.label_control != LabelControlState::Assumed {
                    return Err(AppError::Forbidden);
                }
                apply_student_changes(student, changes)?;
                (
                    actor,
                    "update_aircraft",
                    "updated",
                    prepare_aircraft_updated(&mut rec, idx),
                )
            }
            StudentCommand::HandoffAircraft { aircraft_id } => {
                let idx = aircraft_index(&rec, &aircraft_id)?;
                rec.aircraft[idx].student.label_control = LabelControlState::Transferred;
                (
                    actor,
                    "handoff_aircraft",
                    "handed off",
                    prepare_aircraft_updated(&mut rec, idx),
                )
            }
        }
    };
    emit.finish(actor, action, result);
    Ok(())
}

fn apply_student_changes(
    student: &mut StudentAircraftState,
    changes: StudentAircraftChanges,
) -> Result<(), AppError> {
    if let Some(Some(code)) = &changes.assigned_squawk {
        if !is_valid_squawk(code) {
            return Err(AppError::BadRequest("invalid assigned squawk".into()));
        }
    }
    if let Some(label_control) = changes.label_control {
        student.label_control = label_control;
    }
    if let Some(status) = changes.status {
        student.status = status;
    }
    if let Some(runway) = changes.assigned_runway {
        student.assigned_runway = runway;
    }
    if let Some(sid) = changes.assigned_sid {
        student.assigned_sid = sid;
    }
    if let Some(squawk) = changes.assigned_squawk {
        student.assigned_squawk = squawk;
    }
    if let Some(altitude) = changes.assigned_altitude_ft {
        student.assigned_altitude_ft = altitude;
    }
    Ok(())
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

fn aircraft_index(rec: &SessionRecord, aircraft_id: &AircraftId) -> Result<usize, AppError> {
    rec.aircraft
        .iter()
        .position(|aircraft| aircraft.aircraft_id == *aircraft_id)
        .ok_or(AppError::AircraftNotFound)
}

fn prepare_aircraft_updated(rec: &mut SessionRecord, idx: usize) -> PendingEmit {
    rec.revision = rec.revision.saturating_add(1);
    rec.aircraft[idx].revision = rec.revision;
    let aircraft = rec.aircraft[idx].clone();
    let aircraft_id = aircraft.aircraft_id.clone();
    PendingEmit {
        log: Arc::clone(&rec.log),
        broadcaster: rec.broadcaster.clone(),
        aircraft_id: Some(aircraft_id),
        event: Arc::new(ServerEvent::AircraftUpdated(Box::new(
            AircraftEventPayload { aircraft },
        ))),
    }
}

fn validate_path(path: &FlightPath) -> Result<(), AppError> {
    if path
        .points
        .iter()
        .any(|point| !is_valid_coordinates(point.lat_deg, point.lon_deg))
    {
        return Err(AppError::BadRequest("invalid path coordinates".into()));
    }
    Ok(())
}

fn start_path(arc: &Arc<Mutex<SessionRecord>>, aircraft: &mut AircraftState, mut path: FlightPath) {
    path.launched = true;
    aircraft.draft_path = None;
    aircraft.active_path = Some(path.clone());
    aircraft.path_run_id = aircraft.path_run_id.saturating_add(1);
    let run_id = aircraft.path_run_id;
    let aircraft_id = aircraft.aircraft_id.clone();
    let arc = Arc::clone(arc);
    tokio::spawn(execute_path(arc, aircraft_id, run_id, path));
}

async fn execute_path(
    arc: Arc<Mutex<SessionRecord>>,
    aircraft_id: AircraftId,
    run_id: u64,
    path: FlightPath,
) {
    let mut previous = {
        let Ok(rec) = lock_session(&arc) else {
            return;
        };
        let Ok(idx) = aircraft_index(&rec, &aircraft_id) else {
            return;
        };
        let physical = &rec.aircraft[idx].physical;
        (physical.lat_deg, physical.lon_deg, physical.altitude_ft)
    };

    for point in path.points {
        let lat_delta = point.lat_deg - previous.0;
        let lon_delta = wrap_longitude(point.lon_deg - previous.1);
        let mean_lat = f64::midpoint(point.lat_deg, previous.0);
        // Convert the existing local segment interpolation to nautical miles.
        let distance_nm = 60.0 * lat_delta.hypot(lon_delta * mean_lat.to_radians().cos());
        let speed_kt = f64::from(point.target_speed_kt.max(1.0));
        let duration_s = if distance_nm > 0.01 {
            distance_nm / speed_kt * 3600.0
        } else {
            0.25
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "duration_s is finite and clamped >= 1.0 before conversion"
        )]
        let steps = (duration_s / 0.2).ceil().max(1.0) as u32;

        for step in 1..=steps {
            loop {
                let emit = {
                    let Ok(mut rec) = lock_session(&arc) else {
                        return;
                    };
                    if rec.status == SessionStatus::Ended {
                        return;
                    }
                    let Ok(idx) = aircraft_index(&rec, &aircraft_id) else {
                        return;
                    };
                    if rec.aircraft[idx].path_run_id != run_id {
                        return;
                    }
                    if rec.status == SessionStatus::Paused {
                        None
                    } else {
                        let physical = &mut rec.aircraft[idx].physical;
                        let fraction = f64::from(step) / f64::from(steps);
                        physical.lat_deg = previous.0 + lat_delta * fraction;
                        physical.lon_deg = wrap_longitude(previous.1 + lon_delta * fraction);
                        physical.ground_speed_kt = point.target_speed_kt;
                        match point.target_altitude {
                            TargetAltitude::Gnd => {
                                physical.altitude_ft = 0.0;
                                physical.air_speed_kt = None;
                            }
                            TargetAltitude::MslFt { value_ft } => {
                                physical.movement_mode = MovementMode::Airborne;
                                #[expect(
                                    clippy::cast_precision_loss,
                                    clippy::cast_possible_truncation,
                                    reason = "altitude interpolation uses f32 aircraft altitude"
                                )]
                                {
                                    physical.altitude_ft = (value_ft as f32 - previous.2)
                                        .mul_add(fraction as f32, previous.2);
                                }
                                physical.air_speed_kt = Some(point.target_speed_kt);
                            }
                        }
                        Some(prepare_aircraft_updated(&mut rec, idx))
                    }
                };
                if let Some(emit) = emit {
                    emit.finish("system:path", "path_step", "position updated");
                    sleep(Duration::from_millis(200)).await;
                    break;
                }
                sleep(Duration::from_millis(200)).await;
            }
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "aircraft altitude is stored as f32"
        )]
        {
            previous = (
                point.lat_deg,
                point.lon_deg,
                match point.target_altitude {
                    TargetAltitude::Gnd => 0.0,
                    TargetAltitude::MslFt { value_ft } => value_ft as f32,
                },
            );
        }
    }

    let emit = {
        let Ok(mut rec) = lock_session(&arc) else {
            return;
        };
        if let Ok(idx) = aircraft_index(&rec, &aircraft_id) {
            if rec.aircraft[idx].path_run_id == run_id {
                rec.aircraft[idx].active_path = None;
                Some(prepare_aircraft_updated(&mut rec, idx))
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(emit) = emit {
        emit.finish("system:path", "path_complete", "completed");
    }
}

fn wrap_longitude(lon_deg: f64) -> f64 {
    (lon_deg + 180.0).rem_euclid(360.0) - 180.0
}

fn go_around_path(aircraft: &PhysicalAircraftState, active_runway: &str) -> FlightPath {
    let course = active_runway
        .trim_end_matches(['L', 'C', 'R'])
        .parse::<f64>()
        .map_or(f64::from(aircraft.heading_deg), |runway| runway * 10.0)
        .to_radians();
    let distance = (5.0_f64 / 60.0).to_radians();
    let lat = aircraft.lat_deg.to_radians();
    let target_lat = (lat.sin() * distance.cos())
        .mul_add(1.0, lat.cos() * distance.sin() * course.cos())
        .asin();
    let lon_offset = (course.sin() * distance.sin() * lat.cos())
        .atan2(lat.sin().mul_add(-target_lat.sin(), distance.cos()));
    #[expect(
        clippy::cast_possible_truncation,
        reason = "target go-around altitude in feet fits cleanly in i32"
    )]
    let value_ft = (aircraft.altitude_ft + 1000.0) as i32;
    FlightPath {
        points: vec![PathPoint {
            seq: 1,
            lat_deg: target_lat.to_degrees(),
            lon_deg: wrap_longitude(aircraft.lon_deg + lon_offset.to_degrees()),
            target_speed_kt: aircraft.air_speed_kt.unwrap_or(140.0),
            target_altitude: TargetAltitude::MslFt { value_ft },
        }],
        launched: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::AppState;
    use crate::auth::TokenStore;
    use crate::config::ServerConfig;
    use crate::logging::SessionLog;
    use crate::sessions::SessionRegistry;
    use atc_shared::aircraft::StudentStatus;
    use atc_shared::ids::{PositionId, SectorId, SessionHash, SessionId, TrainerId};
    use atc_shared::protocol::StudentCommandEnvelope;
    use atc_shared::role::StudentPositionType;
    use atc_shared::session::{ConnectionState, SessionStatus, StudentPosition, TrainerInfo};
    use std::sync::Arc;
    use tokio::sync::broadcast;

    fn app_state() -> AppState {
        AppState {
            config: Arc::new(ServerConfig::test_default()),
            registry: SessionRegistry::new(),
            tokens: TokenStore::new(),
        }
    }

    fn sample_record(position_type: StudentPositionType) -> Arc<Mutex<SessionRecord>> {
        let (broadcaster, _) = broadcast::channel(8);
        Arc::new(Mutex::new(SessionRecord {
            anchors: Vec::new(),
            ground_motions: Default::default(),
            session_id: SessionId::new("sess_t"),
            session_hash: SessionHash::new("join-T"),
            name: "test".into(),
            status: SessionStatus::Running,
            sector_id: SectorId::new("airport_v1"),
            sector_name: "Training Airport".into(),
            airport_icao: Some("AAAA".into()),
            student_position: Some(StudentPosition {
                position_id: PositionId::new("pos_t"),
                position_type,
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
            revision: 1,
            broadcaster,
            log: Arc::new(SessionLog::new(SessionId::new("sess_t"), None).expect("log")),
        }))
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
        handle_student_command(&arc, update).unwrap();
        handle_student_command(&arc, StudentCommand::HandoffAircraft { aircraft_id }).unwrap();

        let rec = arc.lock().unwrap();
        let aircraft = &rec.aircraft[0];
        assert_eq!(aircraft.physical, before);
        assert_eq!(
            aircraft.student.label_control,
            LabelControlState::Transferred
        );
        assert_eq!(aircraft.student.status, StudentStatus::TaxiOut);
        assert_eq!(aircraft.student.assigned_runway.as_deref(), Some("18"));
        assert_eq!(aircraft.student.assigned_squawk.as_deref(), Some("4123"));
    }

    #[tokio::test]
    async fn trainer_cannot_send_student_commands() {
        let state = app_state();
        let trainer_id = TrainerId::new("tr_t");
        let session = state
            .registry
            .create(&state.config, "test".into(), trainer_id.clone(), None)
            .unwrap();
        let session_id = session.lock().unwrap().session_id.clone();
        let result = handle_client_event(
            &state,
            &session_id,
            &TokenSubject::Trainer { trainer_id },
            ClientEvent::StudentCommand(StudentCommandEnvelope {
                correlation_id: "assume".into(),
                command: StudentCommand::AssumeAircraft {
                    aircraft_id: AircraftId::new("ac_t"),
                },
            }),
        )
        .await;
        assert!(matches!(result, Err(AppError::Forbidden)));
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
                rec.anchors.push(anchor);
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
                let SessionRecord {
                    aircraft,
                    anchors,
                    ground_motions,
                    ..
                } = &mut *rec;
                let physical = &mut aircraft[0].physical;
                let motion = ground_motions.get_mut(&aircraft_id).unwrap();
                for _ in 0..100 {
                    motion.step(physical, anchors, [].iter(), 1.0);
                }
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
                rec.anchors.push(anchor);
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
                let SessionRecord {
                    aircraft,
                    anchors,
                    ground_motions,
                    ..
                } = &mut *rec;
                ground_motions.get_mut(&id()).unwrap().step(
                    &mut aircraft[0].physical,
                    anchors,
                    [].iter(),
                    1.0,
                );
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
            MoveGroundAircraft, SetGroundRoute, SetPath, SetSpeed, StartPushback,
            StopGroundAircraft, TriggerGoAround,
        };
        let arc = sample_record(StudentPositionType::Gnd);
        let id = || AircraftId::new("ac_t");
        let path = go_around_path(&arc.lock().unwrap().aircraft[0].physical, "18");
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
                SetSpeed {
                    aircraft_id: id(),
                    target_speed_kt: 120.0,
                },
                &[Flight],
            ),
            (
                SetPath {
                    aircraft_id: id(),
                    path: path.clone(),
                },
                &[Flight],
            ),
            (LaunchPath { aircraft_id: id() }, &[Flight]),
            (TriggerGoAround { aircraft_id: id() }, &[Flight]),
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
            TrainerCommand::TriggerRejectedTakeoff {
                aircraft_id: AircraftId::new("ac_t"),
            },
        )
        .unwrap();

        let rec = arc.lock().unwrap();
        let aircraft = &rec.aircraft[0];
        assert_eq!(rec.active_runway, "36");
        assert_eq!(aircraft.physical.movement_mode, MovementMode::Holding);
        assert_eq!(aircraft.student, before);
    }
}
