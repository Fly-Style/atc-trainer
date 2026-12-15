pub(crate) mod airborne;
pub(crate) mod ground;
pub(crate) mod pattern;
pub(crate) mod runway;
pub(crate) mod transfers;

use std::fmt;
use std::sync::{Arc, Mutex};

use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPath, LabelControlState, MovementMode,
    PhysicalAircraftState, StudentAircraftState, TurnDirection,
};
use atc_shared::ground::GroundState;
use atc_shared::ids::{AircraftId, SessionId};
use atc_shared::pattern::PatternDirection;
use atc_shared::protocol::{
    AircraftEventPayload, AircraftRemovedPayload, ClientEvent, ServerEvent, SpawnAircraftPayload,
    StudentAircraftChanges, StudentCommand, TrainerCommand,
};
use atc_shared::role::StudentPositionType;
use atc_shared::session::SessionStatus;
use atc_shared::validation::{
    is_valid_assigned_altitude, is_valid_coordinates, is_valid_squawk,
    validate_assigned_identifier, validate_scratchpad,
};

use crate::app::AppState;
use crate::auth::TokenSubject;
use crate::error::AppError;
use crate::logging::{
    landing_option_label, AircraftPhase, AircraftTelemetry, LogActor, PhaseChangeRecord,
    PositionEvent, SessionLog,
};
use crate::sessions::{
    lock_session, prefixed_id, publish_session_events, update_session, SessionRecord,
};
use crate::sim::AircraftMotion;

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

struct PendingLog {
    log: Arc<SessionLog>,
    callsign: Option<String>,
    phase_change: Option<PhaseChangeRecord>,
}

impl PendingLog {
    fn finish(self, actor: LogActor, description: impl fmt::Display) {
        self.log
            .write_command(actor, self.callsign.as_deref(), description);
        if let Some(change) = &self.phase_change {
            self.log.write_phase_change(actor, change);
        }
    }
}

