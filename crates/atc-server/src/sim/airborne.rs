//! Pure 1 Hz airborne kinematics integrator under the Phase 5 no-weather baseline (`GS = TAS`).
//!
//! Enforces finite, monotonic airspeed, altitude, and coordinated-bank heading transitions
//! governed by an [`AircraftPerformance`] profile with zero single-tick snapping.

use atc_shared::aircraft::{MovementMode, PhysicalAircraftState};
pub use atc_shared::aircraft::TurnDirection;
use atc_shared::performance::AircraftPerformance;

use super::{advance_speed, normalize_heading_f32, sanitize_speed, LocalPlane};

/// Tolerance below which heading difference is treated as aligned (exceeds `f32` ULP at 360°).
const HEADING_EPSILON_DEG: f64 = 1e-4;

/// Commanded target state for the pure airborne kinematics integrator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirborneTarget {
    /// Requested True Airspeed in knots (clamped to `[min_operating_kt, max_operating_kt]`).
    pub speed_kt: f64,
    /// Requested MSL altitude in feet.
    pub altitude_ft: f64,
    /// Requested heading in degrees (`[0, 360)`).
    pub heading_deg: f64,
    /// Direction to turn when heading differs from `heading_deg`.
    pub turn_direction: TurnDirection,
}

impl AirborneTarget {
    /// Build a target that holds the aircraft's current heading, altitude, and clamped TAS.
    #[must_use]
    pub fn hold_current(
        aircraft: &PhysicalAircraftState,
        performance: AircraftPerformance,
    ) -> Self {
        let current_tas = sanitize_speed(aircraft.air_speed_kt.unwrap_or(aircraft.ground_speed_kt));
        let altitude_ft = if aircraft.altitude_ft.is_finite() {
            f64::from(aircraft.altitude_ft)
        } else {
            0.0
        };
        Self {
            speed_kt: performance.clamp_speed_kt(current_tas),
            altitude_ft,
            heading_deg: f64::from(normalize_heading_f32(f64::from(aircraft.heading_deg))),
            turn_direction: TurnDirection::Shortest,
        }
    }
}

/// Active continuous airborne motion driven by an [`AircraftPerformance`] profile and target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirborneMotion {
    performance: AircraftPerformance,
    target: AirborneTarget,
    /// When `Some`, overrides normal phase speed with an explicit commanded TAS.
    /// When `None`, speed dynamically follows [`AircraftPerformance::normal_airborne_speed_kt`].
    speed_override_kt: Option<f64>,
    /// When `Some`, turns continuously that way instead of holding the target heading.
    orbit: Option<TurnDirection>,
}

impl AirborneMotion {
    #[must_use]
    pub const fn new(performance: AircraftPerformance, target: AirborneTarget) -> Self {
        Self {
            performance,
            target,
            speed_override_kt: Some(target.speed_kt),
            orbit: None,
        }
    }

    /// Creates continuous airborne motion that dynamically flies the profile's normal phase speed
    /// unless overridden later via [`Self::set_speed_override`].
    #[must_use]
    pub const fn with_normal_speed(
        performance: AircraftPerformance,
        heading_deg: f64,
        turn_direction: TurnDirection,
        altitude_ft: f64,
    ) -> Self {
        Self {
            performance,
            target: AirborneTarget {
                speed_kt: performance.initial_climb_kt,
                altitude_ft,
                heading_deg,
                turn_direction,
            },
            speed_override_kt: None,
            orbit: None,
        }
    }

    #[must_use]
    pub const fn performance(&self) -> AircraftPerformance {
        self.performance
    }

    #[must_use]
    pub const fn target(&self) -> AirborneTarget {
        self.target
    }

    #[must_use]
    pub const fn speed_override_kt(&self) -> Option<f64> {
        self.speed_override_kt
    }

    pub fn set_target(&mut self, target: AirborneTarget) {
        self.target = target;
        self.speed_override_kt = Some(target.speed_kt);
        self.orbit = None;
    }

