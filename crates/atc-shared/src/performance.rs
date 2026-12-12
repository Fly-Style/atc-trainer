//! Built-in aircraft performance profiles for Phase 5 airborne operations.
//!
//! All horizontal speeds are True Airspeed (TAS) in knots (under the no-weather
//! baseline, `GS = TAS`), and vertical speeds are in feet per minute (fpm).

use crate::aircraft::{AircraftModel, WakeTurbulenceCategory};

const STANDARD_GRAVITY_MPS2: f64 = 9.806_65;
const METRES_PER_SECOND_PER_KNOT: f64 = 1_852.0 / 3_600.0;

/// Built-in aircraft performance envelope and maneuver rates for airborne simulation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AircraftPerformance {
    /// Takeoff rotation speed (`V_R`), TAS in knots.
    pub vr_kt: f64,
    /// Initial climb speed after liftoff, TAS in knots.
    pub initial_climb_kt: f64,
    /// Traffic pattern / circuit speed, TAS in knots.
    pub circuit_kt: f64,
    /// Nominal cruise speed, TAS in knots.
    pub cruise_kt: f64,
    /// Intermediate approach speed, TAS in knots.
    pub approach_kt: f64,
    /// Final approach and touchdown speed, TAS in knots.
    pub final_kt: f64,
    /// Minimum safe airborne operating speed, TAS in knots.
    pub min_operating_kt: f64,
    /// Maximum airborne operating speed, TAS in knots.
    pub max_operating_kt: f64,
    /// Maximum horizontal acceleration rate in knots per second.
    pub accel_kt_per_sec: f64,
    /// Maximum horizontal deceleration rate in knots per second.
    pub decel_kt_per_sec: f64,
    /// Nominal climb vertical rate in feet per minute.
    pub climb_fpm: f64,
    /// Nominal descent vertical rate in feet per minute.
    pub descent_fpm: f64,
    /// Nominal coordinated-turn bank angle in degrees.
    pub bank_angle_deg: f64,
    /// Maximum heading turn rate cap in degrees per second.
    pub max_turn_rate_deg_per_sec: f64,
    /// Ground acceleration in the takeoff roll in knots per second.
    pub takeoff_accel_kt_per_sec: f64,
    /// Braking deceleration in the landing roll in knots per second.
    pub rollout_decel_kt_per_sec: f64,
    /// Certified service ceiling in feet MSL.
    pub max_altitude_ft: f64,
}

/// Built-in Airbus A320 performance profile (`M`).
pub const A320_PERFORMANCE: AircraftPerformance = AircraftPerformance {
    vr_kt: 140.0,
    initial_climb_kt: 175.0,
    circuit_kt: 180.0,
    cruise_kt: 450.0,
    approach_kt: 160.0,
    final_kt: 135.0,
    min_operating_kt: 125.0,
    max_operating_kt: 470.0,
    accel_kt_per_sec: 2.5,
    decel_kt_per_sec: 2.0,
    climb_fpm: 2_200.0,
    descent_fpm: 1_800.0,
    bank_angle_deg: 25.0,
    max_turn_rate_deg_per_sec: 3.0,
    takeoff_accel_kt_per_sec: 4.0,
    rollout_decel_kt_per_sec: 3.0,
    max_altitude_ft: 39_000.0,
};

/// Built-in Boeing 737-800 performance profile (`M`).
pub const B737_800_PERFORMANCE: AircraftPerformance = AircraftPerformance {
    vr_kt: 145.0,
    initial_climb_kt: 180.0,
    circuit_kt: 185.0,
    cruise_kt: 455.0,
    approach_kt: 165.0,
    final_kt: 142.0,
    min_operating_kt: 130.0,
    max_operating_kt: 475.0,
    accel_kt_per_sec: 2.6,
    decel_kt_per_sec: 1.9,
    climb_fpm: 2_400.0,
    descent_fpm: 1_900.0,
    bank_angle_deg: 25.0,
    max_turn_rate_deg_per_sec: 3.0,
    takeoff_accel_kt_per_sec: 4.0,
    rollout_decel_kt_per_sec: 3.0,
    max_altitude_ft: 41_000.0,
};