const fn pattern_direction_word(direction: PatternDirection) -> &'static str {
    match direction {
        PatternDirection::Left => "left",
        PatternDirection::Right => "right",
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Legacy trainer command dispatcher; scheduled for split in post-Phase 5 cleanup (#146)."
)]
fn handle_trainer_command(
    arc: &Arc<Mutex<SessionRecord>>,
    _actor: &str,
    command: TrainerCommand,
) -> Result<(), AppError> {
    match command {
        TrainerCommand::SpawnAircraft(payload) => spawn_aircraft(arc, *payload),
        TrainerCommand::RemoveAircraft { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let callsign = rec.aircraft.remove(idx).callsign;
                rec.motions.remove(&aircraft_id);
                rec.revision = rec.revision.saturating_add(1);
                let revision = rec.revision;
                rec.events
                    .pending
                    .push_back(Arc::new(ServerEvent::AircraftRemoved(
                        AircraftRemovedPayload {
                            aircraft_id,
                            revision,
                        },
                    )));
                PendingLog {
                    log: Arc::clone(&rec.log),
                    callsign: Some(callsign),
                    phase_change: None,
                }
            };
            emit.finish(LogActor::Instructor, "Removed aircraft from session");
            Ok(())
        }
        TrainerCommand::SetActiveRunway { runway } => {
            let log = {
                let rec = lock_session(arc)?;
                Arc::clone(&rec.log)
            };
            update_session(arc, None, Some(runway.clone()))?;
            log.write_command(
                LogActor::Instructor,
                None,
                format_args!("Active runway changed to {runway}"),
            );
            return Ok(());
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
            emit.finish(
                LogActor::Instructor,
                format_args!("Set speed to {target_speed_kt} kt"),
            );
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
                LogActor::Instructor,
                format_args!("Drafted flight path ({point_count} points)"),
            );
            Ok(())
        }
        TrainerCommand::LaunchPath { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                let path = rec.aircraft[idx]
                    .draft_path
                    .take()
                    .ok_or_else(|| AppError::BadRequest("no draft path".into()))?;
                start_flight_path(&mut rec, idx, path);
                prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before)
            };
            emit.finish(LogActor::Instructor, "Launched flight path");
            Ok(())
        }
        TrainerCommand::MarkClearanceReceived { aircraft_id } => apply_ground_command(
            arc,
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
            &aircraft_id,
            ground::GroundCommand::StartPushback {
                anchor_id: &anchor_id,
                facing_deg,
                with_startup,
            },
        ),
        TrainerCommand::ApproveStartup { aircraft_id } => {
            apply_ground_command(arc, &aircraft_id, ground::GroundCommand::ApproveStartup)
        }
        TrainerCommand::SetGroundRoute {
            aircraft_id,
            anchor_ids,
        } => apply_ground_command(
            arc,
            &aircraft_id,
            ground::GroundCommand::SetGroundRoute {
                anchor_ids: &anchor_ids,
            },
        ),
        TrainerCommand::MoveGroundAircraft { aircraft_id } => {
            apply_ground_command(arc, &aircraft_id, ground::GroundCommand::MoveGroundAircraft)
        }
        TrainerCommand::StopGroundAircraft { aircraft_id } => {
            apply_ground_command(arc, &aircraft_id, ground::GroundCommand::StopGroundAircraft)
        }
        TrainerCommand::MarkDepReady { aircraft_id } => {
            apply_ground_command(arc, &aircraft_id, ground::GroundCommand::MarkDepReady)
        }
        TrainerCommand::MarkShutdown { aircraft_id } => {
            apply_ground_command(arc, &aircraft_id, ground::GroundCommand::MarkShutdown)
        }
        TrainerCommand::Takeoff { aircraft_id } => {
            let (emit, runway) = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                let runway = runway::takeoff(&mut rec, idx)?;
                (
                    prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before),
                    runway,
                )
            };
            emit.finish(
                LogActor::Instructor,
                format_args!("Cleared for takeoff RWY {runway}"),
            );
            Ok(())
        }
        TrainerCommand::TakeoffIntoPattern {
            aircraft_id,
            direction,
        } => {
            let (emit, runway, resolved_dir) = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                let (runway, resolved_dir) =
                    pattern::takeoff_into_pattern(&mut rec, idx, direction)?;
                (
                    prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before),
                    runway,
                    resolved_dir,
                )
            };
            emit.finish(
                LogActor::Instructor,
                format_args!(
                    "Cleared for takeoff into {} pattern RWY {runway}",
                    pattern_direction_word(resolved_dir)
                ),
            );
            Ok(())
        }
        TrainerCommand::JoinTrafficPattern {
            aircraft_id,
            runway,
            direction,
            join,
        } => {
            let (emit, resolved_rwy, resolved_dir) = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                let (resolved_rwy, resolved_dir) =
                    pattern::join_traffic_pattern(&mut rec, idx, &runway, direction, join)?;
                (
                    prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before),
                    resolved_rwy,
                    resolved_dir,
                )
            };
            emit.finish(
                LogActor::Instructor,
                format_args!(
                    "Instructed to join {} pattern RWY {resolved_rwy}",
                    pattern_direction_word(resolved_dir)
                ),
            );
            Ok(())
        }
        TrainerCommand::ExtendUpwind { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                pattern::extend_upwind(&mut rec, idx)?;
                prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before)
            };
            emit.finish(LogActor::Instructor, "Instructed to extend upwind");
            Ok(())
        }
        TrainerCommand::ExtendDownwind { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                pattern::extend_downwind(&mut rec, idx)?;
                prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before)
            };
            emit.finish(LogActor::Instructor, "Instructed to extend downwind");
            Ok(())
        }
        TrainerCommand::OrbitPattern {
            aircraft_id,
            direction,
        } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                pattern::orbit_pattern(&mut rec, idx, direction)?;
                prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before)
            };
            emit.finish(
                LogActor::Instructor,
                format_args!(
                    "Instructed to make {} orbit",
                    pattern_direction_word(direction)
                ),
            );
            Ok(())
        }
        TrainerCommand::ResumePattern { aircraft_id } => {
            let (emit, leg) = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                let leg = pattern::resume_pattern(&mut rec, idx)?;
                (
                    prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before),
                    leg,
                )
            };
            emit.finish(
                LogActor::Instructor,
                format_args!("Instructed to resume traffic pattern ({})", leg.label()),
            );
            Ok(())
        }
        TrainerCommand::DepartTrafficPattern {
            aircraft_id,
            departure,
        } => {
            let (emit, detail) = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                let detail = pattern::depart_traffic_pattern(&mut rec, idx, departure)?;
                (
                    prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before),
                    detail,
                )
            };
            emit.finish(
                LogActor::Instructor,
                format_args!("Instructed to depart traffic pattern ({detail})"),
            );
            Ok(())
        }
        TrainerCommand::Land {
            aircraft_id,
            anchor_id,
            option,
        } => {
            let (emit, runway) = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                let runway = runway::land(&mut rec, idx, &anchor_id, option)?;
                (
                    prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before),
                    runway,
                )
            };
            emit.finish(
                LogActor::Instructor,
                format_args!(
                    "Cleared to land RWY {runway} ({})",
                    landing_option_label(option)
                ),
            );
            Ok(())
        }
        TrainerCommand::TriggerGoAround { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                runway::trigger_go_around(&mut rec, idx)?;
                prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before)
            };
            emit.finish(LogActor::Instructor, "Instructed to go around");
            Ok(())
        }
        TrainerCommand::TriggerRejectedTakeoff { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                if !runway::reject_takeoff(&mut rec, idx) {
                    let aircraft = &mut rec.aircraft[idx];
                    if aircraft.physical.ground_state == GroundState::Flight {
                        return Err(AppError::BadRequest(
                            "Cannot reject takeoff in flight".into(),
                        ));
                    }
                    if aircraft.physical.active_pushback.is_some()
                        || aircraft.physical.movement_mode == MovementMode::Taxiing
                    {
                        return Err(AppError::BadRequest(
                            "Cannot reject takeoff during ground movement".into(),
                        ));
                    }
                    aircraft.active_path = None;
                    aircraft.draft_path = None;
                    aircraft.physical.ground_speed_kt = 0.0;
                    aircraft.physical.movement_mode = MovementMode::Holding;
                    if rec
                        .motions
                        .get(&aircraft_id)
                        .is_some_and(AircraftMotion::is_flight_path_active)
                    {
                        rec.motions.remove(&aircraft_id);
                    }
                }
                prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before)
            };
            emit.finish(LogActor::Instructor, "Triggered rejected takeoff");
            Ok(())
        }
        TrainerCommand::AssignHeading {
            aircraft_id,
            heading_deg,
            turn_direction,
        } => {
            let (emit, assigned) = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
                let assigned =
                    airborne::assign_heading(&mut rec, idx, heading_deg, turn_direction)?;
                (
                    prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before),
                    assigned,
                )
            };
            match turn_direction {
                TurnDirection::Shortest => {
                    emit.finish(
                        LogActor::Instructor,
                        format_args!("Assigned heading {assigned:03}°"),
                    );
                }
                TurnDirection::Left => {
                    emit.finish(
                        LogActor::Instructor,
                        format_args!("Assigned heading {assigned:03}° (Left)"),
                    );
                }
                TurnDirection::Right => {
                    emit.finish(
                        LogActor::Instructor,
                        format_args!("Assigned heading {assigned:03}° (Right)"),
                    );
                }
            }
            Ok(())
        }
        TrainerCommand::AssignAltitude {
            aircraft_id,
            altitude_ft,
        } => {
            let (emit, assigned) = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let assigned = airborne::assign_altitude(&mut rec, idx, altitude_ft)?;
                (prepare_aircraft_updated(&mut rec, idx), assigned)
            };
            emit.finish(
                LogActor::Instructor,
                format_args!("Assigned altitude {assigned} ft"),
            );
            Ok(())
        }
        TrainerCommand::AssignSpeed {
            aircraft_id,
            speed_kt,
        } => {
            let (emit, assigned) = {
                let mut rec = lock_session(arc)?;
                let idx = flight_aircraft_index(&rec, &aircraft_id)?;
                let assigned = airborne::assign_speed(&mut rec, idx, speed_kt)?;
                (prepare_aircraft_updated(&mut rec, idx), assigned)
            };
            match assigned {
                Some(spd) => {
                    emit.finish(LogActor::Instructor, format_args!("Assigned speed {spd} kt"));
                }
                None => emit.finish(LogActor::Instructor, "Resumed normal phase speed"),
            }
            Ok(())
        }
        TrainerCommand::PauseSession => {
            let log = {
                let mut rec = lock_session(arc)?;
                rec.queue_session_update(Some(SessionStatus::Paused), None);
                Arc::clone(&rec.log)
            };
            log.write_command(LogActor::Instructor, None, "Paused training session");
            Ok(())
        }
        TrainerCommand::ResumeSession => {
            let log = {
                let mut rec = lock_session(arc)?;
                rec.queue_session_update(Some(SessionStatus::Running), None);
                Arc::clone(&rec.log)
            };
            log.write_command(LogActor::Instructor, None, "Resumed training session");
            Ok(())
        }
        TrainerCommand::SetEmulatedNeighbors { positions } => {
            let (log, count) = {
                let mut rec = lock_session(arc)?;
                let count = transfers::set_emulated_neighbors(&mut rec, &positions)?;
                (Arc::clone(&rec.log), count)
            };
            log.write_command(
                LogActor::Instructor,
                None,
                format_args!("Updated emulated neighbors ({count} online)"),
            );
            Ok(())
        }
        TrainerCommand::InitiateInboundTransfer {
            aircraft_id,
            from_position,
        } => {
            let (emit, from) = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let from =
                    transfers::initiate_inbound_transfer(&mut rec, idx, from_position.as_str())?;
                (prepare_aircraft_updated(&mut rec, idx), from)
            };
            emit.finish(
                LogActor::Instructor,
                format_args!("Offered inbound transfer from {from}"),
            );
            Ok(())
        }
        TrainerCommand::CancelInboundTransfer { aircraft_id } => {
            let (emit, result) = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let result = transfers::cancel_inbound_transfer(&mut rec, idx)?;
                (prepare_aircraft_updated(&mut rec, idx), result)
            };
            emit.finish(
                LogActor::Instructor,
                format_args!("Cancelled inbound transfer ({result})"),
            );
            Ok(())
        }
        TrainerCommand::AcceptOutboundTransfer { aircraft_id } => {
            let (emit, target) = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let target = transfers::accept_outbound_transfer(&mut rec, idx)?;
                (prepare_aircraft_updated(&mut rec, idx), target)
            };
            emit.finish(
                LogActor::Instructor,
                format_args!("Accepted outbound transfer to {target}"),
            );
            Ok(())
        }
        TrainerCommand::RejectOutboundTransfer { aircraft_id } => {
            let (emit, result) = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let result = transfers::reject_outbound_transfer(&mut rec, idx)?;
                (prepare_aircraft_updated(&mut rec, idx), result)
            };
            emit.finish(
                LogActor::Instructor,
                format_args!("Rejected outbound transfer ({result})"),
            );
            Ok(())
        }
    }?;
    publish_session_events(arc)
}

