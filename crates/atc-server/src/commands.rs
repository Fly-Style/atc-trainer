use crate::app::AppState;
use crate::auth::TokenSubject;
use crate::error::AppError;
use crate::sessions::SessionRecord;
use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPath, LabelControlState, MovementMode, PathPoint,
    PhysicalAircraftState, StudentAircraftState, TargetAltitude,
};
use atc_shared::ids::{AircraftId, SessionId};
use atc_shared::protocol::{
    AircraftEventPayload, AircraftRemovedPayload, ClientEvent, ServerEvent, StudentAircraftChanges,
    StudentCommand, TrainerCommand,
};
use atc_shared::role::StudentPositionType;
use atc_shared::validation::{is_valid_coordinates, is_valid_squawk};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::sleep;

pub async fn handle_client_event(
    state: AppState,
    session_id: SessionId,
    subject: TokenSubject,
    event: ClientEvent,
) -> Result<(), AppError> {
    let arc = state
        .registry
        .get(&session_id)
        .ok_or(AppError::SessionNotFound)?;
    match (subject, event) {
        (TokenSubject::Trainer { trainer_id }, ClientEvent::TrainerCommand(env)) => {
            handle_trainer_command(&arc, trainer_id.as_str(), env.command)
        }
        (TokenSubject::Trainer { .. }, ClientEvent::StudentCommand(_)) => Err(AppError::Forbidden),
        (TokenSubject::Student { .. }, ClientEvent::StudentCommand(env)) => {
            handle_student_command(&arc, env.command)
        }
        (TokenSubject::Student { .. }, ClientEvent::TrainerCommand(_)) => Err(AppError::Forbidden),
    }
}