    pub fn set_heading(&mut self, heading_deg: f64, turn_direction: TurnDirection) {
        self.target.heading_deg = heading_deg;
        self.target.turn_direction = turn_direction;
        self.orbit = None;
    }

    pub fn set_orbit(&mut self, direction: TurnDirection) {
        self.orbit = Some(direction);
    }

    pub fn set_altitude(&mut self, altitude_ft: f64) {
        self.target.altitude_ft = altitude_ft;
    }

    pub fn set_speed_override(&mut self, speed_kt: Option<f64>) {
        self.speed_override_kt = speed_kt;
        if let Some(speed) = speed_kt {
            self.target.speed_kt = speed;
        }
    }

    /// Advance `aircraft` by `dt_secs` toward the active [`AirborneTarget`].
    pub fn step(&self, aircraft: &mut PhysicalAircraftState, dt_secs: f64) -> bool {
        let mut effective = self.target;
        if let Some(direction) = self.orbit {
            let offset_deg = match direction {
                TurnDirection::Left => -90.0,
                TurnDirection::Right | TurnDirection::Shortest => 90.0,
            };
            effective.heading_deg =
                (f64::from(aircraft.heading_deg) + offset_deg).rem_euclid(360.0);
            effective.turn_direction = direction;
        }
        effective.speed_kt = match self.speed_override_kt {
            Some(speed) => speed,
            None => self
                .performance
                .normal_airborne_speed_kt(f64::from(aircraft.altitude_ft), self.target.altitude_ft),
        };
        step_airborne(aircraft, self.performance, effective, dt_secs)
    }
}

/// Advance an airborne aircraft by `dt_secs` toward `target` under `performance`.
///
/// Enforces:
/// - No-weather baseline: `ground_speed_kt == air_speed_kt` (TAS).
/// - Operating speed envelope clamping on `target.speed_kt`.
/// - Finite monotonic acceleration/deceleration (`accel_kt_per_sec` / `decel_kt_per_sec`).
/// - Finite monotonic climb/descent (`climb_fpm` / `descent_fpm`).
/// - Coordinated-bank finite turn rate (`turn_rate_deg_per_sec`).
/// - Midpoint heading horizontal integration on the local tangent plane.
pub fn step_airborne(
    aircraft: &mut PhysicalAircraftState,
    performance: AircraftPerformance,
    target: AirborneTarget,
    dt_secs: f64,
) -> bool {
    if !dt_secs.is_finite()
        || dt_secs <= 0.0
        || !aircraft.lat_deg.is_finite()
        || !aircraft.lon_deg.is_finite()
    {
        return false;
    }

    let current_tas = sanitize_speed(aircraft.air_speed_kt.unwrap_or(aircraft.ground_speed_kt));
    let clamped_target_tas = if target.speed_kt.is_finite() {
        performance.clamp_speed_kt(target.speed_kt)
    } else {
        performance.clamp_speed_kt(current_tas)
    };
    let (next_tas, travel_m) = advance_speed(
        current_tas,
        clamped_target_tas,
        performance.accel_kt_per_sec.max(0.0),
        performance.decel_kt_per_sec.max(0.0),
        dt_secs,
    );

    let current_alt = if aircraft.altitude_ft.is_finite() {
        f64::from(aircraft.altitude_ft)
    } else {
        0.0
    };
    let target_alt = if target.altitude_ft.is_finite() {
        target.altitude_ft
    } else {
        current_alt
    };
    let max_climb_ft = performance.climb_fpm.max(0.0) * (dt_secs / 60.0);
    let max_descent_ft = performance.descent_fpm.max(0.0) * (dt_secs / 60.0);
    let next_alt = target_alt.clamp(current_alt - max_descent_ft, current_alt + max_climb_ft);

    let current_hdg = f64::from(normalize_heading_f32(f64::from(aircraft.heading_deg)));
    let target_hdg = if target.heading_deg.is_finite() {
        f64::from(normalize_heading_f32(target.heading_deg))
    } else {
        current_hdg
    };
    let avg_tas = 0.5 * (current_tas + next_tas);
    let max_turn_deg = performance.turn_rate_deg_per_sec(avg_tas) * dt_secs;
    let signed_delta = heading_delta_deg(current_hdg, target_hdg, target.turn_direction);
    let actual_turn_deg = signed_delta.clamp(-max_turn_deg, max_turn_deg);
    let next_hdg = if (signed_delta - actual_turn_deg).abs() <= HEADING_EPSILON_DEG {
        normalize_heading_f32(target_hdg)
    } else {
        normalize_heading_f32(current_hdg + actual_turn_deg)
    };

    let (sin_hdg, cos_hdg) = (current_hdg + 0.5 * actual_turn_deg).to_radians().sin_cos();
    let plane = LocalPlane::at(aircraft.lat_deg, aircraft.lon_deg);
    plane.locate([travel_m * sin_hdg, travel_m * cos_hdg], aircraft);

    let next_tas_f32 = next_tas as f32;
    aircraft.heading_deg = next_hdg;
    aircraft.altitude_ft = next_alt as f32;
    aircraft.vertical_speed_fpm = ((next_alt - current_alt) * 60.0 / dt_secs) as f32;
    aircraft.ground_speed_kt = next_tas_f32;
    aircraft.air_speed_kt = Some(next_tas_f32);
    aircraft.movement_mode = MovementMode::Airborne;
    true
}