fn describe_ground_command(command: &ground::GroundCommand<'_>) -> String {
    match command {
        ground::GroundCommand::MarkClearanceReceived => "Marked clearance received".into(),
        ground::GroundCommand::StartPushback {
            anchor_id,
            facing_deg,
            with_startup,
        } => {
            if *with_startup {
                format!(
                    "Started pushback & startup to {} facing {:03}°",
                    anchor_id.as_str(),
                    facing_deg % 360
                )
            } else {
                format!(
                    "Started pushback to {} facing {:03}°",
                    anchor_id.as_str(),
                    facing_deg % 360
                )
            }
        }
        ground::GroundCommand::ApproveStartup => "Approved engine startup".into(),
        ground::GroundCommand::SetGroundRoute { anchor_ids } => {
            if anchor_ids.is_empty() {
                "Cleared ground route".into()
            } else {
                let mut summary = String::with_capacity(24 + anchor_ids.len() * 10);
                summary.push_str("Assigned ground route ");
                for (idx, id) in anchor_ids.iter().enumerate() {
                    if idx > 0 {
                        summary.push_str(" -> ");
                    }
                    summary.push_str(id.as_str());
                }
                summary
            }
        }
        ground::GroundCommand::MoveGroundAircraft => "Started ground movement".into(),
        ground::GroundCommand::StopGroundAircraft => "Stopped ground movement".into(),
        ground::GroundCommand::MarkDepReady => "Marked departure ready".into(),
        ground::GroundCommand::MarkShutdown => "Marked engine shutdown".into(),
    }
}

