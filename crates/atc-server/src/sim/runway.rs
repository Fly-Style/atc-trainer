//! Runway line-up, takeoff roll, approach, landing roll and go-around on the 1 Hz sim.
//!
//! The runway geometry comes from the `RWY-<designator>-TORA` and `RWY-<designator>-TDZ`
//! anchors of the session catalog. The airborne parts use [`step_airborne`].

use atc_shared::aircraft::{
    AirborneTargets, LandingOption, MovementMode, PhysicalAircraftState, RunwayClearance,
};
use atc_shared::ground::{GroundAnchor, GroundState};
use atc_shared::performance::AircraftPerformance;

use super::airborne::heading_delta_deg;
use super::{
    advance_speed, normalize_heading_f32, sanitize_speed, step_airborne, AirborneMotion,
    AirborneTarget, LocalPlane, TurnDirection,
};

const METRES_PER_NM: f64 = 1_852.0;
const FEET_PER_METRE: f64 = 1.0 / 0.3048;

/// Tower line of sight: a departing aircraft leaves the session outside these limits.
pub const TOWER_LINE_OF_SIGHT: TowerLineOfSight = TowerLineOfSight {
    max_distance_nm: 10.0,
    max_altitude_ft: 4_000.0,
};

/// Distance from the airport and altitude limits of the tower view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TowerLineOfSight {
    pub max_distance_nm: f64,
    pub max_altitude_ft: f64,
}

/// Departure climb target when the flight plan has no cruise altitude.
pub const DEFAULT_DEPARTURE_CLIMB_FT: f64 = 5_000.0;
/// Go-around climb above the altitude where the aircraft starts the go-around.
pub const GO_AROUND_CLIMB_FT: f64 = 1_000.0;
/// Highest altitude at the `TDZ` anchor where a touchdown is possible. Above it, the aircraft goes around.
pub const TOUCHDOWN_MAX_ALTITUDE_FT: f32 = 100.0;
/// Glidepath angle of the final approach.
pub const GLIDEPATH_DEG: f64 = 3.0;
const LINEUP_TURN_DEG_PER_SEC: f64 = 15.0;
const ESTABLISHED_CROSS_TRACK_M: f64 = 150.0;
const ESTABLISHED_HEADING_DEG: f64 = 15.0;
const MIN_FINAL_FIX_M: f64 = METRES_PER_NM;

/// Runway designator, such as `18L`, from an anchor ID such as `RWY-18L-TORA`.
#[must_use]
pub fn runway_designator(anchor_id: &str) -> Option<String> {
    let mut parts = anchor_id.split('-');
    let (Some(prefix), Some(designator), Some(_kind), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if !prefix.eq_ignore_ascii_case("RWY") {
        return None;
    }
    parse_designator(designator).map(|(number, side)| format!("{number:02}{side}"))
}

fn parse_designator(designator: &str) -> Option<(u8, &'static str)> {
    let upper = designator.to_ascii_uppercase();
    let digits = upper.trim_end_matches(['L', 'C', 'R']);
    let side = match &upper[digits.len()..] {
        "" => "",
        "L" => "L",
        "C" => "C",
        "R" => "R",
        _ => return None,
    };
    let number: u8 = digits.parse().ok()?;
    (digits.len() == 2 && (1..=36).contains(&number)).then_some((number, side))
}

fn reciprocal_designator(designator: &str) -> Option<String> {
    let (number, side) = parse_designator(designator)?;
    let side = match side {
        "L" => "R",
        "R" => "L",
        other => other,
    };
    Some(format!("{:02}{side}", (number + 17) % 36 + 1))
}

fn tdz_anchor<'a>(catalog: &'a [GroundAnchor], designator: &str) -> Option<&'a GroundAnchor> {
    let id = format!("RWY-{designator}-TDZ");
    catalog
        .iter()
        .find(|anchor| anchor.id.as_str().eq_ignore_ascii_case(&id))
}

