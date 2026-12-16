//! Shared flat-earth local-plane geometry, unit conversions, and turn-angle helpers.
//!
//! Single owner for physical constants and coordinate math across `atc-shared`,
//! `atc-server`, and `atc-client`.

use crate::aircraft::TurnDirection;

/// Mean spherical Earth metres per degree of latitude.
pub const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;
/// International nautical mile in metres.
pub const METRES_PER_NM: f64 = 1_852.0;
/// Metres per second per knot (`1,852 / 3,600`).
pub const METRES_PER_SECOND_PER_KNOT: f64 = METRES_PER_NM / 3_600.0;
/// Position tolerance in metres used when matching route/waypoint arrivals.
pub const ARRIVAL_TOLERANCE_M: f64 = 0.000_01;
/// Tolerance below which heading difference is treated as aligned (exceeds `f32` ULP at 360°).
pub const HEADING_EPSILON_DEG: f64 = 1e-4;

/// Local tangent east/north plane in metres anchored at `(lat_deg, lon_deg)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalPlane {
    lat_deg: f64,
    lon_deg: f64,
    east_scale: f64,
}

impl LocalPlane {
    /// Create a local east/north plane scaled at `lat_deg`.
    #[must_use]
    pub fn at(lat_deg: f64, lon_deg: f64) -> Self {
        Self::with_scale_at_latitude(lat_deg, lon_deg, lat_deg)
    }

    /// Create a local east/north plane at `(lat_deg, lon_deg)` whose east/west metre scale
    /// is evaluated at `scale_lat_deg`.
    #[must_use]
    pub fn with_scale_at_latitude(lat_deg: f64, lon_deg: f64, scale_lat_deg: f64) -> Self {
        Self {
            lat_deg,
            lon_deg,
            east_scale: (METRES_PER_DEGREE * scale_lat_deg.to_radians().cos()).max(f64::EPSILON),
        }
    }

    /// East/west metres per degree of longitude on this plane.
    #[must_use]
    pub const fn east_scale(self) -> f64 {
        self.east_scale
    }

    /// Project a WGS84 `(lat_deg, lon_deg)` position into `[east_m, north_m]`.
    #[must_use]
    pub fn project(self, lat_deg: f64, lon_deg: f64) -> [f64; 2] {
        let lon_delta = wrap_longitude(lon_deg - self.lon_deg);
        [
            lon_delta * self.east_scale,
            (lat_deg - self.lat_deg) * METRES_PER_DEGREE,
        ]
    }

    /// Unproject `[east_m, north_m]` back into WGS84 `(lat_deg, lon_deg)`.
    #[must_use]
    pub fn unproject(self, [east, north]: [f64; 2]) -> (f64, f64) {
        (
            self.lat_deg + north / METRES_PER_DEGREE,
            wrap_longitude(self.lon_deg + east / self.east_scale),
        )
    }
}

/// Wrap a longitude or signed longitude delta into `[-180, 180]`.
#[must_use]
pub fn wrap_longitude(degrees: f64) -> f64 {
    if (-180.0..=180.0).contains(&degrees) {
        degrees
    } else {
        (degrees + 180.0).rem_euclid(360.0) - 180.0
    }
}

/// Local-plane distance in metres between two `(lat_deg, lon_deg)` positions.
#[must_use]
pub fn distance_m(from: (f64, f64), to: (f64, f64)) -> f64 {
    let [east, north] = LocalPlane::at(from.0, from.1).project(to.0, to.1);
    east.hypot(north)
}

/// Local-plane distance in nautical miles between two `(lat_deg, lon_deg)` positions.
#[must_use]
pub fn distance_nm(from: (f64, f64), to: (f64, f64)) -> f64 {
    distance_m(from, to) / METRES_PER_NM
}

/// Initial true bearing in degrees `[0, 360)` from `from` to `to` on `from`'s local plane.
#[must_use]
pub fn bearing_deg(from: (f64, f64), to: (f64, f64)) -> f64 {
    let [east, north] = LocalPlane::at(from.0, from.1).project(to.0, to.1);
    east.atan2(north).to_degrees().rem_euclid(360.0)
}

/// Clockwise angular sweep in degrees `[0, 360)` from `from_deg` to `to_deg`.
#[must_use]
pub fn clockwise_angle_deg(from_deg: f64, to_deg: f64) -> f64 {
    (to_deg - from_deg).rem_euclid(360.0)
}

/// Shortest signed angular delta in degrees `(-180, 180]` from `from_deg` to `to_deg`.
#[must_use]
pub fn signed_turn_angle_deg(from_deg: f64, to_deg: f64) -> f64 {
    let cw = clockwise_angle_deg(from_deg, to_deg);
    if cw <= 180.0 {
        cw
    } else {
        cw - 360.0
    }
}

/// Signed heading turn delta in degrees from `current_deg` to `target_deg` respecting `direction`.
///
/// Positive values turn clockwise (right); negative values turn counter-clockwise (left).
/// Angles within `1e-4°` of `target_deg` return `0.0`.
#[must_use]
pub fn turn_delta_deg(current_deg: f64, target_deg: f64, direction: TurnDirection) -> f64 {
    let cw = clockwise_angle_deg(current_deg, target_deg);
    if cw <= HEADING_EPSILON_DEG || 360.0 - cw <= HEADING_EPSILON_DEG {
        return 0.0;
    }
    match direction {
        TurnDirection::Shortest => {
            if cw <= 180.0 {
                cw
            } else {
                cw - 360.0
            }
        }
        TurnDirection::Right => cw,
        TurnDirection::Left => cw - 360.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_plane_projects_unprojects_and_wraps_antimeridian() {
        let plane = LocalPlane::at(50.34, 179.99);
        let projected = plane.project(50.35, -179.99);
        assert!(projected[0] > 0.0, "east across 180° should be positive");
        assert!(projected[1] > 0.0, "north should be positive");
        let (lat, lon) = plane.unproject(projected);
        assert!((lat - 50.35).abs() < 1e-9);
        assert!((lon - -179.99).abs() < 1e-9);
    }

    #[test]
    fn distance_and_bearing_match_cardinal_directions() {
        let origin = (50.0, 30.0);
        let north = (50.0 + METRES_PER_NM / METRES_PER_DEGREE, 30.0);
        assert!((distance_nm(origin, north) - 1.0).abs() < 1e-9);
        assert!((bearing_deg(origin, north) - 0.0).abs() < 1e-9);

        let east = (
            50.0,
            30.0 + METRES_PER_NM / (METRES_PER_DEGREE * 50.0_f64.to_radians().cos()),
        );
        assert!((distance_nm(origin, east) - 1.0).abs() < 1e-9);
        assert!((bearing_deg(origin, east) - 90.0).abs() < 1e-9);
    }

    #[test]
    fn turn_angle_helpers_handle_wraparound_and_forced_directions() {
        assert_eq!(clockwise_angle_deg(350.0, 10.0), 20.0);
        assert_eq!(signed_turn_angle_deg(350.0, 10.0), 20.0);
        assert_eq!(signed_turn_angle_deg(10.0, 350.0), -20.0);
        assert_eq!(turn_delta_deg(350.0, 10.0, TurnDirection::Shortest), 20.0);
        assert_eq!(turn_delta_deg(350.0, 10.0, TurnDirection::Right), 20.0);
        assert_eq!(turn_delta_deg(350.0, 10.0, TurnDirection::Left), -340.0);
        assert_eq!(turn_delta_deg(180.0, 180.0, TurnDirection::Left), 0.0);
    }
}
