use atc_shared::{
    aircraft::{MovementMode, PhysicalAircraftState},
    protocol::TrainerCommand,
    rules, GroundState,
};

use super::{
    action::{ActionOffer, AircraftAction},
    context::OpsContext,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalGroundAction {
    MarkDepReady,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GroundMovementEligibility {
    pub terminal_action: Option<TerminalGroundAction>,
    pub starting_taxi: bool,
    pub can_move: bool,
    pub can_stop: bool,
    pub can_finish_taxi: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroundStateTone {
    Green,
    Amber,
    Cyan,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionStatus {
    AutoStoppedOccupancy,
    PushingBack,
    Lineup,
    TakeoffRoll,
    LandingRoll,
    Airborne,
    Moving,
    Holding,
}

impl MotionStatus {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AutoStoppedOccupancy => "Auto-stopped: anchor occupied",
            Self::PushingBack => "Pushing back",
            Self::Lineup => "Lining up",
            Self::TakeoffRoll => "Takeoff roll",
            Self::LandingRoll => "Landing roll",
            Self::Airborne => "Airborne",
            Self::Moving => "Moving",
            Self::Holding => "Holding",
        }
    }

    #[must_use]
    pub const fn is_amber(self) -> bool {
        matches!(
            self,
            Self::AutoStoppedOccupancy
                | Self::PushingBack
                | Self::Lineup
                | Self::TakeoffRoll
                | Self::LandingRoll
        )
    }
}

/// Feature-owned ground offers shared by the instructor menu and control panel.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GroundOffers {
    pub clearance: Option<ActionOffer>,
    pub can_start_pushback: bool,
    pub pushback_in_progress: bool,
    pub approve_startup: Option<ActionOffer>,
    pub can_pick_route: bool,
    pub starting_taxi: bool,
    pub move_ground: Option<ActionOffer>,
    pub stop_ground: Option<ActionOffer>,
    pub terminal: Option<ActionOffer>,
    pub landing_roll: bool,
}

#[must_use]
pub(crate) fn is_pushback_in_progress(physical: &PhysicalAircraftState) -> bool {
    physical.active_pushback.is_some() || physical.ground_speed_kt != 0.0
}

#[must_use]
pub(crate) const fn ground_state_label(state: GroundState) -> &'static str {
    match state {
        GroundState::New => "NEW",
        GroundState::Cleared => "CLEARED",
        GroundState::Pushback => "PUSHBACK",
        GroundState::Startup => "STARTUP",
        GroundState::TaxiOut => "TAXI OUT",
        GroundState::DepReady => "DEP READY",
        GroundState::Arrived => "ARRIVED",
        GroundState::TaxiIn => "TAXI IN",
        GroundState::Shutdown => "SHUTDOWN",
        GroundState::Flight => "FLIGHT",
    }
}

#[must_use]
pub const fn ground_state_tone(state: GroundState) -> GroundStateTone {
    match state {
        GroundState::Startup | GroundState::TaxiOut | GroundState::TaxiIn => GroundStateTone::Green,
        GroundState::Pushback => GroundStateTone::Amber,
        GroundState::Cleared | GroundState::Arrived => GroundStateTone::Cyan,
        GroundState::New | GroundState::DepReady | GroundState::Shutdown | GroundState::Flight => {
            GroundStateTone::Muted
        }
    }
}

#[must_use]
pub fn motion_status(physical: &PhysicalAircraftState) -> MotionStatus {
    if physical.auto_stopped_for_occupancy {
        return MotionStatus::AutoStoppedOccupancy;
    }
    if physical.active_pushback.is_some() {
        return MotionStatus::PushingBack;
    }
    match physical.movement_mode {
        MovementMode::Pushback => return MotionStatus::PushingBack,
        MovementMode::Lineup => return MotionStatus::Lineup,
        MovementMode::TakeoffRoll => return MotionStatus::TakeoffRoll,
        MovementMode::LandingRoll => return MotionStatus::LandingRoll,
        MovementMode::Airborne => return MotionStatus::Airborne,
        MovementMode::Taxiing | MovementMode::Vacating => return MotionStatus::Moving,
        MovementMode::Parked | MovementMode::Holding => {}
    }
    if physical.ground_speed_kt > 0.0 {
        return MotionStatus::Moving;
    }
    MotionStatus::Holding
}