/// Built-in Cessna 172 Skyhawk performance profile (`L`).
pub const C172_PERFORMANCE: AircraftPerformance = AircraftPerformance {
    vr_kt: 55.0,
    initial_climb_kt: 74.0,
    circuit_kt: 90.0,
    cruise_kt: 115.0,
    approach_kt: 75.0,
    final_kt: 65.0,
    min_operating_kt: 50.0,
    max_operating_kt: 140.0,
    accel_kt_per_sec: 1.5,
    decel_kt_per_sec: 1.5,
    climb_fpm: 700.0,
    descent_fpm: 600.0,
    bank_angle_deg: 20.0,
    max_turn_rate_deg_per_sec: 3.0,
    takeoff_accel_kt_per_sec: 3.5,
    rollout_decel_kt_per_sec: 4.0,
    max_altitude_ft: 14_000.0,
};

/// Built-in Boeing 777-300ER performance profile (`H` / `J` wake fallback).
pub const B77W_PERFORMANCE: AircraftPerformance = AircraftPerformance {
    vr_kt: 160.0,
    initial_climb_kt: 195.0,
    circuit_kt: 200.0,
    cruise_kt: 490.0,
    approach_kt: 175.0,
    final_kt: 150.0,
    min_operating_kt: 138.0,
    max_operating_kt: 510.0,
    accel_kt_per_sec: 2.2,
    decel_kt_per_sec: 1.7,
    climb_fpm: 2_000.0,
    descent_fpm: 1_700.0,
    bank_angle_deg: 25.0,
    max_turn_rate_deg_per_sec: 2.5,
    takeoff_accel_kt_per_sec: 3.5,
    rollout_decel_kt_per_sec: 2.8,
    max_altitude_ft: 43_000.0,
};

impl AircraftPerformance {
    /// Return the built-in performance profile for a resolved [`AircraftModel`].
    #[must_use]
    pub const fn for_model(model: AircraftModel) -> Self {
        match model {
            AircraftModel::C172 => C172_PERFORMANCE,
            AircraftModel::B737 => B737_800_PERFORMANCE,
            AircraftModel::A320 => A320_PERFORMANCE,
            AircraftModel::B77W => B77W_PERFORMANCE,
        }
    }

    /// Resolve a built-in performance profile from an ICAO aircraft type code, falling back
    /// deterministically by [`WakeTurbulenceCategory`] for unrecognized ICAO types.
    #[must_use]
    pub fn resolve(aircraft_type: &str, wake_turbulence: WakeTurbulenceCategory) -> Self {
        Self::for_model(AircraftModel::resolve(aircraft_type, wake_turbulence))
    }

    /// Integer `(min_kt, max_kt)` commanded TAS bounds for validation and UI hints.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "built-in operating speed bounds are positive and well within u16"
    )]
    pub fn speed_envelope_kt(self) -> (u16, u16) {
        (
            self.min_operating_kt.ceil() as u16,
            self.max_operating_kt.floor() as u16,
        )
    }

    /// Integer service ceiling in feet MSL for altitude validation and UI hints.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "built-in service ceilings are well within i32"
    )]
    pub fn max_altitude_i32(self) -> i32 {
        self.max_altitude_ft.floor() as i32
    }

    /// Normal phase TAS in knots when no explicit instructor speed restriction is active.
    ///
    /// Respects standard 250 kt terminal airspace speed below 10,000 ft for jets and uses
    /// `initial_climb_kt` during low-altitude climb below 5,000 ft.
    #[must_use]
    pub fn normal_airborne_speed_kt(self, altitude_ft: f64, target_altitude_ft: f64) -> f64 {
        let alt = if altitude_ft.is_finite() {
            altitude_ft.max(0.0)
        } else {
            0.0
        };
        let target = if target_altitude_ft.is_finite() {
            target_altitude_ft.max(0.0)
        } else {
            alt
        };
        let desired = if target > alt + 100.0 && alt < 5_000.0 {
            self.initial_climb_kt
        } else if alt < 10_000.0 {
            self.cruise_kt.min(250.0)
        } else {
            self.cruise_kt
        };
        self.clamp_speed_kt(desired)
    }

    /// Clamp a requested TAS in knots to `[min_operating_kt, max_operating_kt]`.
    /// Non-finite inputs clamp deterministically to the operating bounds.
    #[must_use]
    pub fn clamp_speed_kt(self, speed_kt: f64) -> f64 {
        if speed_kt.is_nan() || speed_kt == f64::NEG_INFINITY {
            self.min_operating_kt
        } else if speed_kt == f64::INFINITY {
            self.max_operating_kt
        } else {
            speed_kt.clamp(self.min_operating_kt, self.max_operating_kt)
        }
    }

    /// Compute the coordinated-turn heading rate in degrees per second at `tas_kt`,
    /// bounded by `max_turn_rate_deg_per_sec`.
    #[must_use]
    pub fn turn_rate_deg_per_sec(self, tas_kt: f64) -> f64 {
        let effective_tas_kt = if tas_kt.is_finite() {
            tas_kt.max(self.min_operating_kt)
        } else {
            self.min_operating_kt
        };
        let speed_mps = effective_tas_kt * METRES_PER_SECOND_PER_KNOT;
        if speed_mps <= 0.0 || !self.bank_angle_deg.is_finite() || self.bank_angle_deg <= 0.0 {
            return 0.0;
        }
        let bank_rad = self.bank_angle_deg.to_radians();
        let coordinated_deg_per_sec =
            (STANDARD_GRAVITY_MPS2 * bank_rad.tan() / speed_mps).to_degrees();
        coordinated_deg_per_sec
            .min(self.max_turn_rate_deg_per_sec)
            .max(0.0)
    }
}