/// True course of a runway in degrees: from its `TDZ` anchor to the reciprocal `TDZ` anchor.
/// Without both anchors, the course is the designator number times ten.
#[must_use]
pub fn runway_course_deg(catalog: &[GroundAnchor], designator: &str) -> Option<f64> {
    let (number, _) = parse_designator(designator)?;
    let own = tdz_anchor(catalog, designator);
    let far = reciprocal_designator(designator).and_then(|far| tdz_anchor(catalog, &far));
    Some(match (own, far) {
        (Some(own), Some(far)) => {
            let [east, north] =
                LocalPlane::at(own.lat_deg, own.lon_deg).project(far.lat_deg, far.lon_deg);
            east.atan2(north).to_degrees().rem_euclid(360.0)
        }
        _ => f64::from(number) * 10.0 % 360.0,
    })
}

/// Distance in metres between two `(lat, lon)` positions on the local plane of `from`.
#[must_use]
pub fn distance_m(from: (f64, f64), to: (f64, f64)) -> f64 {
    let [east, north] = LocalPlane::at(from.0, from.1).project(to.0, to.1);
    east.hypot(north)
}

/// Mean position of the catalog anchors, used as the airport reference point.
/// The mean uses offsets from the first anchor, so it is correct across the 180° meridian.
#[must_use]
pub fn airport_reference(catalog: &[GroundAnchor]) -> Option<(f64, f64)> {
    let first = catalog.first()?;
    let plane = LocalPlane::at(first.lat_deg, first.lon_deg);
    let count = catalog.len() as f64;
    let [east, north] = catalog.iter().fold([0.0, 0.0], |[east, north], anchor| {
        let [e, n] = plane.project(anchor.lat_deg, anchor.lon_deg);
        [east + e / count, north + n / count]
    });
    Some(plane.unproject([east, north]))
}

/// Report a departing aircraft in flight that is outside [`TOWER_LINE_OF_SIGHT`].
#[must_use]
pub fn departure_left_tower_view(
    aircraft: &PhysicalAircraftState,
    airport: Option<(f64, f64)>,
) -> bool {
    if aircraft.ground_state != GroundState::Flight
        || aircraft.traffic_pattern.is_some()
        || !matches!(
            aircraft.runway_clearance,
            Some(RunwayClearance::Takeoff { .. })
        )
    {
        return false;
    }
    if f64::from(aircraft.altitude_ft) > TOWER_LINE_OF_SIGHT.max_altitude_ft {
        return true;
    }
    airport.is_some_and(|airport| {
        distance_m(airport, (aircraft.lat_deg, aircraft.lon_deg))
            > TOWER_LINE_OF_SIGHT.max_distance_nm * METRES_PER_NM
    })
}

/// Motion that replaces the current runway motion after a tick.
#[derive(Debug)]
pub(crate) enum RunwayNext {
    Stay,
    Airborne(AirborneMotion),
    Rollout(Rollout),
    Idle,
}

/// Line-up turn and takeoff roll to `V_R`, then the departure climb.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TakeoffRoll {
    performance: AircraftPerformance,
    course_deg: f64,
    climb_altitude_ft: f64,
}

impl TakeoffRoll {
    /// Prepare `aircraft` for a line-up on `course_deg` and a climb to `climb_altitude_ft`.
    pub fn start(
        aircraft: &mut PhysicalAircraftState,
        performance: AircraftPerformance,
        course_deg: f64,
        climb_altitude_ft: f64,
    ) -> Self {
        aircraft.ground_speed_kt = 0.0;
        aircraft.movement_mode = if heading_aligned(aircraft, course_deg) {
            MovementMode::TakeoffRoll
        } else {
            MovementMode::Lineup
        };
        Self {
            performance,
            course_deg,
            climb_altitude_ft,
        }
    }

