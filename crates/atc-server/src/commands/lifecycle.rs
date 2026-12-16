use std::borrow::Cow;

use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, MovementMode, PhysicalAircraftState, StudentAircraftState,
};
use atc_shared::ground::GroundState;
use atc_shared::ids::AircraftId;
use atc_shared::protocol::SpawnAircraftPayload;
use atc_shared::session::SessionStatus;
use atc_shared::validation::is_valid_coordinates;

use crate::error::AppError;
use crate::phase::AircraftPhase;
use crate::sessions::{prefixed_id, SessionRecord};
use crate::sim::MotionStart;

use super::{aircraft_index, flight_path, CommandLog};

/// Validate and spawn a manual aircraft into the session, launching its initial path if airborne.
pub(super) fn spawn_aircraft(
    rec: &mut SessionRecord,
    payload: SpawnAircraftPayload,
) -> Result<CommandLog, AppError> {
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
        flight_path::validate_path(path)?;
    }

    let aircraft_id = AircraftId::new(prefixed_id("ac_", 6));
    let mut aircraft = AircraftState {
        aircraft_id,
        origin: AircraftOrigin::Manual,
        callsign,
        aircraft_type,
        wake_turbulence,
        flight_plan,
        physical: PhysicalAircraftState {
            movement_mode,
            squawk_mode,
            ground_state: if movement_mode == MovementMode::Airborne {
                GroundState::Flight
            } else {
                GroundState::New
            },
            ..PhysicalAircraftState::parked_at(lat_deg, lon_deg, heading_deg)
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
    let revision = rec.next_revision();
    aircraft.revision = revision;
    let idx = rec.aircraft.len();
    rec.aircraft.push(aircraft);
    if let Some(path) = initial_flight_path {
        rec.start_motion(idx, MotionStart::FlightPath(path));
    }
    let callsign = rec.aircraft[idx].callsign.clone();
    let initial_phase = AircraftPhase::from_physical(&rec.aircraft[idx].physical);
    let aircraft_type = rec.aircraft[idx].aircraft_type.clone();
    rec.queue_aircraft_created(idx);
    Ok(CommandLog::Text {
        callsign: Some(callsign),
        message: Cow::Owned(format!("Spawned {aircraft_type} ({initial_phase})")),
    })
}

/// Remove an aircraft and any active motion from the session.
pub(super) fn remove_aircraft(
    rec: &mut SessionRecord,
    aircraft_id: AircraftId,
) -> Result<CommandLog, AppError> {
    let idx = aircraft_index(rec, &aircraft_id)?;
    let callsign = rec.aircraft.remove(idx).callsign;
    rec.motions.remove(&aircraft_id);
    rec.queue_aircraft_removed(aircraft_id);
    Ok(CommandLog::Text {
        callsign: Some(callsign),
        message: Cow::Borrowed("Removed aircraft from session"),
    })
}

/// Update the active runway and queue a `SessionUpdated` broadcast.
pub(super) fn set_active_runway(rec: &mut SessionRecord, runway: String) -> CommandLog {
    let message = Cow::Owned(format!("Active runway changed to {runway}"));
    rec.queue_session_update(None, Some(runway));
    CommandLog::Text {
        callsign: None,
        message,
    }
}

/// Pause the training session and queue a `SessionUpdated` broadcast.
pub(super) fn pause_session(rec: &mut SessionRecord) -> CommandLog {
    rec.queue_session_update(Some(SessionStatus::Paused), None);
    CommandLog::Text {
        callsign: None,
        message: Cow::Borrowed("Paused training session"),
    }
}

/// Resume the training session and queue a `SessionUpdated` broadcast.
pub(super) fn resume_session(rec: &mut SessionRecord) -> CommandLog {
    rec.queue_session_update(Some(SessionStatus::Running), None);
    CommandLog::Text {
        callsign: None,
        message: Cow::Borrowed("Resumed training session"),
    }
}