impl AircraftModel {
    /// Built-in Phase 5 performance profile for this aircraft model.
    #[must_use]
    pub const fn performance(self) -> AircraftPerformance {
        AircraftPerformance::for_model(self)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AircraftPerformance, A320_PERFORMANCE, B737_800_PERFORMANCE, B77W_PERFORMANCE,
        C172_PERFORMANCE,
    };
    use crate::aircraft::{AircraftModel, WakeTurbulenceCategory};

    #[test]
    fn resolves_builtin_profiles_by_icao_type_and_wake_fallback() {
        assert_eq!(
            AircraftPerformance::resolve("A320", WakeTurbulenceCategory::Medium),
            A320_PERFORMANCE
        );
        assert_eq!(
            AircraftPerformance::resolve("a20n", WakeTurbulenceCategory::Medium),
            A320_PERFORMANCE
        );
        assert_eq!(
            AircraftPerformance::resolve("B738", WakeTurbulenceCategory::Medium),
            B737_800_PERFORMANCE
        );
        assert_eq!(
            AircraftPerformance::resolve("b737", WakeTurbulenceCategory::Medium),
            B737_800_PERFORMANCE
        );
        assert_eq!(
            AircraftPerformance::resolve("C172", WakeTurbulenceCategory::Light),
            C172_PERFORMANCE
        );
        assert_eq!(
            AircraftPerformance::resolve("B77W", WakeTurbulenceCategory::Heavy),
            B77W_PERFORMANCE
        );

        // Unrecognized ICAO types fall back deterministically by wake category.
        assert_eq!(
            AircraftPerformance::resolve("PA28", WakeTurbulenceCategory::Light),
            C172_PERFORMANCE
        );
        assert_eq!(
            AircraftPerformance::resolve("E195", WakeTurbulenceCategory::Medium),
            A320_PERFORMANCE
        );
        assert_eq!(
            AircraftPerformance::resolve("A359", WakeTurbulenceCategory::Heavy),
            B77W_PERFORMANCE
        );
        assert_eq!(
            AircraftPerformance::resolve("A388", WakeTurbulenceCategory::Super),
            B77W_PERFORMANCE
        );
    }