    pub(crate) fn step(&self, aircraft: &mut PhysicalAircraftState, dt_secs: f64) -> RunwayNext {
        if aircraft.movement_mode == MovementMode::Lineup {
            let delta = heading_delta_deg(
                f64::from(aircraft.heading_deg),
                self.course_deg,
                TurnDirection::Shortest,
            );
            let turn = LINEUP_TURN_DEG_PER_SEC * dt_secs;
            if delta.abs() <= turn {
                aircraft.heading_deg = normalize_heading_f32(self.course_deg);
                aircraft.movement_mode = MovementMode::TakeoffRoll;
            } else {
                aircraft.heading_deg =
                    normalize_heading_f32(f64::from(aircraft.heading_deg) + turn.copysign(delta));
            }
            return RunwayNext::Stay;
        }

        let vr = self.performance.vr_kt;
        let (speed, travel_m) = advance_speed(
            sanitize_speed(aircraft.ground_speed_kt),
            vr,
            self.performance.takeoff_accel_kt_per_sec,
            0.0,
            dt_secs,
        );
        move_along(aircraft, self.course_deg, travel_m);
        aircraft.heading_deg = normalize_heading_f32(self.course_deg);
        aircraft.ground_speed_kt = speed as f32;
        if speed < vr {
            return RunwayNext::Stay;
        }

        aircraft.ground_state = GroundState::Flight;
        aircraft.movement_mode = MovementMode::Airborne;
        aircraft.air_speed_kt = Some(aircraft.ground_speed_kt);
        aircraft.airborne_targets = Some(AirborneTargets {
            heading_deg: Some(aviation_heading_u16(self.course_deg)),
            turn_direction: TurnDirection::Shortest,
            altitude_ft: Some(self.climb_altitude_ft.round() as i32),
            speed_kt: None,
        });
        RunwayNext::Airborne(AirborneMotion::with_normal_speed(
            self.performance,
            self.course_deg,
            TurnDirection::Shortest,
            self.climb_altitude_ft,
        ))
    }
}

/// Approach to a `TDZ` anchor: intercept the extended centerline, then fly the glidepath.
///
/// The aircraft flies to the final approach fix until it is near the fix, or until a point
/// one lookahead distance ahead of it on the centerline is beyond the fix. Then it follows
/// that moving point, which cannot be inside its turn circle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Approach {
    performance: AircraftPerformance,
    tdz: (f64, f64),
    course_deg: f64,
    option: LandingOption,
    final_fix_m: f64,
    lookahead_m: f64,
    on_final: bool,
    established: bool,
    altitude_override_ft: Option<f64>,
    speed_override_kt: Option<f64>,
}

impl Approach {
    #[must_use]
    pub fn new(
        performance: AircraftPerformance,
        tdz: &GroundAnchor,
        course_deg: f64,
        option: LandingOption,
    ) -> Self {
        let speed_mps = performance.approach_kt * 1_852.0 / 3_600.0;
        let turn_rad_per_sec = performance
            .turn_rate_deg_per_sec(performance.approach_kt)
            .to_radians()
            .max(f64::EPSILON);
        let turn_radius_m = speed_mps / turn_rad_per_sec;
        Self {
            performance,
            tdz: (tdz.lat_deg, tdz.lon_deg),
            course_deg,
            option,
            final_fix_m: (4.0 * turn_radius_m).max(MIN_FINAL_FIX_M),
            lookahead_m: 2.0 * turn_radius_m,
            on_final: false,
            established: false,
            altitude_override_ft: None,
            speed_override_kt: None,
        }
    }

    pub fn set_altitude_override(&mut self, altitude_ft: Option<f64>) {
        self.altitude_override_ft = altitude_ft;
    }

    pub fn set_speed_override(&mut self, speed_kt: Option<f64>) {
        self.speed_override_kt = speed_kt;
    }

    #[must_use]
    pub const fn speed_override_kt(&self) -> Option<f64> {
        self.speed_override_kt
    }

    #[must_use]
    pub const fn altitude_override_ft(&self) -> Option<f64> {
        self.altitude_override_ft
    }

    /// Position on the `TDZ` plane, distance before the `TDZ` along the course and distance
    /// from the centerline.
    fn track(&self, aircraft: &PhysicalAircraftState) -> ([f64; 2], f64, f64) {
        let position =
            LocalPlane::at(self.tdz.0, self.tdz.1).project(aircraft.lat_deg, aircraft.lon_deg);
        let (sin, cos) = self.course_deg.to_radians().sin_cos();
        let [east, north] = position;
        (
            position,
            -(east * sin + north * cos),
            (east * cos - north * sin).abs(),
        )
    }

