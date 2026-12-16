use std::borrow::Cow;

use atc_shared::aircraft::{aviation_heading, AirborneTargets, RunwayClearance, TurnDirection};
use atc_shared::pattern::PatternDirection;
use atc_shared::performance::AircraftPerformance;
use atc_shared::rules;

use crate::error::AppError;
use crate::sessions::SessionRecord;
use crate::sim::{AirborneMotion, MotionStart};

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

fn preserved_takeoff_clearance(clearance: &Option<RunwayClearance>) -> Option<RunwayClearance> {
    match clearance {
        Some(RunwayClearance::Takeoff { runway }) => Some(RunwayClearance::Takeoff {
            runway: runway.clone(),
        }),
        _ => None,
    }
}

fn current_vectoring_state(rec: &SessionRecord, idx: usize) -> (f64, Option<f64>) {
    let aircraft = &rec.aircraft[idx];
    let existing_alt_ft = rec
        .motions
        .get(&aircraft.aircraft_id)
        .and_then(|motion| {
            motion
                .airborne()
                .map(|m| m.target().altitude_ft)
                .or_else(|| motion.approach().and_then(|a| a.altitude_override_ft()))
                .or_else(|| motion.direct_to().map(|d| d.target_altitude_ft()))
        })
        .or_else(|| {
            aircraft
                .physical
                .airborne_targets
                .and_then(|t| t.altitude_ft)
                .map(f64::from)
        })
        .unwrap_or_else(|| f64::from(current_altitude_ft(aircraft.physical.altitude_ft)));
    let existing_speed_override = rec
        .motions
        .get(&aircraft.aircraft_id)
        .and_then(|motion| {
            motion
                .airborne()
                .and_then(|m| m.speed_override_kt())
                .or_else(|| motion.approach().and_then(|a| a.speed_override_kt()))
                .or_else(|| motion.direct_to().and_then(|d| d.speed_override_kt()))
        })
        .or_else(|| {
            aircraft
                .physical
                .airborne_targets
                .and_then(|t| t.speed_kt)
                .map(f64::from)
        });
    (existing_alt_ft, existing_speed_override)
}

/// Assign a target heading (`1..=360`, with `0` normalized to `360`) and turn direction to an
/// airborne aircraft outside a traffic pattern.
///
/// Cancels any active landing approach, direct-to-point departure, or `FlightPath` into free
/// vectoring while preserving the aircraft's current target altitude, speed override, and any
/// active takeoff departure clearance.
pub(super) fn assign_heading(
    rec: &mut SessionRecord,
    idx: usize,
    heading_deg: u16,
    turn_direction: TurnDirection,
) -> Result<Cow<'static, str>, AppError> {
    let (performance, normalized) = rules::assign_heading(&rec.aircraft[idx], heading_deg)?;
    let (existing_alt_ft, existing_speed_override) = current_vectoring_state(rec, idx);
    let clearance = preserved_takeoff_clearance(&rec.aircraft[idx].physical.runway_clearance);

    let mut targets = rec.aircraft[idx]
        .physical
        .airborne_targets
        .unwrap_or_default();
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

    let mut motion = AirborneMotion::with_normal_speed(
        performance,
        f64::from(normalized % 360),
        turn_direction,
        existing_alt_ft,
    );
    motion.set_speed_override(existing_speed_override);
    rec.start_motion(
        idx,
        MotionStart::Airborne {
            motion,
            targets: Some(targets),
            runway_clearance: clearance,
        },
    );

    Ok(Cow::Owned(match turn_direction {
        TurnDirection::Shortest => format!("Assigned heading {normalized:03}°"),
        TurnDirection::Left => format!("Assigned heading {normalized:03}° (Left)"),
        TurnDirection::Right => format!("Assigned heading {normalized:03}° (Right)"),
    }))
}

/// Fly continuous 360° orbits at the current altitude until a new heading is assigned.
pub(super) fn orbit(
    rec: &mut SessionRecord,
    idx: usize,
    direction: PatternDirection,
) -> Result<Cow<'static, str>, AppError> {
    rules::vector(&rec.aircraft[idx])?;
    let performance = AircraftPerformance::for_model(rec.aircraft[idx].model());
    let (existing_alt_ft, existing_speed_override) = current_vectoring_state(rec, idx);
    let clearance = preserved_takeoff_clearance(&rec.aircraft[idx].physical.runway_clearance);
    let heading_u16 = aviation_heading(f64::from(rec.aircraft[idx].physical.heading_deg));

    let mut targets = rec.aircraft[idx]
        .physical
        .airborne_targets
        .unwrap_or_default();
    targets.heading_deg = None;
    targets.turn_direction = TurnDirection::Shortest;
    if targets.altitude_ft.is_none() {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "target altitude is bounded within performance ceiling"
        )]
        let alt_i32 = existing_alt_ft.max(0.0).round() as i32;
        targets.altitude_ft = Some(alt_i32);
    }

    let mut motion = AirborneMotion::with_normal_speed(
        performance,
        f64::from(heading_u16 % 360),
        TurnDirection::Shortest,
        existing_alt_ft,
    );
    motion.set_speed_override(existing_speed_override);
    motion.set_orbit(direction);
    rec.start_motion(
        idx,
        MotionStart::Airborne {
            motion,
            targets: Some(targets),
            runway_clearance: clearance,
        },
    );

    Ok(Cow::Owned(format!(
        "Instructed to make {} orbit",
        super::pattern::pattern_direction_word(direction)
    )))
}