fn apply_ground_command(
    arc: &Arc<Mutex<SessionRecord>>,
    aircraft_id: &AircraftId,
    command: ground::GroundCommand<'_>,
) -> Result<(), AppError> {
    let description = describe_ground_command(&command);
    let emit = {
        let mut rec = lock_session(arc)?;
        let idx = aircraft_index(&rec, aircraft_id)?;
        let phase_before = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
        let _ = ground::apply(&mut rec, idx, command)?;
        prepare_aircraft_updated_with_phase(&mut rec, idx, phase_before)
    };
    emit.finish(LogActor::Instructor, description);
    Ok(())
}

fn spawn_aircraft(
    arc: &Arc<Mutex<SessionRecord>>,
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
    let (emit, aircraft_type, initial_phase) = {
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
                vertical_speed_fpm: 0.0,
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
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
                runway_clearance: None,
                traffic_pattern: None,
                airborne_targets: None,
            },
            student: StudentAircraftState::default(),
            draft_path: initial_path,
            active_path: None,
            revision: 1,
        };
        let initial_flight_path = if movement_mode == MovementMode::Airborne {
            aircraft.draft_path.take()
        } else {
            None
        };
        rec.revision = rec.revision.saturating_add(1);
        aircraft.revision = rec.revision;
        let idx = rec.aircraft.len();
        rec.aircraft.push(aircraft);
        if let Some(path) = initial_flight_path {
            start_flight_path(&mut rec, idx, path);
        }
        let aircraft = rec.aircraft[idx].clone();
        let callsign = aircraft.callsign.clone();
        let initial_phase = AircraftPhase::from_physical(&aircraft.physical);
        let aircraft_type = aircraft.aircraft_type.clone();
        rec.events
            .pending
            .push_back(Arc::new(ServerEvent::AircraftCreated(Box::new(
                AircraftEventPayload { aircraft },
            ))));
        (
            PendingLog {
                log: Arc::clone(&rec.log),
                callsign: Some(callsign),
                phase_change: None,
            },
            aircraft_type,
            initial_phase,
        )
    };
    emit.finish(
        LogActor::Instructor,
        format_args!("Spawned {aircraft_type} ({initial_phase})"),
    );
    Ok(())
}

