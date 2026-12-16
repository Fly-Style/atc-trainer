use atc_shared::aircraft::PhysicalAircraftState;

pub(super) const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;
pub(super) const METRES_PER_SECOND_PER_KNOT: f64 = 1852.0 / 3600.0;
pub(super) const ARRIVAL_TOLERANCE_M: f64 = 0.000_01;

#[derive(Debug, Clone, Copy)]
pub(super) struct LocalPlane {
    lat_deg: f64,
    lon_deg: f64,
    east_scale: f64,
}

impl LocalPlane {
    pub(super) fn at(lat_deg: f64, lon_deg: f64) -> Self {
        Self::with_scale_at_latitude(lat_deg, lon_deg, lat_deg)
    }

    pub(super) fn with_scale_at_latitude(
        lat_deg: f64,
        lon_deg: f64,
        scale_lat_deg: f64,
    ) -> Self {
        Self {
            lat_deg,
            lon_deg,
            east_scale: (METRES_PER_DEGREE * scale_lat_deg.to_radians().cos()).max(f64::EPSILON),
        }
    }

    pub(super) fn project(self, lat_deg: f64, lon_deg: f64) -> [f64; 2] {
        let lon_delta = wrap_longitude(lon_deg - self.lon_deg);
        [
            lon_delta * self.east_scale,
            (lat_deg - self.lat_deg) * METRES_PER_DEGREE,
        ]
    }

    pub(super) fn unproject(self, [east, north]: [f64; 2]) -> (f64, f64) {
        (
            self.lat_deg + north / METRES_PER_DEGREE,
            wrap_longitude(self.lon_deg + east / self.east_scale),
        )
    }

    pub(super) fn locate(self, position: [f64; 2], aircraft: &mut PhysicalAircraftState) {
        (aircraft.lat_deg, aircraft.lon_deg) = self.unproject(position);
    }
}

pub(super) fn wrap_longitude(degrees: f64) -> f64 {
    if (-180.0..=180.0).contains(&degrees) {
        degrees
    } else {
        (degrees + 180.0).rem_euclid(360.0) - 180.0
    }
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
