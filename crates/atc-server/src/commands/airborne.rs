use atc_shared::aircraft::{
    normalize_aviation_heading, MovementMode, RunwayClearance, TurnDirection,
};
use atc_shared::ground::GroundState;
use atc_shared::pattern::PatternDirection;
use atc_shared::performance::AircraftPerformance;

use crate::error::AppError;
use crate::sessions::SessionRecord;
use crate::sim::AirborneMotion;

fn bad_request(message: impl Into<String>) -> AppError {
    AppError::BadRequest(message.into())
}

fn ensure_vectorable(rec: &SessionRecord, idx: usize) -> Result<AircraftPerformance, AppError> {
    let aircraft = &rec.aircraft[idx];
    if aircraft.physical.ground_state != GroundState::Flight
        || aircraft.physical.movement_mode != MovementMode::Airborne
    {
        return Err(bad_request(
            "Airborne vectoring commands require an airborne aircraft",
        ));
    }
    if aircraft.physical.traffic_pattern.is_some() {
        return Err(bad_request(
            "Airborne vectoring commands are not available inside a VFR traffic pattern",
        ));
    }
    Ok(AircraftPerformance::for_model(aircraft.model()))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rem_euclid(360.0).round() is guaranteed finite in 0..=360"
)]
fn current_aviation_heading(heading_deg: f32) -> u16 {
    let norm = if heading_deg.is_finite() {
        heading_deg.rem_euclid(360.0)
    } else {
        0.0
    };
    let rounded = (norm.round() as u16) % 360;
    if rounded == 0 {
        360
    } else {
        rounded
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "sanitized finite altitude_ft is bounded well within i32"
)]
fn current_altitude_ft(altitude_ft: f32) -> i32 {
    if altitude_ft.is_finite() {
        altitude_ft.max(0.0).round() as i32
    } else {
        0
    }
}

/// Assign a target heading (`1..=360`, with `0` normalized to `360`) and turn direction to an
/// airborne aircraft outside a traffic pattern.
///
/// Cancels any active landing approach or `FlightPath` into free vectoring while preserving the
/// aircraft's current target altitude and speed mode (assigned or normal phase speed).
pub(super) fn assign_heading(
    rec: &mut SessionRecord,
    idx: usize,
    heading_deg: u16,
    turn_direction: TurnDirection,
) -> Result<u16, AppError> {
    let performance = ensure_vectorable(rec, idx)?;
    let normalized = normalize_aviation_heading(heading_deg).ok_or_else(|| {
        bad_request(format!(
            "Heading {heading_deg} is out of range (expected 0..=360)"
        ))
    })?;

    let aircraft_id = rec.aircraft[idx].aircraft_id.clone();
    let existing_alt_ft = rec
        .motions
        .get(&aircraft_id)
        .and_then(|motion| {
            motion
                .airborne()
                .map(|m| m.target().altitude_ft)
                .or_else(|| motion.approach().and_then(|a| a.altitude_override_ft()))
        })
        .or_else(|| {
            rec.aircraft[idx]
                .physical
                .airborne_targets
                .and_then(|t| t.altitude_ft)
                .map(f64::from)
        })
        .unwrap_or_else(|| f64::from(current_altitude_ft(rec.aircraft[idx].physical.altitude_ft)));
    let existing_speed_override = rec
        .motions
        .get(&aircraft_id)
        .and_then(|motion| {
            motion
                .airborne()
                .and_then(|m| m.speed_override_kt())
                .or_else(|| motion.approach().and_then(|a| a.speed_override_kt()))
        })
        .or_else(|| {
            rec.aircraft[idx]
                .physical
                .airborne_targets
                .and_then(|t| t.speed_kt)
                .map(f64::from)
        });

    let aircraft = &mut rec.aircraft[idx];
    if matches!(
        aircraft.physical.runway_clearance,
        Some(RunwayClearance::Landing { .. })
    ) {
        aircraft.physical.runway_clearance = None;
    }
    aircraft.draft_path = None;
    aircraft.active_path = None;

    let mut targets = aircraft.physical.airborne_targets.unwrap_or_default();
    targets.heading_deg = Some(normalized);
    targets.turn_direction = turn_direction;
    if targets.altitude_ft.is_none() {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "target altitude is bounded within performance ceiling"
        )]
        let alt_i32 = existing_alt_ft.max(0.0).round() as i32;
        targets.altitude_ft = Some(alt_i32);
    }
    aircraft.physical.airborne_targets = Some(targets);

    let mut motion = AirborneMotion::with_normal_speed(
        performance,
        f64::from(normalized % 360),
        turn_direction,
        existing_alt_ft,
    );
    motion.set_speed_override(existing_speed_override);
    rec.motions
        .entry(aircraft_id)
        .or_default()
        .set_airborne(motion);
    Ok(normalized)
}