fn handle_student_command(
    arc: &Arc<Mutex<SessionRecord>>,
    command: StudentCommand,
) -> Result<(), AppError> {
    match command {
        StudentCommand::SelectPosition { callsign } => {
            let (log, selected, pos_type, frequency) = {
                let mut rec = lock_session(arc)?;
                let selected = transfers::select_position(&mut rec, callsign.as_str())?;
                let (pos_type, frequency) = rec
                    .student_position
                    .as_ref()
                    .map(|p| (p.position_type, p.frequency_mhz.clone()))
                    .unwrap_or((StudentPositionType::Gnd, None));
                (Arc::clone(&rec.log), selected, pos_type, frequency)
            };
            log.write_position_active(
                LogActor::Student,
                pos_type,
                Some(selected.as_str()),
                frequency.as_deref(),
                PositionEvent::Activated,
            );
        }
        StudentCommand::AssumeAircraft { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let _ = transfers::assume_aircraft(&mut rec, idx)?;
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(LogActor::Student, "Assumed aircraft");
        }
        StudentCommand::ReleaseAircraft { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let _ = transfers::release_aircraft(&mut rec, idx)?;
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(LogActor::Student, "Released aircraft");
        }
        StudentCommand::UpdateAircraft {
            aircraft_id,
            changes,
        } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let student = &mut rec.aircraft[idx].student;
                if student.label_control != LabelControlState::Assumed {
                    return Err(AppError::Forbidden);
                }
                apply_student_changes(student, changes)?;
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(LogActor::Student, "Updated aircraft label marks");
        }
        StudentCommand::HandoffAircraft { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let student = &mut rec.aircraft[idx].student;
                if student.label_control != LabelControlState::Assumed
                    || student.pending_transfer.is_some()
                {
                    return Err(AppError::BadRequest(
                        "Handoff requires an Assumed aircraft with no pending transfer".into(),
                    ));
                }
                student.label_control = LabelControlState::Transferred;
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(LogActor::Student, "Handed off aircraft");
        }
        StudentCommand::AcceptTransfer { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let _ = transfers::accept_transfer(&mut rec, idx)?;
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(LogActor::Student, "Accepted inbound transfer");
        }
        StudentCommand::RejectTransfer { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let _ = transfers::reject_transfer(&mut rec, idx)?;
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(LogActor::Student, "Rejected inbound transfer");
        }
        StudentCommand::InitiateTransfer {
            aircraft_id,
            target_position,
        } => {
            let (target, emit) = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let target = transfers::initiate_outbound_transfer(
                    &mut rec,
                    idx,
                    target_position.as_str(),
                )?;
                (target, prepare_aircraft_updated(&mut rec, idx))
            };
            emit.finish(
                LogActor::Student,
                format_args!("Offered outbound transfer to {target}"),
            );
        }
        StudentCommand::CancelTransfer { aircraft_id } => {
            let emit = {
                let mut rec = lock_session(arc)?;
                let idx = aircraft_index(&rec, &aircraft_id)?;
                let _ = transfers::cancel_outbound_transfer(&mut rec, idx)?;
                prepare_aircraft_updated(&mut rec, idx)
            };
            emit.finish(LogActor::Student, "Cancelled outbound transfer");
        }
    }
    publish_session_events(arc)
}