pub(super) fn heading_delta_deg(
    current_deg: f64,
    target_deg: f64,
    direction: TurnDirection,
) -> f64 {
    let cw_diff = (target_deg - current_deg).rem_euclid(360.0);
    if cw_diff <= HEADING_EPSILON_DEG || 360.0 - cw_diff <= HEADING_EPSILON_DEG {
        return 0.0;
    }
    match direction {
        TurnDirection::Shortest => {
            if cw_diff <= 180.0 {
                cw_diff
            } else {
                cw_diff - 360.0
            }
        }
        TurnDirection::Right => cw_diff,
        TurnDirection::Left => cw_diff - 360.0,
    }
}

#[cfg(test)]
mod tests {
    use atc_shared::aircraft::{
        MovementMode, PhysicalAircraftState, SquawkMode, WakeTurbulenceCategory,
    };
    use atc_shared::ground::GroundState;
    use atc_shared::performance::{
        AircraftPerformance, A320_PERFORMANCE, B737_800_PERFORMANCE, C172_PERFORMANCE,
    };

    use super::{step_airborne, AirborneTarget, TurnDirection};
    use crate::sim::{
        AircraftMotion, METRES_PER_DEGREE, METRES_PER_SECOND_PER_KNOT, SIM_TICK_SECS,
    };

    fn airborne_aircraft(heading_deg: f32, altitude_ft: f32, tas_kt: f32) -> PhysicalAircraftState {
        PhysicalAircraftState {
            lat_deg: 50.345,
            lon_deg: 30.8947,
            heading_deg,
            altitude_ft,
            ground_speed_kt: tas_kt,
            air_speed_kt: Some(tas_kt),
            vertical_speed_fpm: 0.0,
            movement_mode: MovementMode::Airborne,
            squawk_mode: SquawkMode::Charlie,
            squawk_code: Some("1000".into()),
            stand_label: None,
            ground_state: GroundState::Flight,
            active_ground_route: Vec::new(),
            draft_ground_route: Vec::new(),
            active_pushback: None,
            active_ground_leg_speed_kt: None,
            auto_stopped_for_occupancy: false,
            runway_clearance: None,
            traffic_pattern: None,
            airborne_targets: None,
        }
    }

