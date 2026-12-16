use atc_shared::{
    aircraft::{LandingOption, TurnDirection},
    ids::AtcCallsign,
    pattern::{PatternDeparture, PatternDirection, PatternJoinMode},
    protocol::TrainerCommand,
};

use super::{context::OpsContext, ground, pattern, runway, transfer, vectoring};

/// Unified instructor action targeting a selected (or HUD-identified) aircraft.
///
/// Shared by the instructor context menu, `AIRCRAFT CONTROL` panel, and `TRANSFERS` queue HUD.
#[derive(Debug, Clone, PartialEq)]
pub enum AircraftAction {
    // Ground movement
    ClearanceReceived,
    ApproveStartup,
    Move,
    Stop,
    MarkDepReady,
    Shutdown,
    // Runway operations
    Takeoff,
    TakeoffIntoPattern {
        direction: Option<PatternDirection>,
    },
    RejectTakeoff,
    PatternLand(LandingOption),
    GoAround,
    // Airborne vectoring
    AssignHeading {
        heading_deg: u16,
        turn_direction: TurnDirection,
    },
    AssignAltitude(i32),
    AssignSpeed(Option<u16>),
    // VFR traffic patterns & orbits
    JoinTrafficPattern {
        runway: String,
        direction: Option<PatternDirection>,
        join: PatternJoinMode,
    },
    ExtendUpwind,
    ExtendDownwind,
    OrbitPattern(PatternDirection),
    ResumePattern,
    DepartPattern(PatternDeparture),
    // Emulated-neighbor transfers
    InitiateInboundTransfer(AtcCallsign),
    CancelInboundTransfer,
    AcceptOutboundTransfer,
    RejectOutboundTransfer,
}

/// Feature-owned command offer shared between the instructor context menu and control panel.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionOffer {
    pub action: AircraftAction,
    pub enabled: bool,
    pub reason: Option<&'static str>,
}

impl ActionOffer {
    #[must_use]
    pub const fn enabled(action: AircraftAction) -> Self {
        Self {
            action,
            enabled: true,
            reason: None,
        }
    }

    #[must_use]
    pub const fn disabled(action: AircraftAction, reason: &'static str) -> Self {
        Self {
            action,
            enabled: false,
            reason: Some(reason),
        }
    }
}

impl AircraftAction {
    /// Builds the authoritative [`TrainerCommand`] for this action in `ctx`, enforcing all
    /// shared eligibility and session rules.
    #[must_use]
    pub fn command(&self, ctx: &OpsContext<'_>) -> Option<TrainerCommand> {
        match self {
            Self::ClearanceReceived
            | Self::ApproveStartup
            | Self::Move
            | Self::Stop
            | Self::MarkDepReady
            | Self::Shutdown => ground::build_command(ctx, self),
            Self::Takeoff => runway::build_takeoff_command(ctx),
            Self::TakeoffIntoPattern { direction } => {
                pattern::build_takeoff_into_pattern_command(ctx, *direction)
            }
            Self::RejectTakeoff => runway::build_reject_takeoff_command(ctx.aircraft),
            Self::PatternLand(option) => pattern::build_pattern_land_command(ctx, *option),
            Self::GoAround => runway::build_go_around_command(ctx.aircraft),
            Self::AssignHeading {
                heading_deg,
                turn_direction,
            } => {
                vectoring::build_assign_heading_command(ctx.aircraft, *heading_deg, *turn_direction)
            }
            Self::AssignAltitude(altitude_ft) => {
                vectoring::build_assign_altitude_command(ctx.aircraft, *altitude_ft)
            }
            Self::AssignSpeed(speed_kt) => {
                vectoring::build_assign_speed_command(ctx.aircraft, *speed_kt)
            }
            Self::JoinTrafficPattern {
                runway,
                direction,
                join,
            } => pattern::build_join_pattern_command(ctx, runway, *direction, join.clone()),
            Self::ExtendUpwind => pattern::build_extend_upwind_command(ctx.aircraft),
            Self::ExtendDownwind => pattern::build_extend_downwind_command(ctx.aircraft),
            Self::OrbitPattern(direction) => {
                pattern::build_orbit_pattern_command(ctx.aircraft, *direction)
            }
            Self::ResumePattern => pattern::build_resume_pattern_command(ctx.aircraft),
            Self::DepartPattern(departure) => {
                pattern::build_depart_pattern_command(ctx.aircraft, departure.clone())
            }
            Self::InitiateInboundTransfer(_)
            | Self::CancelInboundTransfer
            | Self::AcceptOutboundTransfer
            | Self::RejectOutboundTransfer => transfer::build_command(ctx, self),
        }
    }
}
