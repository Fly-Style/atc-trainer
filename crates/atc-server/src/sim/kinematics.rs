use atc_shared::aircraft::PhysicalAircraftState;
pub(super) use atc_shared::geo::{
    wrap_longitude, LocalPlane, ARRIVAL_TOLERANCE_M, METRES_PER_SECOND_PER_KNOT,
};

pub(super) fn locate_aircraft(
    plane: LocalPlane,
    position: [f64; 2],
    aircraft: &mut PhysicalAircraftState,
) {
    (aircraft.lat_deg, aircraft.lon_deg) = plane.unproject(position);
}

pub(super) fn normalize_heading_f32(degrees: f64) -> f32 {
    if !degrees.is_finite() {
        return 0.0;
    }
    (degrees.rem_euclid(360.0) as f32).rem_euclid(360.0)
}

pub(super) fn sanitize_speed(speed_kt: f32) -> f64 {
    let speed = f64::from(speed_kt);
    if speed.is_finite() {
        speed.max(0.0)
    } else {
        0.0
    }
}

pub(super) fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

// Solve for the end-of-tick speed such that this tick's travel plus the
// remaining braking distance fits before the stop or lower speed limit.
// Once a speed limit is reached, its braking envelope levels out at that speed.
pub(super) fn braking_limit(
    distance_m: f64,
    limit: f64,
    speed: f64,
    decel: f64,
    dt_secs: f64,
) -> f64 {
    let distance = distance_m / METRES_PER_SECOND_PER_KNOT;
    let half_step = 0.5 * decel * dt_secs;
    ((half_step.powi(2) + limit.powi(2) + 2.0 * decel * (distance - speed * dt_secs * 0.5))
        .max(0.0)
        .sqrt()
        - half_step)
        .max(limit)
}

pub(super) fn advance_speed(
    speed: f64,
    target: f64,
    accel: f64,
    decel: f64,
    dt_secs: f64,
) -> (f64, f64) {
    if !speed.is_finite() || !target.is_finite() {
        return (0.0, 0.0);
    }
    let speed = speed.max(0.0);
    let target = target.max(0.0);
    let next = target.clamp((speed - decel * dt_secs).max(0.0), speed + accel * dt_secs);
    let travel = 0.5 * (speed + next) * dt_secs * METRES_PER_SECOND_PER_KNOT;
    (next, travel)
}