    #[test]
    fn airborne_acceleration_and_deceleration_are_finite_monotonic_with_gs_equal_tas() {
        let a320 = A320_PERFORMANCE;
        let mut aircraft = airborne_aircraft(0.0, 5_000.0, a320.initial_climb_kt as f32);
        let accel_target = AirborneTarget {
            speed_kt: 250.0,
            altitude_ft: 5_000.0,
            heading_deg: 0.0,
            turn_direction: TurnDirection::Shortest,
        };

        // First tick advances by accel_kt_per_sec, never snapping to 250 kt.
        let mut prev_tas = f64::from(aircraft.ground_speed_kt);
        assert!(step_airborne(
            &mut aircraft,
            a320,
            accel_target,
            SIM_TICK_SECS
        ));
        let after_first = f64::from(aircraft.ground_speed_kt);
        assert!((after_first - (prev_tas + a320.accel_kt_per_sec)).abs() < 1e-4);
        assert!(after_first < 250.0);
        assert_eq!(aircraft.air_speed_kt, Some(aircraft.ground_speed_kt));
        prev_tas = after_first;

        for _ in 0..40 {
            assert!(step_airborne(
                &mut aircraft,
                a320,
                accel_target,
                SIM_TICK_SECS
            ));
            let tas = f64::from(aircraft.ground_speed_kt);
            assert!(
                tas >= prev_tas - 1e-5,
                "speed decreased during acceleration"
            );
            assert!(
                tas - prev_tas <= a320.accel_kt_per_sec + 1e-4,
                "speed jump exceeded accel_kt_per_sec"
            );
            assert_eq!(aircraft.air_speed_kt, Some(aircraft.ground_speed_kt));
            assert_eq!(aircraft.movement_mode, MovementMode::Airborne);
            prev_tas = tas;
        }
        assert_eq!(aircraft.ground_speed_kt, 250.0);
        assert_eq!(aircraft.air_speed_kt, Some(250.0));

        // Now decelerate from 250 kt to approach speed (160 kt) across multiple ticks.
        let decel_target = AirborneTarget {
            speed_kt: a320.approach_kt,
            ..accel_target
        };
        assert!(step_airborne(
            &mut aircraft,
            a320,
            decel_target,
            SIM_TICK_SECS
        ));
        let after_first_decel = f64::from(aircraft.ground_speed_kt);
        assert!((250.0 - after_first_decel - a320.decel_kt_per_sec).abs() < 1e-4);
        assert!(after_first_decel > a320.approach_kt);
        assert_eq!(aircraft.air_speed_kt, Some(aircraft.ground_speed_kt));
        prev_tas = after_first_decel;

        for _ in 0..60 {
            assert!(step_airborne(
                &mut aircraft,
                a320,
                decel_target,
                SIM_TICK_SECS
            ));
            let tas = f64::from(aircraft.ground_speed_kt);
            assert!(
                tas <= prev_tas + 1e-5,
                "speed increased during deceleration"
            );
            assert!(
                prev_tas - tas <= a320.decel_kt_per_sec + 1e-4,
                "speed drop exceeded decel_kt_per_sec"
            );
            assert_eq!(aircraft.air_speed_kt, Some(aircraft.ground_speed_kt));
            prev_tas = tas;
        }
        assert_eq!(aircraft.ground_speed_kt, a320.approach_kt as f32);
        assert_eq!(aircraft.air_speed_kt, Some(a320.approach_kt as f32));
    }

    #[test]
    fn airborne_speed_clamps_to_profile_operating_envelope_without_snapping() {
        // C172 commanded far above max_operating_kt accelerates finitely and stops at max.
        let c172 = C172_PERFORMANCE;
        let mut skyhawk = airborne_aircraft(90.0, 2_000.0, c172.cruise_kt as f32);
        let overspeed = AirborneTarget {
            speed_kt: 300.0,
            altitude_ft: 2_000.0,
            heading_deg: 90.0,
            turn_direction: TurnDirection::Shortest,
        };
        for _ in 0..30 {
            step_airborne(&mut skyhawk, c172, overspeed, SIM_TICK_SECS);
        }
        assert_eq!(skyhawk.ground_speed_kt, c172.max_operating_kt as f32);
        assert_eq!(skyhawk.air_speed_kt, Some(c172.max_operating_kt as f32));

        // B737-800 commanded below min_operating_kt decelerates finitely and floors at min.
        let b738 = AircraftPerformance::resolve("B738", WakeTurbulenceCategory::Medium);
        assert_eq!(b738, B737_800_PERFORMANCE);
        let mut boeing = airborne_aircraft(180.0, 3_000.0, b738.approach_kt as f32);
        let underspeed = AirborneTarget {
            speed_kt: 80.0,
            altitude_ft: 3_000.0,
            heading_deg: 180.0,
            turn_direction: TurnDirection::Shortest,
        };
        for _ in 0..30 {
            step_airborne(&mut boeing, b738, underspeed, SIM_TICK_SECS);
        }
        assert_eq!(boeing.ground_speed_kt, b738.min_operating_kt as f32);
        assert_eq!(boeing.air_speed_kt, Some(b738.min_operating_kt as f32));

        // Aircraft starting below min_operating_kt accelerates smoothly back into the envelope.
        let a320 = A320_PERFORMANCE;
        let mut slow_jet = airborne_aircraft(0.0, 1_500.0, 110.0);
        let recover = AirborneTarget {
            speed_kt: a320.circuit_kt,
            altitude_ft: 1_500.0,
            heading_deg: 0.0,
            turn_direction: TurnDirection::Shortest,
        };
        step_airborne(&mut slow_jet, a320, recover, SIM_TICK_SECS);
        assert!(
            (f64::from(slow_jet.ground_speed_kt) - (110.0 + a320.accel_kt_per_sec)).abs() < 1e-4
        );
    }