/// Assign a target field-relative altitude in feet to an airborne aircraft outside a traffic pattern.
///
/// Updates an active `Approach`, `AirborneMotion`, or `DirectToPoint` in place without cancelling
/// lateral navigation; falls back to starting heading-hold vectoring otherwise.
pub(super) fn assign_altitude(
    rec: &mut SessionRecord,
    idx: usize,
    altitude_ft: i32,
) -> Result<Cow<'static, str>, AppError> {
    let performance = rules::assign_altitude(&rec.aircraft[idx], altitude_ft)?;

    let aircraft_id = rec.aircraft[idx].aircraft_id.clone();
    let mut targets = rec.aircraft[idx]
        .physical
        .airborne_targets
        .unwrap_or_default();
    targets.altitude_ft = Some(altitude_ft);
    rec.aircraft[idx].physical.airborne_targets = Some(targets);

    if let Some(motion) = rec.motions.get_mut(&aircraft_id) {
        if let Some(approach) = motion.approach_mut() {
            approach.set_altitude_override(Some(f64::from(altitude_ft)));
            return Ok(Cow::Owned(format!("Assigned altitude {altitude_ft} ft")));
        }
        if let Some(airborne) = motion.airborne_mut() {
            airborne.set_altitude(f64::from(altitude_ft));
            return Ok(Cow::Owned(format!("Assigned altitude {altitude_ft} ft")));
        }
        if let Some(direct) = motion.direct_to_mut() {
            direct.set_altitude(f64::from(altitude_ft));
            return Ok(Cow::Owned(format!("Assigned altitude {altitude_ft} ft")));
        }
    }

    start_heading_hold(rec, idx, performance, targets, altitude_ft, targets.speed_kt);
    Ok(Cow::Owned(format!("Assigned altitude {altitude_ft} ft")))
}

/// Assign a target True Airspeed in knots (bounded by the aircraft's performance envelope) to an
/// airborne aircraft outside a traffic pattern, or resume normal phase speed when `speed_kt` is `None`.
///
/// Updates an active `Approach`, `AirborneMotion`, or `DirectToPoint` in place without cancelling
/// lateral navigation; falls back to starting heading-hold vectoring otherwise.
pub(super) fn assign_speed(
    rec: &mut SessionRecord,
    idx: usize,
    speed_kt: Option<u16>,
) -> Result<Cow<'static, str>, AppError> {
    let performance = rules::assign_speed(&rec.aircraft[idx], speed_kt)?;

    let aircraft_id = rec.aircraft[idx].aircraft_id.clone();
    let mut targets = rec.aircraft[idx]
        .physical
        .airborne_targets
        .unwrap_or_default();
    targets.speed_kt = speed_kt;
    rec.aircraft[idx].physical.airborne_targets = Some(targets);

    let speed_opt = speed_kt.map(f64::from);
    if let Some(motion) = rec.motions.get_mut(&aircraft_id) {
        if let Some(approach) = motion.approach_mut() {
            approach.set_speed_override(speed_opt);
            return Ok(describe_speed(speed_kt));
        }
        if let Some(airborne) = motion.airborne_mut() {
            airborne.set_speed_override(speed_opt);
            return Ok(describe_speed(speed_kt));
        }
        if let Some(direct) = motion.direct_to_mut() {
            direct.set_speed_override(speed_opt);
            return Ok(describe_speed(speed_kt));
        }
    }

    let alt_ft = targets
        .altitude_ft
        .unwrap_or_else(|| current_altitude_ft(rec.aircraft[idx].physical.altitude_ft));
    start_heading_hold(rec, idx, performance, targets, alt_ft, speed_kt);
    Ok(describe_speed(speed_kt))
}

fn start_heading_hold(
    rec: &mut SessionRecord,
    idx: usize,
    performance: AircraftPerformance,
    targets: AirborneTargets,
    alt_ft: i32,
    speed_kt: Option<u16>,
) {
    let heading_u16 = targets
        .heading_deg
        .unwrap_or_else(|| aviation_heading(f64::from(rec.aircraft[idx].physical.heading_deg)));
    let clearance = preserved_takeoff_clearance(&rec.aircraft[idx].physical.runway_clearance);
    let mut airborne = AirborneMotion::with_normal_speed(
        performance,
        f64::from(heading_u16 % 360),
        targets.turn_direction,
        f64::from(alt_ft),
    );
    airborne.set_speed_override(speed_kt.map(f64::from));
    rec.start_motion(
        idx,
        MotionStart::Airborne {
            motion: airborne,
            targets: Some(targets),
            runway_clearance: clearance,
        },
    );
}

fn describe_speed(speed_kt: Option<u16>) -> Cow<'static, str> {
    match speed_kt {
        Some(spd) => Cow::Owned(format!("Assigned speed {spd} kt")),
        None => Cow::Borrowed("Resumed normal phase speed"),
    }
}