#[must_use]
pub(crate) fn ground_movement_eligibility(
    physical: &PhysicalAircraftState,
) -> GroundMovementEligibility {
    use GroundState::{Arrived, Startup, TaxiIn, TaxiOut};

    if rules::set_ground_route(physical).is_err() {
        return GroundMovementEligibility {
            terminal_action: None,
            starting_taxi: false,
            can_move: false,
            can_stop: false,
            can_finish_taxi: false,
        };
    }

    let starting_taxi = matches!(physical.ground_state, Startup | Arrived);
    let taxiing = physical.movement_mode == MovementMode::Taxiing;
    let terminal_action = match physical.ground_state {
        TaxiOut => Some(TerminalGroundAction::MarkDepReady),
        TaxiIn => Some(TerminalGroundAction::Shutdown),
        _ => None,
    };
    let can_finish_taxi = match physical.ground_state {
        TaxiOut => rules::mark_dep_ready(physical).is_ok(),
        TaxiIn => rules::mark_shutdown(physical).is_ok(),
        _ => false,
    };

    GroundMovementEligibility {
        terminal_action,
        starting_taxi,
        can_move: rules::move_ground(physical).is_ok(),
        can_stop: rules::stop_ground(physical).is_ok() && taxiing,
        can_finish_taxi,
    }
}

#[must_use]
pub(crate) fn offers(physical: &PhysicalAircraftState) -> GroundOffers {
    let movement = ground_movement_eligibility(physical);
    let can_pick_route = rules::set_ground_route(physical).is_ok();
    let terminal = match movement.terminal_action {
        Some(TerminalGroundAction::MarkDepReady) => Some(ActionOffer {
            action: AircraftAction::MarkDepReady,
            enabled: movement.can_finish_taxi,
            reason: (!movement.can_finish_taxi).then_some("Stop aircraft to mark ready"),
        }),
        Some(TerminalGroundAction::Shutdown) => Some(ActionOffer {
            action: AircraftAction::Shutdown,
            enabled: movement.can_finish_taxi,
            reason: (!movement.can_finish_taxi).then_some("Stop aircraft to shut down"),
        }),
        None => None,
    };

    GroundOffers {
        clearance: rules::mark_clearance_received(physical)
            .is_ok()
            .then_some(ActionOffer::enabled(AircraftAction::ClearanceReceived)),
        can_start_pushback: rules::start_pushback(physical).is_ok(),
        pushback_in_progress: physical.ground_state == GroundState::Pushback
            && is_pushback_in_progress(physical),
        approve_startup: rules::approve_startup(physical)
            .is_ok()
            .then_some(ActionOffer::enabled(AircraftAction::ApproveStartup)),
        can_pick_route,
        starting_taxi: movement.starting_taxi,
        move_ground: can_pick_route.then_some(ActionOffer {
            action: AircraftAction::Move,
            enabled: movement.can_move,
            reason: None,
        }),
        stop_ground: can_pick_route.then_some(ActionOffer {
            action: AircraftAction::Stop,
            enabled: movement.can_stop,
            reason: None,
        }),
        terminal,
        landing_roll: physical.movement_mode == MovementMode::LandingRoll,
    }
}

/// Builds a ground-movement [`TrainerCommand`] if `action` is a valid ground action for `ctx`.
#[must_use]
pub(crate) fn build_command(
    ctx: &OpsContext<'_>,
    action: &AircraftAction,
) -> Option<TrainerCommand> {
    let physical = &ctx.aircraft.physical;
    let aircraft_id = ctx.aircraft.aircraft_id.clone();
    match action {
        AircraftAction::ClearanceReceived if rules::mark_clearance_received(physical).is_ok() => {
            Some(TrainerCommand::MarkClearanceReceived { aircraft_id })
        }
        AircraftAction::ApproveStartup if rules::approve_startup(physical).is_ok() => {
            Some(TrainerCommand::ApproveStartup { aircraft_id })
        }
        AircraftAction::Move if ground_movement_eligibility(physical).can_move => {
            Some(TrainerCommand::MoveGroundAircraft { aircraft_id })
        }
        AircraftAction::Stop if ground_movement_eligibility(physical).can_stop => {
            Some(TrainerCommand::StopGroundAircraft { aircraft_id })
        }
        AircraftAction::MarkDepReady if rules::mark_dep_ready(physical).is_ok() => {
            Some(TrainerCommand::MarkDepReady { aircraft_id })
        }
        AircraftAction::Shutdown if rules::mark_shutdown(physical).is_ok() => {
            Some(TrainerCommand::MarkShutdown { aircraft_id })
        }
        _ => None,
    }
}