    #[test]
    fn airborne_climb_and_descent_follow_profile_vertical_rates_monotonically() {
        let a320 = A320_PERFORMANCE;
        let c172 = C172_PERFORMANCE;
        let mut jet = airborne_aircraft(0.0, 1_000.0, a320.initial_climb_kt as f32);
        let mut prop = airborne_aircraft(0.0, 1_000.0, c172.initial_climb_kt as f32);

        let jet_climb = AirborneTarget {
            speed_kt: a320.initial_climb_kt,
            altitude_ft: 5_000.0,
            heading_deg: 0.0,
            turn_direction: TurnDirection::Shortest,
        };
        let prop_climb = AirborneTarget {
            speed_kt: c172.initial_climb_kt,
            altitude_ft: 5_000.0,
            heading_deg: 0.0,
            turn_direction: TurnDirection::Shortest,
        };

        let jet_max_step = a320.climb_fpm / 60.0;
        let prop_max_step = c172.climb_fpm / 60.0;
        let mut prev_jet_alt = f64::from(jet.altitude_ft);
        let mut prev_prop_alt = f64::from(prop.altitude_ft);

        for _ in 0..120 {
            step_airborne(&mut jet, a320, jet_climb, SIM_TICK_SECS);
            step_airborne(&mut prop, c172, prop_climb, SIM_TICK_SECS);

            let jet_alt = f64::from(jet.altitude_ft);
            let prop_alt = f64::from(prop.altitude_ft);
            assert!(jet_alt >= prev_jet_alt && jet_alt - prev_jet_alt <= jet_max_step + 1e-3);
            assert!(prop_alt >= prev_prop_alt && prop_alt - prev_prop_alt <= prop_max_step + 1e-3);
            assert!(jet_alt <= 5_000.0 && prop_alt <= 5_000.0);
            prev_jet_alt = jet_alt;
            prev_prop_alt = prop_alt;
        }
        assert_eq!(jet.altitude_ft, 5_000.0);
        assert!(
            prop.altitude_ft < 3_000.0,
            "C172 should climb slower than A320"
        );

        // Descent for B737-800 is finite, monotonic, and stops cleanly at target altitude.
        let b738 = B737_800_PERFORMANCE;
        let mut boeing = airborne_aircraft(0.0, 6_000.0, b738.approach_kt as f32);
        let descend = AirborneTarget {
            speed_kt: b738.approach_kt,
            altitude_ft: 3_000.0,
            heading_deg: 0.0,
            turn_direction: TurnDirection::Shortest,
        };
        let max_descent_step = b738.descent_fpm / 60.0;
        let mut prev_alt = f64::from(boeing.altitude_ft);
        for _ in 0..100 {
            step_airborne(&mut boeing, b738, descend, SIM_TICK_SECS);
            let alt = f64::from(boeing.altitude_ft);
            assert!(alt <= prev_alt && prev_alt - alt <= max_descent_step + 1e-3);
            assert!(alt >= 3_000.0);
            prev_alt = alt;
        }
        assert_eq!(boeing.altitude_ft, 3_000.0);
    }