/// Fly continuous 360° orbits at the current altitude until a new heading is assigned.
pub(super) fn orbit(
    rec: &mut SessionRecord,
    idx: usize,
    direction: PatternDirection,
) -> Result<(), AppError> {
    ensure_vectorable(rec, idx)?;
    let heading_u16 = current_aviation_heading(rec.aircraft[idx].physical.heading_deg);
    assign_heading(rec, idx, heading_u16, TurnDirection::Shortest)?;
    let aircraft = &mut rec.aircraft[idx];
    if let Some(targets) = aircraft.physical.airborne_targets.as_mut() {
        targets.heading_deg = None;
    }
    if let Some(motion) = rec
        .motions
        .get_mut(&aircraft.aircraft_id)
        .and_then(crate::sim::AircraftMotion::airborne_mut)
    {
        motion.set_orbit(match direction {
            PatternDirection::Left => TurnDirection::Left,
            PatternDirection::Right => TurnDirection::Right,
        });
    }
    Ok(())
}

/// Assign a target MSL altitude in feet to an airborne aircraft outside a traffic pattern.
pub(super) fn assign_altitude(
    rec: &mut SessionRecord,
    idx: usize,
    altitude_ft: i32,
) -> Result<i32, AppError> {
    let performance = ensure_vectorable(rec, idx)?;
    let max_alt_ft = performance.max_altitude_i32();
    if altitude_ft < 0 || altitude_ft > max_alt_ft {
        let model = rec.aircraft[idx].aircraft_type.as_str();
        return Err(bad_request(format!(
            "Target altitude {altitude_ft} ft is outside {model} envelope (0–{max_alt_ft} ft)"
        )));
    }

    let aircraft_id = rec.aircraft[idx].aircraft_id.clone();
    let mut targets = rec.aircraft[idx]
        .physical
        .airborne_targets
        .unwrap_or_default();
    targets.altitude_ft = Some(altitude_ft);
    rec.aircraft[idx].physical.airborne_targets = Some(targets);

    let motion = rec.motions.entry(aircraft_id).or_default();
    if let Some(approach) = motion.approach_mut() {
        approach.set_altitude_override(Some(f64::from(altitude_ft)));
        return Ok(altitude_ft);
    }
    if let Some(airborne) = motion.airborne_mut() {
        airborne.set_altitude(f64::from(altitude_ft));
        return Ok(altitude_ft);
    }

    let aircraft = &mut rec.aircraft[idx];
    let heading_u16 = targets
        .heading_deg
        .unwrap_or_else(|| current_aviation_heading(aircraft.physical.heading_deg));
    let mut airborne = AirborneMotion::with_normal_speed(
        performance,
        f64::from(heading_u16 % 360),
        targets.turn_direction,
        f64::from(altitude_ft),
    );
    airborne.set_speed_override(targets.speed_kt.map(f64::from));
    aircraft.draft_path = None;
    aircraft.active_path = None;
    motion.set_airborne(airborne);
    Ok(altitude_ft)
}

/// Assign a target True Airspeed in knots (bounded by the aircraft's performance envelope) to an
/// airborne aircraft outside a traffic pattern, or resume normal phase speed when `speed_kt` is `None`.
pub(super) fn assign_speed(
    rec: &mut SessionRecord,
    idx: usize,
    speed_kt: Option<u16>,
) -> Result<Option<u16>, AppError> {
    let performance = ensure_vectorable(rec, idx)?;
    if let Some(spd) = speed_kt {
        let (min_kt, max_kt) = performance.speed_envelope_kt();
        if spd < min_kt || spd > max_kt {
            let model = rec.aircraft[idx].aircraft_type.as_str();
            return Err(bad_request(format!(
                "Target speed {spd} kt is outside {model} operating envelope ({min_kt}–{max_kt} kt)"
            )));
        }
    }

    let aircraft_id = rec.aircraft[idx].aircraft_id.clone();
    let mut targets = rec.aircraft[idx]
        .physical
        .airborne_targets
        .unwrap_or_default();
    targets.speed_kt = speed_kt;
    rec.aircraft[idx].physical.airborne_targets = Some(targets);

    let speed_opt = speed_kt.map(f64::from);
    let motion = rec.motions.entry(aircraft_id).or_default();
    if let Some(approach) = motion.approach_mut() {
        approach.set_speed_override(speed_opt);
        return Ok(speed_kt);
    }
    if let Some(airborne) = motion.airborne_mut() {
        airborne.set_speed_override(speed_opt);
        return Ok(speed_kt);
    }

    let aircraft = &mut rec.aircraft[idx];
    let heading_u16 = targets
        .heading_deg
        .unwrap_or_else(|| current_aviation_heading(aircraft.physical.heading_deg));
    let alt_ft = targets
        .altitude_ft
        .unwrap_or_else(|| current_altitude_ft(aircraft.physical.altitude_ft));
    let mut airborne = AirborneMotion::with_normal_speed(
        performance,
        f64::from(heading_u16 % 360),
        targets.turn_direction,
        f64::from(alt_ft),
    );
    airborne.set_speed_override(speed_opt);
    aircraft.draft_path = None;
    aircraft.active_path = None;
    motion.set_airborne(airborne);
    Ok(speed_kt)
}
