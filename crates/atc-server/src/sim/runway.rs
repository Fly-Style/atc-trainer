//! Runway line-up, takeoff roll, approach, landing roll and go-around on the 1 Hz sim.
//!
//! The runway geometry comes from the `RWY-<designator>-TORA` and `RWY-<designator>-TDZ`
//! anchors of the session catalog. The airborne parts use [`step_airborne`].

use atc_shared::aircraft::{
    aviation_heading, AirborneTargets, LandingOption, MovementMode, PhysicalAircraftState,
    RunwayClearance,
};
use atc_shared::geo::{turn_delta_deg, METRES_PER_NM, METRES_PER_SECOND_PER_KNOT};
use atc_shared::ground::{GroundAnchor, GroundState};
use atc_shared::performance::AircraftPerformance;
use atc_shared::visibility::ControlledVolume;

use super::{
    advance_speed, locate_aircraft, normalize_heading_f32, sanitize_speed, step_airborne,
    AirborneMotion, AirborneTarget, LocalPlane, MotionNext, TurnDirection,
};

const FEET_PER_METRE: f64 = 1.0 / 0.3048;

/// Departure climb target when the flight plan has no cruise altitude.
pub const DEFAULT_DEPARTURE_CLIMB_FT: f64 = 5_000.0;
/// Go-around climb above the altitude where the aircraft starts the go-around.
pub const GO_AROUND_CLIMB_FT: f64 = 1_000.0;
/// Highest altitude at the `TDZ` anchor where a touchdown is possible. Above it, the aircraft goes around.
pub const TOUCHDOWN_MAX_ALTITUDE_FT: f32 = 100.0;
/// Glidepath angle of the final approach.
pub const GLIDEPATH_DEG: f64 = 3.0;
pub(super) const LINEUP_TURN_DEG_PER_SEC: f64 = 15.0;
pub(super) const ESTABLISHED_CROSS_TRACK_M: f64 = 150.0;
pub(super) const ESTABLISHED_HEADING_DEG: f64 = 15.0;
const MIN_FINAL_FIX_M: f64 = METRES_PER_NM;

/// Report a departing aircraft in flight that has exited `volume`.
#[must_use]
pub fn departure_left_controlled_volume(
    aircraft: &PhysicalAircraftState,
    airport: Option<(f64, f64)>,
    volume: ControlledVolume,
) -> bool {
    aircraft.ground_state == GroundState::Flight
        && aircraft.traffic_pattern.is_none()
        && matches!(
            aircraft.runway_clearance,
            Some(RunwayClearance::Takeoff { .. })
        )
        && !volume.contains(airport, aircraft)
}

/// Shared runway line-up turn and takeoff roll to `V_R`, reused by IFR/VFR takeoff rolls,
/// pattern takeoffs, and touch-and-go re-acceleration rolls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LineupRoll {
    performance: AircraftPerformance,
    course_deg: f64,
}

impl LineupRoll {
    pub(super) const fn new(performance: AircraftPerformance, course_deg: f64) -> Self {
        Self {
            performance,
            course_deg,
        }
    }

    /// Prepare a stationary aircraft on the runway for line-up or immediate takeoff roll.
    pub(super) fn prepare(
        aircraft: &mut PhysicalAircraftState,
        performance: AircraftPerformance,
        course_deg: f64,
    ) -> Self {
        aircraft.ground_speed_kt = 0.0;
        aircraft.movement_mode = if heading_aligned(aircraft, course_deg) {
            MovementMode::TakeoffRoll
        } else {
            MovementMode::Lineup
        };
        Self::new(performance, course_deg)
    }

    /// Advance line-up alignment (if `MovementMode::Lineup`) or takeoff roll acceleration.
    /// Returns `true` when the aircraft reaches `V_R` and lifts off into `GroundState::Flight`.
    pub(super) fn step(&self, aircraft: &mut PhysicalAircraftState, dt_secs: f64) -> bool {
        if aircraft.movement_mode == MovementMode::Lineup {
            let delta = turn_delta_deg(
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
            return false;
        }

        aircraft.movement_mode = MovementMode::TakeoffRoll;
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
            return false;
        }

        aircraft.ground_state = GroundState::Flight;
        aircraft.movement_mode = MovementMode::Airborne;
        aircraft.air_speed_kt = Some(aircraft.ground_speed_kt);
        true
    }
}