    #[test]
    fn airborne_step_reports_vertical_speed_for_climb_level_and_descent() {
        let a320 = A320_PERFORMANCE;
        let mut aircraft = airborne_aircraft(0.0, 1_000.0, a320.initial_climb_kt as f32);
        let target = |altitude_ft| AirborneTarget {
            speed_kt: a320.initial_climb_kt,
            altitude_ft,
            heading_deg: 0.0,
            turn_direction: TurnDirection::Shortest,
        };

        step_airborne(&mut aircraft, a320, target(5_000.0), SIM_TICK_SECS);
        assert!((f64::from(aircraft.vertical_speed_fpm) - a320.climb_fpm).abs() < 1.0);

        let level = target(f64::from(aircraft.altitude_ft));
        step_airborne(&mut aircraft, a320, level, SIM_TICK_SECS);
        assert_eq!(aircraft.vertical_speed_fpm, 0.0);

        step_airborne(&mut aircraft, a320, target(0.0), SIM_TICK_SECS);
        assert!((f64::from(aircraft.vertical_speed_fpm) + a320.descent_fpm).abs() < 1.0);
    }

    #[test]
    fn airborne_turns_respect_coordinated_bank_rate_direction_and_wraparound() {
        // C172 turns right across 360/0 at capped 3 deg/s (30 deg in exactly 10 ticks).
        let c172 = C172_PERFORMANCE;
        let mut skyhawk = airborne_aircraft(350.0, 1_500.0, c172.circuit_kt as f32);
        let target = AirborneTarget {
            speed_kt: c172.circuit_kt,
            altitude_ft: 1_500.0,
            heading_deg: 20.0,
            turn_direction: TurnDirection::Shortest,
        };
        for tick in 1..=10 {
            step_airborne(&mut skyhawk, c172, target, SIM_TICK_SECS);
            let expected = (350.0 + 3.0 * f64::from(tick)).rem_euclid(360.0) as f32;
            assert!(
                (skyhawk.heading_deg - expected).abs() < 1e-3,
                "tick {tick}: expected {expected}, got {}",
                skyhawk.heading_deg
            );
        }
        assert_eq!(skyhawk.heading_deg, 20.0);

        // Faster A320 turns at a lower angular rate for the same bank angle.
        let a320 = A320_PERFORMANCE;
        let mut slow = airborne_aircraft(0.0, 5_000.0, 180.0);
        let mut fast = airborne_aircraft(0.0, 20_000.0, 360.0);
        step_airborne(
            &mut slow,
            a320,
            AirborneTarget {
                speed_kt: 180.0,
                altitude_ft: 5_000.0,
                heading_deg: 90.0,
                turn_direction: TurnDirection::Shortest,
            },
            SIM_TICK_SECS,
        );
        step_airborne(
            &mut fast,
            a320,
            AirborneTarget {
                speed_kt: 360.0,
                altitude_ft: 20_000.0,
                heading_deg: 90.0,
                turn_direction: TurnDirection::Shortest,
            },
            SIM_TICK_SECS,
        );
        assert!(slow.heading_deg > fast.heading_deg);
        assert!((f64::from(slow.heading_deg) - a320.turn_rate_deg_per_sec(180.0)).abs() < 1e-3);
        assert!((f64::from(fast.heading_deg) - a320.turn_rate_deg_per_sec(360.0)).abs() < 1e-3);

        // Forced left turn from 010 to 020.456 turns counter-clockwise the long way and
        // stays locked on target without triggering a spurious 360-degree loop after arrival.
        let mut orbiter = airborne_aircraft(10.0, 1_500.0, c172.circuit_kt as f32);
        let left_long = AirborneTarget {
            speed_kt: c172.circuit_kt,
            altitude_ft: 1_500.0,
            heading_deg: 20.456,
            turn_direction: TurnDirection::Left,
        };
        step_airborne(&mut orbiter, c172, left_long, SIM_TICK_SECS);
        assert!((orbiter.heading_deg - 7.0).abs() < 1e-3);
        for _ in 0..130 {
            step_airborne(&mut orbiter, c172, left_long, SIM_TICK_SECS);
        }
        assert!((orbiter.heading_deg - 20.456).abs() < 1e-3);
        // Additional ticks after arrival must hold heading steady.
        for _ in 0..5 {
            step_airborne(&mut orbiter, c172, left_long, SIM_TICK_SECS);
            assert!((orbiter.heading_deg - 20.456).abs() < 1e-3);
        }
    }