fn handle_trainer_command(
    arc: &Arc<Mutex<SessionRecord>>,
    actor: &str,
    command: TrainerCommand,
) -> Result<(), AppError> {
    match command {
        TrainerCommand::SpawnAircraft {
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
        } => {
            if !is_valid_coordinates(lat_deg, lon_deg) || !(0.0..=360.0).contains(&heading_deg) {
                return Err(AppError::BadRequest(
                    "invalid aircraft position or heading".into(),
                ));
            }
            if let Some(path) = &initial_path {
                validate_path(path)?;
            }
            let mut rec = arc.lock().unwrap();
            let aircraft_id = AircraftId::new(format!("ac_{}", crate::sessions::rand_suffix(6)));
            let mut aircraft = AircraftState {
                aircraft_id: aircraft_id.clone(),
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
            let event = add_aircraft(&mut rec, aircraft, actor, "spawn_aircraft", "spawned");
            let _ = rec.broadcaster.send(event);
            Ok(())
        }
        TrainerCommand::RemoveAircraft { aircraft_id } => {
            let mut rec = arc.lock().unwrap();
            let idx = aircraft_index(&rec, &aircraft_id)?;
            rec.aircraft.remove(idx);
            rec.revision = rec.revision.saturating_add(1);
            rec.log
                .write(actor, Some(&aircraft_id), "remove_aircraft", "removed");
            let _ = rec
                .broadcaster
                .send(ServerEvent::AircraftRemoved(AircraftRemovedPayload {
                    aircraft_id,
                    revision: rec.revision,
                }));
            Ok(())
        }
        TrainerCommand::SetActiveRunway { runway } => {
            let mut rec = arc.lock().unwrap();
            rec.bump_and_broadcast(None, Some(runway));
            Ok(())
        }
        TrainerCommand::SetSpeed {
            aircraft_id,
            target_speed_kt,
        } => {
            let mut rec = arc.lock().unwrap();
            let idx = aircraft_index(&rec, &aircraft_id)?;
            if rec.aircraft[idx].physical.movement_mode == MovementMode::Airborne {
                rec.aircraft[idx].physical.air_speed_kt = Some(target_speed_kt);
            }
            rec.aircraft[idx].physical.ground_speed_kt = target_speed_kt;
            emit_aircraft_updated(
                &mut rec,
                idx,
                actor,
                "set_speed",
                &format!("{target_speed_kt} kt"),
            );
            Ok(())
        }
        TrainerCommand::SetPath {
            aircraft_id,
            mut path,
        } => {
            validate_path(&path)?;
            let mut rec = arc.lock().unwrap();
            let idx = aircraft_index(&rec, &aircraft_id)?;
            path.launched = false;
            let point_count = path.points.len();
            rec.aircraft[idx].draft_path = Some(path);
            emit_aircraft_updated(
                &mut rec,
                idx,
                actor,
                "set_path",
                &format!("{point_count} points, launch pending"),
            );
            Ok(())
        }
        TrainerCommand::LaunchPath { aircraft_id } => {
            let mut rec = arc.lock().unwrap();
            let idx = aircraft_index(&rec, &aircraft_id)?;
            let aircraft = &mut rec.aircraft[idx];
            let path = aircraft
                .draft_path
                .take()
                .ok_or_else(|| AppError::BadRequest("no draft path".into()))?;
            start_path(arc, aircraft, path);
            emit_aircraft_updated(&mut rec, idx, actor, "launch_path", "movement started");
            Ok(())
        }
        TrainerCommand::StopGroundAircraft { aircraft_id } => {
            let mut rec = arc.lock().unwrap();
            let idx = aircraft_index(&rec, &aircraft_id)?;
            if rec.aircraft[idx].physical.movement_mode != MovementMode::Airborne {
                rec.aircraft[idx].active_path = None;
                rec.aircraft[idx].draft_path = None;
                rec.aircraft[idx].path_run_id = rec.aircraft[idx].path_run_id.saturating_add(1);
                rec.aircraft[idx].physical.ground_speed_kt = 0.0;
                emit_aircraft_updated(&mut rec, idx, actor, "stop_ground_aircraft", "stopped");
            }
            Ok(())
        }
        TrainerCommand::TriggerGoAround { aircraft_id } => {
            let mut rec = arc.lock().unwrap();
            let idx = aircraft_index(&rec, &aircraft_id)?;
            let path = go_around_path(&rec.aircraft[idx].physical, &rec.active_runway);
            start_path(arc, &mut rec.aircraft[idx], path);
            emit_aircraft_updated(&mut rec, idx, actor, "trigger_go_around", "runway heading");
            Ok(())
        }
        TrainerCommand::TriggerRejectedTakeoff { aircraft_id } => {
            let mut rec = arc.lock().unwrap();
            let idx = aircraft_index(&rec, &aircraft_id)?;
            rec.aircraft[idx].active_path = None;
            rec.aircraft[idx].draft_path = None;
            rec.aircraft[idx].path_run_id = rec.aircraft[idx].path_run_id.saturating_add(1);
            rec.aircraft[idx].physical.ground_speed_kt = 0.0;
            rec.aircraft[idx].physical.movement_mode = MovementMode::Holding;
            emit_aircraft_updated(&mut rec, idx, actor, "trigger_rejected_takeoff", "rejected");
            Ok(())
        }
        TrainerCommand::PauseSession => {
            let mut rec = arc.lock().unwrap();
            rec.log.write(actor, None, "pause_session", "paused");
            rec.bump_and_broadcast(Some(atc_shared::session::SessionStatus::Paused), None);
            Ok(())
        }
        TrainerCommand::ResumeSession => {
            let mut rec = arc.lock().unwrap();
            rec.log.write(actor, None, "resume_session", "running");
            rec.bump_and_broadcast(Some(atc_shared::session::SessionStatus::Running), None);
            Ok(())
        }
    }
}

fn handle_student_command(
    arc: &Arc<Mutex<SessionRecord>>,
    command: StudentCommand,
) -> Result<(), AppError> {
    let mut rec = arc.lock().unwrap();
    let actor = match rec.student_position.as_ref().map(|p| p.position_type) {
        Some(StudentPositionType::Gnd) => "student:position_gnd",
        Some(StudentPositionType::Twr) => "student:position_twr",
        None => "student",
    };
    match command {
        StudentCommand::AssumeAircraft { aircraft_id } => {
            let idx = aircraft_index(&rec, &aircraft_id)?;
            rec.aircraft[idx].student.label_control = LabelControlState::Assumed;
            emit_aircraft_updated(&mut rec, idx, actor, "assume_aircraft", "assumed");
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
            emit_aircraft_updated(&mut rec, idx, actor, "update_aircraft", "updated");
        }
        StudentCommand::HandoffAircraft { aircraft_id } => {
            let idx = aircraft_index(&rec, &aircraft_id)?;
            rec.aircraft[idx].student.label_control = LabelControlState::Transferred;
            emit_aircraft_updated(&mut rec, idx, actor, "handoff_aircraft", "handed off");
        }
    }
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

fn aircraft_index(rec: &SessionRecord, aircraft_id: &AircraftId) -> Result<usize, AppError> {
    rec.aircraft
        .iter()
        .position(|aircraft| aircraft.aircraft_id == *aircraft_id)
        .ok_or(AppError::AircraftNotFound)
}

fn emit_aircraft_updated(
    rec: &mut SessionRecord,
    idx: usize,
    actor: &str,
    action: &str,
    result: &str,
) {
    rec.revision = rec.revision.saturating_add(1);
    rec.aircraft[idx].revision = rec.revision;
    let aircraft = rec.aircraft[idx].clone();
    rec.log
        .write(actor, Some(&aircraft.aircraft_id), action, result);
    let _ = rec
        .broadcaster
        .send(ServerEvent::AircraftUpdated(AircraftEventPayload {
            aircraft,
        }));
}

fn add_aircraft(
    rec: &mut SessionRecord,
    mut aircraft: AircraftState,
    actor: &str,
    action: &str,
    result: &str,
) -> ServerEvent {
    rec.revision = rec.revision.saturating_add(1);
    aircraft.revision = rec.revision;
    rec.log
        .write(actor, Some(&aircraft.aircraft_id), action, result);
    rec.aircraft.push(aircraft.clone());
    ServerEvent::AircraftCreated(AircraftEventPayload { aircraft })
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
        let rec = arc.lock().unwrap();
        if let Ok(idx) = aircraft_index(&rec, &aircraft_id) {
            let physical = &rec.aircraft[idx].physical;
            (physical.lat_deg, physical.lon_deg, physical.altitude_ft)
        } else {
            return;
        }
    };

    for point in path.points {
        let lat_delta = point.lat_deg - previous.0;
        let lon_delta = wrap_longitude(point.lon_deg - previous.1);
        let mean_lat = (point.lat_deg + previous.0) / 2.0;
        // Convert the existing local segment interpolation to nautical miles.
        let distance_nm = 60.0 * lat_delta.hypot(lon_delta * mean_lat.to_radians().cos());
        let speed_kt = f64::from(point.target_speed_kt.max(1.0));
        let duration_s = if distance_nm > 0.01 {
            distance_nm / speed_kt * 3600.0
        } else {
            0.25
        };
        let steps = (duration_s / 0.2).ceil().max(1.0) as u32;

        for step in 1..=steps {
            loop {
                let advanced = {
                    let mut rec = arc.lock().unwrap();
                    let Ok(idx) = aircraft_index(&rec, &aircraft_id) else {
                        return;
                    };
                    if rec.aircraft[idx].path_run_id != run_id {
                        return;
                    }
                    if rec.status == atc_shared::session::SessionStatus::Paused {
                        false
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
                                physical.altitude_ft =
                                    previous.2 + (value_ft as f32 - previous.2) * fraction as f32;
                                physical.air_speed_kt = Some(point.target_speed_kt);
                            }
                        }
                        emit_aircraft_updated(
                            &mut rec,
                            idx,
                            "system:path",
                            "path_step",
                            "position updated",
                        );
                        true
                    }
                };
                sleep(Duration::from_millis(200)).await;
                if advanced {
                    break;
                }
            }
        }
        previous = (
            point.lat_deg,
            point.lon_deg,
            match point.target_altitude {
                TargetAltitude::Gnd => 0.0,
                TargetAltitude::MslFt { value_ft } => value_ft as f32,
            },
        );
    }

    let mut rec = arc.lock().unwrap();
    if let Ok(idx) = aircraft_index(&rec, &aircraft_id) {
        if rec.aircraft[idx].path_run_id == run_id {
            rec.aircraft[idx].active_path = None;
            emit_aircraft_updated(&mut rec, idx, "system:path", "path_complete", "completed");
        }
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
    let target_lat =
        (lat.sin() * distance.cos() + lat.cos() * distance.sin() * course.cos()).asin();
    let lon_offset = (course.sin() * distance.sin() * lat.cos())
        .atan2(distance.cos() - lat.sin() * target_lat.sin());
    FlightPath {
        points: vec![PathPoint {
            seq: 1,
            lat_deg: target_lat.to_degrees(),
            lon_deg: wrap_longitude(aircraft.lon_deg + lon_offset.to_degrees()),
            target_speed_kt: aircraft.air_speed_kt.unwrap_or(140.0),
            target_altitude: TargetAltitude::MslFt {
                value_ft: (aircraft.altitude_ft + 1000.0) as i32,
            },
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
            state,
            session_id,
            TokenSubject::Trainer { trainer_id },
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