fn apply_student_changes(
    student: &mut StudentAircraftState,
    changes: StudentAircraftChanges,
) -> Result<(), AppError> {
    let normalized_runway = match changes.assigned_runway {
        Some(Some(raw)) => Some(Some(validate_assigned_identifier(&raw).map_err(
            |reason| AppError::BadRequest(format!("invalid assigned runway: {reason}")),
        )?)),
        Some(None) => Some(None),
        None => None,
    };
    let normalized_sid = match changes.assigned_sid {
        Some(Some(raw)) => Some(Some(validate_assigned_identifier(&raw).map_err(
            |reason| AppError::BadRequest(format!("invalid assigned SID: {reason}")),
        )?)),
        Some(None) => Some(None),
        None => None,
    };
    if let Some(Some(code)) = &changes.assigned_squawk {
        if !is_valid_squawk(code) {
            return Err(AppError::BadRequest("invalid assigned squawk".into()));
        }
    }
    if let Some(Some(altitude_ft)) = changes.assigned_altitude_ft {
        if !is_valid_assigned_altitude(altitude_ft) {
            return Err(AppError::BadRequest("invalid assigned altitude".into()));
        }
    }
    let normalized_scratchpad = match changes.scratchpad {
        Some(Some(raw)) => Some(
            validate_scratchpad(&raw).map_err(|reason| AppError::BadRequest(reason.into()))?,
        ),
        Some(None) => Some(None),
        None => None,
    };
    if let Some(status) = changes.status {
        student.status = status;
    }
    if let Some(runway) = normalized_runway {
        student.assigned_runway = runway;
    }
    if let Some(sid) = normalized_sid {
        student.assigned_sid = sid;
    }
    if let Some(squawk) = changes.assigned_squawk {
        student.assigned_squawk = squawk;
    }
    if let Some(altitude) = changes.assigned_altitude_ft {
        student.assigned_altitude_ft = altitude;
    }
    if let Some(scratchpad) = normalized_scratchpad {
        student.scratchpad = scratchpad;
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

pub(super) fn queue_aircraft_updated(rec: &mut SessionRecord, idx: usize) -> AircraftId {
    rec.revision = rec.revision.saturating_add(1);
    rec.aircraft[idx].revision = rec.revision;
    let aircraft = rec.aircraft[idx].clone();
    let aircraft_id = aircraft.aircraft_id.clone();
    rec.events
        .pending
        .push_back(Arc::new(ServerEvent::AircraftUpdated(Box::new(
            AircraftEventPayload { aircraft },
        ))));
    aircraft_id
}

fn prepare_aircraft_updated(rec: &mut SessionRecord, idx: usize) -> PendingLog {
    let callsign = rec.aircraft[idx].callsign.clone();
    let _ = queue_aircraft_updated(rec, idx);
    PendingLog {
        log: Arc::clone(&rec.log),
        callsign: Some(callsign),
        phase_change: None,
    }
}

fn prepare_aircraft_updated_with_phase(
    rec: &mut SessionRecord,
    idx: usize,
    phase_before: AircraftPhase,
) -> PendingLog {
    let phase_after = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
    let callsign = rec.aircraft[idx].callsign.clone();
    let telemetry = AircraftTelemetry::from(&rec.aircraft[idx].physical);
    let aircraft_id = queue_aircraft_updated(rec, idx);
    let phase_change = (phase_before != phase_after).then(|| PhaseChangeRecord {
        aircraft_id,
        callsign: callsign.clone(),
        from: phase_before,
        to: phase_after,
        telemetry,
    });
    PendingLog {
        log: Arc::clone(&rec.log),
        callsign: Some(callsign),
        phase_change,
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

fn start_flight_path(rec: &mut SessionRecord, idx: usize, mut path: FlightPath) {
    path.launched = true;
    let aircraft = &mut rec.aircraft[idx];
    aircraft.physical.runway_clearance = None;
    rec.motions
        .entry(aircraft.aircraft_id.clone())
        .or_default()
        .start_flight_path(&aircraft.physical, &path);
    aircraft.draft_path = None;
    aircraft.active_path = Some(path);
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

    pub(super) fn sample_record(position_type: StudentPositionType) -> Arc<Mutex<SessionRecord>> {
        let (broadcaster, _) = broadcast::channel(8);
        Arc::new(Mutex::new(SessionRecord {
            anchors: Vec::new(),
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
            motions: Default::default(),
            session_id: SessionId::new("sess_t"),
            session_hash: SessionHash::new("join-T"),
            name: "test".into(),
            status: SessionStatus::Running,
            sector_id: SectorId::new("airport_v1"),
            sector_name: "Training Airport".into(),
            airport_icao: Some("AAAA".into()),
            atc_positions: Vec::new(),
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
        let (update, mut receiver) = {
            let mut rec = arc.lock().unwrap();
            (
                prepare_aircraft_updated(&mut rec, 0),
                rec.broadcaster.subscribe(),
            )
        };
        handle_trainer_command(
            &arc,
            "trainer",
            TrainerCommand::RemoveAircraft {
                aircraft_id: AircraftId::new("ac_t"),
            },
        )
        .unwrap();
        update.finish(LogActor::Instructor, "Set speed");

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
        assert_eq!(aircraft.student.scratchpad.as_deref(), Some("HP B"));
    }

    #[test]
    fn student_runway_and_sid_validation_trims_rejects_invalid_and_accepts_clears() {
        let arc = sample_record(StudentPositionType::Gnd);
        let aircraft_id = AircraftId::new("ac_t");
        handle_student_command(
            &arc,
            StudentCommand::AssumeAircraft {
                aircraft_id: aircraft_id.clone(),
            },
        )
        .unwrap();

        handle_student_command(
            &arc,
            StudentCommand::UpdateAircraft {
                aircraft_id: aircraft_id.clone(),
                changes: StudentAircraftChanges {
                    status: Some(StudentStatus::DepReady),
                    assigned_runway: Some(Some("  36R  ".into())),
                    assigned_sid: Some(Some("  BASO1R  ".into())),
                    ..StudentAircraftChanges::default()
                },
            },
        )
        .unwrap();
        {
            let rec = arc.lock().unwrap();
            let student = &rec.aircraft[0].student;
            assert_eq!(student.status, StudentStatus::DepReady);
            assert_eq!(student.assigned_runway.as_deref(), Some("36R"));
            assert_eq!(student.assigned_sid.as_deref(), Some("BASO1R"));
        }

        for invalid in [
            StudentAircraftChanges {
                assigned_runway: Some(Some("   ".into())),
                ..StudentAircraftChanges::default()
            },
            StudentAircraftChanges {
                assigned_runway: Some(Some("12345678901234567".into())),
                ..StudentAircraftChanges::default()
            },
            StudentAircraftChanges {
                assigned_runway: Some(Some("36R\n".into())),
                ..StudentAircraftChanges::default()
            },
            StudentAircraftChanges {
                assigned_runway: Some(Some("36Я".into())),
                ..StudentAircraftChanges::default()
            },
            StudentAircraftChanges {
                assigned_sid: Some(Some("".into())),
                ..StudentAircraftChanges::default()
            },
            StudentAircraftChanges {
                assigned_sid: Some(Some("SID_TOO_LONG_1234".into())),
                ..StudentAircraftChanges::default()
            },
            StudentAircraftChanges {
                assigned_sid: Some(Some("BASO\t1R".into())),
                ..StudentAircraftChanges::default()
            },
            StudentAircraftChanges {
                assigned_sid: Some(Some("BASO1Я".into())),
                ..StudentAircraftChanges::default()
            },
        ] {
            assert!(matches!(
                handle_student_command(
                    &arc,
                    StudentCommand::UpdateAircraft {
                        aircraft_id: aircraft_id.clone(),
                        changes: invalid,
                    },
                ),
                Err(AppError::BadRequest(_))
            ));
        }

        // Rejected updates leave previously valid fields intact.
        {
            let rec = arc.lock().unwrap();
            let student = &rec.aircraft[0].student;
            assert_eq!(student.assigned_runway.as_deref(), Some("36R"));
            assert_eq!(student.assigned_sid.as_deref(), Some("BASO1R"));
        }

        // Explicit clears succeed and Parked status roundtrips cleanly.
        handle_student_command(
            &arc,
            StudentCommand::UpdateAircraft {
                aircraft_id,
                changes: StudentAircraftChanges {
                    status: Some(StudentStatus::Parked),
                    assigned_runway: Some(None),
                    assigned_sid: Some(None),
                    ..StudentAircraftChanges::default()
                },
            },
        )
        .unwrap();
        let rec = arc.lock().unwrap();
        let student = &rec.aircraft[0].student;
        assert_eq!(student.status, StudentStatus::Parked);
        assert_eq!(student.assigned_runway, None);
        assert_eq!(student.assigned_sid, None);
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
            send(TrainerCommand::TriggerRejectedTakeoff { aircraft_id: id() }).unwrap();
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
            StopGroundAircraft, Takeoff, TriggerGoAround,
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