    #[test]
    fn airborne_horizontal_position_integrates_tas_distance_and_ignores_invalid_inputs() {
        let a320 = A320_PERFORMANCE;
        let mut aircraft = airborne_aircraft(0.0, 4_000.0, 180.0);
        let start_lat = aircraft.lat_deg;
        let start_lon = aircraft.lon_deg;
        let hold_north = AirborneTarget::hold_current(&aircraft, a320);

        for _ in 0..10 {
            assert!(step_airborne(
                &mut aircraft,
                a320,
                hold_north,
                SIM_TICK_SECS
            ));
        }
        let expected_north_m = 180.0 * 10.0 * METRES_PER_SECOND_PER_KNOT;
        let actual_north_m = (aircraft.lat_deg - start_lat) * METRES_PER_DEGREE;
        assert!((actual_north_m - expected_north_m).abs() < 1e-3);
        assert!((aircraft.lon_deg - start_lon).abs() < 1e-9);

        // Non-positive or NaN dt returns false with zero mutation.
        let snapshot = aircraft.clone();
        assert!(!step_airborne(&mut aircraft, a320, hold_north, 0.0));
        assert!(!step_airborne(&mut aircraft, a320, hold_north, -1.0));
        assert!(!step_airborne(&mut aircraft, a320, hold_north, f64::NAN));
        assert_eq!(aircraft, snapshot);

        // Non-finite target fields remain finite and safe.
        let non_finite = AirborneTarget {
            speed_kt: f64::NAN,
            altitude_ft: f64::INFINITY,
            heading_deg: f64::NEG_INFINITY,
            turn_direction: TurnDirection::Shortest,
        };
        assert!(step_airborne(
            &mut aircraft,
            a320,
            non_finite,
            SIM_TICK_SECS
        ));
        assert!(aircraft.lat_deg.is_finite() && aircraft.lon_deg.is_finite());
        assert!(aircraft.heading_deg.is_finite() && aircraft.altitude_ft.is_finite());
        assert!(aircraft.ground_speed_kt.is_finite());
        assert_eq!(aircraft.air_speed_kt, Some(aircraft.ground_speed_kt));
    }

    #[test]
    fn aircraft_motion_drives_airborne_targets_across_1hz_ticks() {
        let perf = AircraftPerformance::resolve("B738", WakeTurbulenceCategory::Medium);
        let mut aircraft = airborne_aircraft(90.0, 3_000.0, perf.circuit_kt as f32);
        let mut motion = AircraftMotion::default();
        motion.set_airborne_target(
            perf,
            AirborneTarget {
                speed_kt: 220.0,
                altitude_ft: 5_000.0,
                heading_deg: 180.0,
                turn_direction: TurnDirection::Right,
            },
        );
        assert!(motion.is_airborne_active());
        assert!(!motion.is_idle());

        let start_speed = aircraft.ground_speed_kt;
        assert!(motion.step(&mut aircraft, &[], std::iter::empty(), SIM_TICK_SECS));
        assert!(aircraft.ground_speed_kt > start_speed && aircraft.ground_speed_kt < 220.0);
        assert_eq!(aircraft.air_speed_kt, Some(aircraft.ground_speed_kt));
        assert!(aircraft.altitude_ft > 3_000.0 && aircraft.altitude_ft < 5_000.0);
        assert!(aircraft.heading_deg > 90.0 && aircraft.heading_deg < 180.0);
        assert!(motion.is_airborne_active());
    }
}
