use std::fmt;

use atc_shared::aircraft::{
    AirborneTargets, LandingOption, MovementMode, PhysicalAircraftState, RunwayClearance,
};
use atc_shared::ground::GroundState;
use atc_shared::pattern::{PatternLeg, PatternManeuver};

/// Compact, copyable runway clearance summary tracked as part of [`AircraftPhase`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunwayPhaseKind {
    Takeoff,
    Landing(LandingOption),
}

/// Canonical aircraft flight/ground phase snapshot used to detect and log transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AircraftPhase {
    pub ground_state: GroundState,
    pub movement_mode: MovementMode,
    pub runway_clearance: Option<RunwayPhaseKind>,
    pub pattern_leg: Option<PatternLeg>,
    pub pattern_maneuver: Option<PatternManeuver>,
}

impl AircraftPhase {
    #[must_use]
    pub fn from_physical(physical: &PhysicalAircraftState) -> Self {
        let runway_clearance = physical.runway_clearance.as_ref().map(|clr| match clr {
            RunwayClearance::Takeoff { .. } => RunwayPhaseKind::Takeoff,
            RunwayClearance::Landing { option, .. } => RunwayPhaseKind::Landing(*option),
        });
        let (pattern_leg, pattern_maneuver) = match &physical.traffic_pattern {
            Some(pattern) => (
                Some(pattern.leg),
                (pattern.maneuver != PatternManeuver::Normal).then_some(pattern.maneuver),
            ),
            None => (None, None),
        };
        Self {
            ground_state: physical.ground_state,
            movement_mode: physical.movement_mode,
            runway_clearance,
            pattern_leg,
            pattern_maneuver,
        }
    }
}

impl fmt::Display for AircraftPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ground_state == GroundState::Flight && self.movement_mode == MovementMode::Airborne
        {
            f.write_str("Airborne")?;
            if let Some(leg) = self.pattern_leg {
                write!(f, " (Pattern {}", pattern_leg_label(leg))?;
                if let Some(maneuver) = self.pattern_maneuver {
                    write!(f, ", {}", pattern_maneuver_label(maneuver))?;
                }
                if let Some(RunwayPhaseKind::Landing(opt)) = self.runway_clearance {
                    write!(f, ", Landing {}", landing_option_label(opt))?;
                }
                return f.write_str(")");
            }
            if let Some(runway) = self.runway_clearance {
                match runway {
                    RunwayPhaseKind::Takeoff => f.write_str(" (Takeoff)")?,
                    RunwayPhaseKind::Landing(opt) => {
                        write!(f, " (Landing {})", landing_option_label(opt))?;
                    }
                }
            }
            return Ok(());
        }

        match self.movement_mode {
            MovementMode::Lineup => {
                if matches!(self.runway_clearance, Some(RunwayPhaseKind::Takeoff)) {
                    return f.write_str("Lineup (Takeoff)");
                }
                return f.write_str(movement_mode_label(self.movement_mode));
            }
            MovementMode::TakeoffRoll | MovementMode::LandingRoll | MovementMode::Vacating => {
                return f.write_str(movement_mode_label(self.movement_mode));
            }
            _ => {}
        }

        write!(
            f,
            "{} ({})",
            ground_state_label(self.ground_state),
            movement_mode_label(self.movement_mode)
        )
    }
}

/// Lightweight telemetry snapshot captured alongside phase transitions and 10-second tracks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AircraftTelemetry {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub altitude_ft: f32,
    pub heading_deg: f32,
    pub ground_speed_kt: f32,
    pub vertical_speed_fpm: f32,
    pub airborne_targets: Option<AirborneTargets>,
}

impl From<&PhysicalAircraftState> for AircraftTelemetry {
    fn from(physical: &PhysicalAircraftState) -> Self {
        Self {
            lat_deg: physical.lat_deg,
            lon_deg: physical.lon_deg,
            altitude_ft: physical.altitude_ft,
            heading_deg: physical.heading_deg,
            ground_speed_kt: physical.ground_speed_kt,
            vertical_speed_fpm: physical.vertical_speed_fpm,
            airborne_targets: physical.airborne_targets,
        }
    }
}

/// Human-readable label for a landing option used in session logs.
#[must_use]
pub const fn landing_option_label(option: LandingOption) -> &'static str {
    match option {
        LandingOption::FullStop => "Full Stop",
        LandingOption::StopAndGo => "Stop & Go",
        LandingOption::TouchAndGo => "Touch & Go",
        LandingOption::LowPass => "Low Pass",
    }
}

const fn ground_state_label(state: GroundState) -> &'static str {
    match state {
        GroundState::New => "New",
        GroundState::Cleared => "Cleared",
        GroundState::Pushback => "Pushback",
        GroundState::Startup => "Startup",
        GroundState::TaxiOut => "Taxi Out",
        GroundState::DepReady => "Dep Ready",
        GroundState::Arrived => "Arrived",
        GroundState::TaxiIn => "Taxi In",
        GroundState::Shutdown => "Shutdown",
        GroundState::Flight => "Flight",
    }
}

const fn movement_mode_label(mode: MovementMode) -> &'static str {
    match mode {
        MovementMode::Parked => "Parked",
        MovementMode::Pushback => "Pushback",
        MovementMode::Taxiing => "Taxiing",
        MovementMode::Holding => "Holding",
        MovementMode::Lineup => "Lineup",
        MovementMode::TakeoffRoll => "Takeoff Roll",
        MovementMode::Airborne => "Airborne",
        MovementMode::LandingRoll => "Landing Roll",
        MovementMode::Vacating => "Vacating",
    }
}

const fn pattern_leg_label(leg: PatternLeg) -> &'static str {
    match leg {
        PatternLeg::Upwind => "Upwind",
        PatternLeg::Crosswind => "Crosswind",
        PatternLeg::Downwind => "Downwind",
        PatternLeg::BaseToFinal => "Base-to-Final",
    }
}

const fn pattern_maneuver_label(maneuver: PatternManeuver) -> &'static str {
    match maneuver {
        PatternManeuver::Normal => "Normal",
        PatternManeuver::ExtendedUpwind => "Extended Upwind",
        PatternManeuver::ExtendedDownwind => "Extended Downwind",
        PatternManeuver::OrbitLeft => "Orbit Left",
        PatternManeuver::OrbitRight => "Orbit Right",
    }
}