    #[test]
    fn builtin_profiles_satisfy_speed_envelope_and_positive_rate_invariants() {
        for model in [
            AircraftModel::C172,
            AircraftModel::A320,
            AircraftModel::B737,
            AircraftModel::B77W,
        ] {
            let p = model.performance();
            assert!(p.min_operating_kt > 0.0, "{model:?}");
            assert!(p.min_operating_kt <= p.vr_kt, "{model:?}");
            assert!(p.min_operating_kt <= p.final_kt, "{model:?}");
            assert!(p.final_kt < p.approach_kt, "{model:?}");
            assert!(p.approach_kt < p.circuit_kt, "{model:?}");
            assert!(p.vr_kt < p.initial_climb_kt, "{model:?}");
            assert!(p.initial_climb_kt <= p.circuit_kt, "{model:?}");
            assert!(p.circuit_kt < p.cruise_kt, "{model:?}");
            assert!(p.cruise_kt <= p.max_operating_kt, "{model:?}");
            assert!(
                p.accel_kt_per_sec > 0.0 && p.decel_kt_per_sec > 0.0,
                "{model:?}"
            );
            assert!(p.climb_fpm > 0.0 && p.descent_fpm > 0.0, "{model:?}");
            assert!(
                p.bank_angle_deg > 0.0 && p.bank_angle_deg < 45.0,
                "{model:?}"
            );
            assert!(
                p.max_turn_rate_deg_per_sec > 0.0 && p.max_turn_rate_deg_per_sec <= 5.0,
                "{model:?}"
            );
        }

        // B737-800 and A320 are distinct medium jet profiles, both clearly faster than C172.
        assert_ne!(A320_PERFORMANCE, B737_800_PERFORMANCE);
        const {
            assert!(C172_PERFORMANCE.cruise_kt < A320_PERFORMANCE.min_operating_kt);
        }
    }

    #[test]
    fn clamps_requested_speeds_and_non_finite_inputs_to_operating_envelope() {
        let a320 = A320_PERFORMANCE;
        assert_eq!(a320.clamp_speed_kt(80.0), a320.min_operating_kt);
        assert_eq!(a320.clamp_speed_kt(250.0), 250.0);
        assert_eq!(a320.clamp_speed_kt(600.0), a320.max_operating_kt);
        assert_eq!(a320.clamp_speed_kt(f64::NAN), a320.min_operating_kt);
        assert_eq!(
            a320.clamp_speed_kt(f64::NEG_INFINITY),
            a320.min_operating_kt
        );
        assert_eq!(a320.clamp_speed_kt(f64::INFINITY), a320.max_operating_kt);
    }

    #[test]
    fn coordinated_turn_rate_respects_bank_angle_speed_and_cap() {
        // C172 at 90 kt with 20 deg bank exceeds 3 deg/s, so the standard-rate cap applies.
        assert_eq!(
            C172_PERFORMANCE.turn_rate_deg_per_sec(90.0),
            C172_PERFORMANCE.max_turn_rate_deg_per_sec
        );

        // A320 turns slower at higher TAS for the same 25 deg bank angle.
        let slow_turn = A320_PERFORMANCE.turn_rate_deg_per_sec(180.0);
        let fast_turn = A320_PERFORMANCE.turn_rate_deg_per_sec(360.0);
        assert!(slow_turn > 2.5 && slow_turn <= A320_PERFORMANCE.max_turn_rate_deg_per_sec);
        assert!(fast_turn > 1.0 && fast_turn < slow_turn);
        assert!((slow_turn / fast_turn - 2.0).abs() < 1e-9);
    }

    #[test]
    fn normal_airborne_speed_and_envelopes_reflect_phase_and_altitude() {
        assert_eq!(A320_PERFORMANCE.speed_envelope_kt(), (125, 470));
        assert_eq!(B737_800_PERFORMANCE.speed_envelope_kt(), (130, 475));
        assert_eq!(C172_PERFORMANCE.speed_envelope_kt(), (50, 140));
        assert_eq!(A320_PERFORMANCE.max_altitude_i32(), 39_000);
        assert_eq!(C172_PERFORMANCE.max_altitude_i32(), 14_000);

        // Low-altitude climb uses initial_climb_kt; level below FL100 caps jets at 250 kt.
        assert_eq!(
            A320_PERFORMANCE.normal_airborne_speed_kt(1_800.0, 3_000.0),
            A320_PERFORMANCE.initial_climb_kt
        );
        assert_eq!(
            A320_PERFORMANCE.normal_airborne_speed_kt(3_000.0, 3_000.0),
            250.0
        );
        assert_eq!(
            A320_PERFORMANCE.normal_airborne_speed_kt(12_000.0, 12_000.0),
            A320_PERFORMANCE.cruise_kt
        );
        assert_eq!(
            C172_PERFORMANCE.normal_airborne_speed_kt(3_000.0, 3_000.0),
            C172_PERFORMANCE.cruise_kt
        );
    }
}