    pub(crate) fn step(
        &mut self,
        aircraft: &mut PhysicalAircraftState,
        dt_secs: f64,
    ) -> RunwayNext {
        let ([east, north], along_m, cross_m) = self.track(aircraft);
        let (sin, cos) = self.course_deg.to_radians().sin_cos();
        let to_fix_m = (east + sin * self.final_fix_m).hypot(north + cos * self.final_fix_m);
        let heading_error = heading_delta_deg(
            f64::from(aircraft.heading_deg),
            self.course_deg,
            TurnDirection::Shortest,
        )
        .abs();
        // Flying against the course, the aircraft goes out beyond the fix before it turns back.
        let opposite = heading_error > 90.0;
        self.on_final |= along_m - self.lookahead_m >= self.final_fix_m
            || (!opposite && to_fix_m <= self.lookahead_m);
        self.established |= self.on_final
            && along_m > 0.0
            && cross_m <= ESTABLISHED_CROSS_TRACK_M
            && heading_error <= ESTABLISHED_HEADING_DEG;

        let aim_along_m = if self.on_final {
            (along_m - self.lookahead_m).max(0.0)
        } else if opposite {
            self.final_fix_m + 2.0 * self.lookahead_m
        } else {
            self.final_fix_m
        };
        let (aim_east, aim_north) = (-sin * aim_along_m, -cos * aim_along_m);
        let heading_deg = if (aim_east - east).hypot(aim_north - north) > 1.0 {
            (aim_east - east)
                .atan2(aim_north - north)
                .to_degrees()
                .rem_euclid(360.0)
        } else {
            self.course_deg
        };

        // On final, the aircraft descends to the glidepath and does not climb to it.
        let current_ft = f64::from(aircraft.altitude_ft);
        let tas = sanitize_speed(aircraft.air_speed_kt.unwrap_or(aircraft.ground_speed_kt));
        let next_along_m = along_m - tas * 1_852.0 / 3_600.0 * dt_secs;
        let base_alt_ft = self.altitude_override_ft.unwrap_or(current_ft);
        let altitude_ft = if self.on_final {
            glidepath_ft(next_along_m).min(base_alt_ft)
        } else {
            base_alt_ft
        };
        let speed_kt = self.speed_override_kt.unwrap_or(if self.established {
            self.performance.final_kt
        } else {
            self.performance.approach_kt
        });
        step_airborne(
            aircraft,
            self.performance,
            AirborneTarget {
                speed_kt,
                altitude_ft,
                heading_deg,
                turn_direction: TurnDirection::Shortest,
            },
            dt_secs,
        );

        if !self.on_final || self.track(aircraft).1 > 0.0 {
            return RunwayNext::Stay;
        }
        // At the TDZ, an aircraft that is not established or is too high goes around.
        let lands = matches!(
            self.option,
            LandingOption::FullStop | LandingOption::StopAndGo
        ) && self.established
            && aircraft.altitude_ft <= TOUCHDOWN_MAX_ALTITUDE_FT;
        if !lands {
            return RunwayNext::Airborne(go_around(aircraft, self.performance, self.course_deg));
        }

        let stop_and_go = self.option == LandingOption::StopAndGo;
        let end_state = if stop_and_go {
            GroundState::DepReady
        } else {
            GroundState::Arrived
        };
        aircraft.altitude_ft = 0.0;
        aircraft.vertical_speed_fpm = 0.0;
        aircraft.air_speed_kt = None;
        aircraft.airborne_targets = None;
        aircraft.heading_deg = normalize_heading_f32(self.course_deg);
        aircraft.ground_state = end_state;
        aircraft.movement_mode = MovementMode::LandingRoll;
        RunwayNext::Rollout(Rollout::new(
            self.performance,
            self.course_deg,
            end_state,
            stop_and_go,
        ))
    }
}