/// Line-up turn and takeoff roll to `V_R`, then the departure climb.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TakeoffRoll {
    roll: LineupRoll,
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
        Self {
            roll: LineupRoll::prepare(aircraft, performance, course_deg),
            climb_altitude_ft,
        }
    }

    pub(crate) fn step(&self, aircraft: &mut PhysicalAircraftState, dt_secs: f64) -> MotionNext {
        if !self.roll.step(aircraft, dt_secs) {
            return MotionNext::Stay;
        }

        aircraft.airborne_targets = Some(AirborneTargets {
            heading_deg: Some(aviation_heading(self.roll.course_deg)),
            turn_direction: TurnDirection::Shortest,
            altitude_ft: Some(self.climb_altitude_ft.round() as i32),
            speed_kt: None,
        });
        MotionNext::Airborne(AirborneMotion::with_normal_speed(
            self.roll.performance,
            self.roll.course_deg,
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
        let turn_radius_m = performance.turn_radius_m(performance.approach_kt);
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
    ) -> MotionNext {
        let ([east, north], along_m, cross_m) = self.track(aircraft);
        let (sin, cos) = self.course_deg.to_radians().sin_cos();
        let to_fix_m = (east + sin * self.final_fix_m).hypot(north + cos * self.final_fix_m);
        let heading_error = turn_delta_deg(
            f64::from(aircraft.heading_deg),
            self.course_deg,
            TurnDirection::Shortest,
        )
        .abs();
        // Flying against the course, the aircraft goes out beyond the fix before it turns back.
        let opposite = heading_error > 90.0;
        self.on_final |= along_m - self.lookahead_m >= self.final_fix_m
            || (!opposite && to_fix_m <= self.lookahead_m);
        self.established |=
            is_established_on_final(self.on_final, along_m > 0.0, cross_m, heading_error);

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
        let next_along_m = along_m - tas * METRES_PER_SECOND_PER_KNOT * dt_secs;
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
            return MotionNext::Stay;
        }
        // At the TDZ, an aircraft that is not established or is too high goes around.
        let lands = matches!(
            self.option,
            LandingOption::FullStop | LandingOption::StopAndGo
        ) && self.established
            && aircraft.altitude_ft <= TOUCHDOWN_MAX_ALTITUDE_FT;
        if !lands {
            return MotionNext::Airborne(go_around(aircraft, self.performance, self.course_deg));
        }

        let stop_and_go = self.option == LandingOption::StopAndGo;
        let end_state = if stop_and_go {
            GroundState::DepReady
        } else {
            GroundState::Arrived
        };
        touch_down(aircraft, self.course_deg, end_state);
        MotionNext::Rollout(Rollout::new(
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

    pub(crate) fn step(&self, aircraft: &mut PhysicalAircraftState, dt_secs: f64) -> MotionNext {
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
            return MotionNext::Stay;
        }
        aircraft.movement_mode = MovementMode::Holding;
        aircraft.ground_state = self.end_state;
        if !self.keep_clearance {
            aircraft.runway_clearance = None;
        }
        MotionNext::Idle
    }
}

/// Build the go-around climb-out motion and targets for `aircraft` on `course_deg`.
#[must_use]
pub(crate) fn go_around_plan(
    aircraft: &PhysicalAircraftState,
    performance: AircraftPerformance,
    course_deg: f64,
) -> (AirborneMotion, AirborneTargets) {
    let climb_ft = f64::from(aircraft.altitude_ft.max(0.0)) + GO_AROUND_CLIMB_FT;
    let targets = AirborneTargets {
        heading_deg: Some(aviation_heading(course_deg)),
        turn_direction: TurnDirection::Shortest,
        altitude_ft: Some(climb_ft.round() as i32),
        speed_kt: None,
    };
    let motion = AirborneMotion::with_normal_speed(
        performance,
        course_deg,
        TurnDirection::Shortest,
        climb_ft,
    );
    (motion, targets)
}

/// Climb out on `course_deg` to [`GO_AROUND_CLIMB_FT`] above the current altitude.
/// A go-around ends the runway clearance.
pub fn go_around(
    aircraft: &mut PhysicalAircraftState,
    performance: AircraftPerformance,
    course_deg: f64,
) -> AirborneMotion {
    let (motion, targets) = go_around_plan(aircraft, performance, course_deg);
    aircraft.runway_clearance = None;
    aircraft.airborne_targets = Some(targets);
    motion
}

fn glidepath_ft(distance_m: f64) -> f64 {
    distance_m.max(0.0) * GLIDEPATH_DEG.to_radians().tan() * FEET_PER_METRE
}

pub(super) fn is_established_on_final(
    on_final: bool,
    before_threshold: bool,
    cross_track_m: f64,
    heading_error_deg: f64,
) -> bool {
    on_final
        && before_threshold
        && cross_track_m <= ESTABLISHED_CROSS_TRACK_M
        && heading_error_deg <= ESTABLISHED_HEADING_DEG
}

pub(super) fn touch_down(
    aircraft: &mut PhysicalAircraftState,
    course_deg: f64,
    ground_state: GroundState,
) {
    aircraft.altitude_ft = 0.0;
    aircraft.vertical_speed_fpm = 0.0;
    aircraft.air_speed_kt = None;
    aircraft.airborne_targets = None;
    aircraft.heading_deg = normalize_heading_f32(course_deg);
    aircraft.ground_state = ground_state;
    aircraft.movement_mode = MovementMode::LandingRoll;
}

pub(super) fn heading_aligned(aircraft: &PhysicalAircraftState, course_deg: f64) -> bool {
    turn_delta_deg(
        f64::from(aircraft.heading_deg),
        course_deg,
        TurnDirection::Shortest,
    )
    .abs()
        < 1.0
}

pub(super) fn move_along(aircraft: &mut PhysicalAircraftState, course_deg: f64, travel_m: f64) {
    let (sin, cos) = course_deg.to_radians().sin_cos();
    locate_aircraft(
        LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg),
        [travel_m * sin, travel_m * cos],
        aircraft,
    );
}