/// Braking roll along the runway to a stop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rollout {
    performance: AircraftPerformance,
    course_deg: f64,
    end_state: GroundState,
    keep_clearance: bool,
}

impl Rollout {
    /// Brake on `course_deg`. At the stop, set `end_state` and keep or clear the clearance.
    #[must_use]
    pub const fn new(
        performance: AircraftPerformance,
        course_deg: f64,
        end_state: GroundState,
        keep_clearance: bool,
    ) -> Self {
        Self {
            performance,
            course_deg,
            end_state,
            keep_clearance,
        }
    }

    pub(crate) fn step(&self, aircraft: &mut PhysicalAircraftState, dt_secs: f64) -> RunwayNext {
        let (speed, travel_m) = advance_speed(
            sanitize_speed(aircraft.ground_speed_kt),
            0.0,
            0.0,
            self.performance.rollout_decel_kt_per_sec,
            dt_secs,
        );
        move_along(aircraft, self.course_deg, travel_m);
        aircraft.ground_speed_kt = speed as f32;
        if speed > 0.0 {
            return RunwayNext::Stay;
        }
        aircraft.movement_mode = MovementMode::Holding;
        aircraft.ground_state = self.end_state;
        if !self.keep_clearance {
            aircraft.runway_clearance = None;
        }
        RunwayNext::Idle
    }
}

/// Climb out on `course_deg` to [`GO_AROUND_CLIMB_FT`] above the current altitude.
/// A go-around ends the runway clearance.
pub fn go_around(
    aircraft: &mut PhysicalAircraftState,
    performance: AircraftPerformance,
    course_deg: f64,
) -> AirborneMotion {
    aircraft.runway_clearance = None;
    let climb_ft = f64::from(aircraft.altitude_ft.max(0.0)) + GO_AROUND_CLIMB_FT;
    aircraft.airborne_targets = Some(AirborneTargets {
        heading_deg: Some(aviation_heading_u16(course_deg)),
        turn_direction: TurnDirection::Shortest,
        altitude_ft: Some(climb_ft.round() as i32),
        speed_kt: None,
    });
    AirborneMotion::with_normal_speed(
        performance,
        course_deg,
        TurnDirection::Shortest,
        climb_ft,
    )
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rem_euclid(360.0).round() is bounded in 0..=360"
)]
fn aviation_heading_u16(deg: f64) -> u16 {
    let rounded = (deg.rem_euclid(360.0).round() as u16) % 360;
    if rounded == 0 {
        360
    } else {
        rounded
    }
}

fn glidepath_ft(distance_m: f64) -> f64 {
    distance_m.max(0.0) * GLIDEPATH_DEG.to_radians().tan() * FEET_PER_METRE
}

fn heading_aligned(aircraft: &PhysicalAircraftState, course_deg: f64) -> bool {
    heading_delta_deg(
        f64::from(aircraft.heading_deg),
        course_deg,
        TurnDirection::Shortest,
    )
    .abs()
        < 1.0
}

fn move_along(aircraft: &mut PhysicalAircraftState, course_deg: f64, travel_m: f64) {
    let (sin, cos) = course_deg.to_radians().sin_cos();
    LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg)
        .locate([travel_m * sin, travel_m * cos], aircraft);
}

#[cfg(test)]
mod tests {
    use atc_shared::ground::{AnchorSpeedClass, GroundAnchor};

    use super::airport_reference;

    #[test]
    fn airport_reference_is_the_anchor_centre_across_the_180_degree_meridian() {
        let anchor = |id: &str, lon_deg: f64| GroundAnchor {
            id: id.into(),
            lat_deg: -16.8,
            lon_deg,
            speed_class: AnchorSpeedClass::Standard,
            capabilities: Vec::new(),
        };
        let (lat, lon) = airport_reference(&[anchor("E", 179.99), anchor("W", -179.99)]).unwrap();
        assert!((lat + 16.8).abs() < 1e-9);
        assert!(lon.abs() > 179.999, "reference longitude {lon}");
        assert_eq!(airport_reference(&[]), None);
    }
}
