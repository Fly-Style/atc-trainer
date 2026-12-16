use atc_shared::{
    aircraft::{
        AircraftState, LandingOption, MovementMode, PhysicalAircraftState, RunwayClearance,
    },
    pattern::PatternDirection,
    protocol::TrainerCommand,
    rules::{self, Refusal},
    runway::RunwayCatalog,
    GroundState,
};

use crate::{
    core::role::{InstructorInteraction, InteractionMode},
    sector::Anchor,
};

use super::{
    action::{ActionOffer, AircraftAction},
    context::OpsContext,
    pattern::published_direction_for,
};

/// All four `TDZ`-gated landing options in display order.
pub const LANDING_OPTIONS: [LandingOption; 4] = [
    LandingOption::FullStop,
    LandingOption::TouchAndGo,
    LandingOption::LowPass,
    LandingOption::StopAndGo,
];

/// Runway command eligibility derived purely from physical aircraft state and airport anchors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunwayEligibility {
    /// Runway designator (e.g. `"36R"`) when the aircraft can take off right now from a `TORA`
    /// anchor or after a stop-and-go.
    pub takeoff_runway: Option<String>,
    /// True when the takeoff runway also has a matching `TDZ` anchor for `TakeoffIntoPattern`.
    pub can_takeoff_into_pattern: bool,
    /// True when takeoff eligibility comes from a completed stop-and-go on the runway.
    pub post_stop_and_go: bool,
    /// True during line-up or takeoff roll when a rejected takeoff can be issued.
    pub can_reject_takeoff: bool,
    /// True when the aircraft is airborne and permitted to receive a landing clearance now.
    pub can_land: bool,
    /// True when the aircraft is inside a traffic pattern but not on `BASE-TO-FINAL`.
    pub pattern_landing_blocked: bool,
    /// True when the aircraft is airborne on an active landing clearance or pattern `BASE-TO-FINAL`.
    pub can_go_around: bool,
}

/// Takeoff offers for a stationary aircraft ready on a `TORA` anchor or post-stop-and-go.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TakeoffOffers {
    pub runway: String,
    pub post_stop_and_go: bool,
    pub takeoff: ActionOffer,
    pub takeoff_into_pattern: Option<(PatternDirection, ActionOffer)>,
}

/// Unified airborne landing offers shared by the instructor menu and control panel.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LandingOffers {
    pub in_pattern_runway: Option<String>,
    pub can_land: bool,
    pub awaits_landing_clearance: bool,
    pub reason: Option<&'static str>,
    pub options: [LandingOption; 4],
}

/// Feature-owned Tower runway offers shared by the instructor context menu and control panel.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RunwayOffers {
    pub takeoff: Option<TakeoffOffers>,
    pub reject_takeoff: Option<ActionOffer>,
    pub landing: Option<LandingOffers>,
    pub go_around: Option<ActionOffer>,
    pub landing_roll: bool,
}

/// Evaluates instructor Tower runway command eligibility for `physical` at `anchors`.
#[must_use]
pub fn runway_eligibility(
    physical: &PhysicalAircraftState,
    anchors: &[Anchor],
) -> RunwayEligibility {
    let runways = RunwayCatalog::from_anchors(anchors.iter().map(|anchor| &anchor.ground));
    let takeoff_grant = rules::takeoff(physical, &runways).ok();
    let takeoff_runway = takeoff_grant.map(|grant| grant.runway.to_string());
    let post_stop_and_go = takeoff_grant.is_some_and(|grant| grant.post_stop_and_go);
    let can_takeoff_into_pattern =
        takeoff_grant.is_some_and(|grant| runways.tdz(grant.runway).is_some());

    let can_reject_takeoff = rules::reject_takeoff(physical).is_ok();
    let land_result = rules::can_land_any(physical, &runways);
    let can_land = land_result.is_ok();
    let pattern_landing_blocked =
        matches!(land_result, Err(Refusal::PatternLandingRequiresBaseToFinal));
    let can_go_around = rules::go_around(physical).is_ok();

    RunwayEligibility {
        takeoff_runway,
        can_takeoff_into_pattern,
        post_stop_and_go,
        can_reject_takeoff,
        can_land,
        pattern_landing_blocked,
        can_go_around,
    }
}

/// Single shared eligibility rule for entering interactive `TDZ` landing-pick mode (resolves `D8`).
#[must_use]
pub(crate) fn can_pick_landing(physical: &PhysicalAircraftState, anchors: &[Anchor]) -> bool {
    physical.traffic_pattern.is_none() && runway_eligibility(physical, anchors).can_land
}

/// Computes feature-owned runway offers for `ctx`, unifying menu and panel rules (`D7`, `D8`).
#[must_use]
pub(crate) fn offers(ctx: &OpsContext<'_>) -> RunwayOffers {
    let aircraft = ctx.aircraft;
    let physical = &aircraft.physical;
    let elig = runway_eligibility(physical, ctx.anchors);

    let takeoff = elig.takeoff_runway.map(|runway| {
        let takeoff_into_pattern =
            (elig.can_takeoff_into_pattern && aircraft.can_fly_traffic_pattern()).then(|| {
                let dir = published_direction_for(ctx.published_patterns, &runway);
                (
                    dir,
                    ActionOffer::enabled(AircraftAction::TakeoffIntoPattern { direction: None }),
                )
            });
        TakeoffOffers {
            runway,
            post_stop_and_go: elig.post_stop_and_go,
            takeoff: ActionOffer::enabled(AircraftAction::Takeoff),
            takeoff_into_pattern,
        }
    });

    let reject_takeoff = elig
        .can_reject_takeoff
        .then_some(ActionOffer::enabled(AircraftAction::RejectTakeoff));

    let landing = (physical.ground_state == GroundState::Flight).then(|| {
        let in_pattern_runway = physical
            .traffic_pattern
            .as_ref()
            .map(|pat| pat.runway.clone());
        let reason = if elig.pattern_landing_blocked {
            Some("Land on BASE-TO-FINAL only")
        } else if !elig.can_land {
            if in_pattern_runway.is_some() {
                Some("No TDZ anchor for pattern runway")
            } else {
                Some("No TDZ anchors for this airport")
            }
        } else {
            None
        };
        LandingOffers {
            in_pattern_runway,
            can_land: elig.can_land,
            awaits_landing_clearance: physical.awaits_landing_clearance(),
            reason,
            options: LANDING_OPTIONS,
        }
    });

    let go_around = elig
        .can_go_around
        .then_some(ActionOffer::enabled(AircraftAction::GoAround));

    RunwayOffers {
        takeoff,
        reject_takeoff,
        landing,
        go_around,
        landing_roll: physical.movement_mode == MovementMode::LandingRoll,
    }
}

/// Menu label for a `TDZ` landing option.
#[must_use]
pub const fn landing_option_menu_label(option: LandingOption) -> &'static str {
    match option {
        LandingOption::FullStop => "Land (Full Stop)…",
        LandingOption::TouchAndGo => "Touch & Go…",
        LandingOption::LowPass => "Low Pass…",
        LandingOption::StopAndGo => "Stop & Go…",
    }
}

/// Compact button label for a `TDZ` landing option inside `AIRCRAFT CONTROL`.
#[must_use]
pub const fn landing_option_short_label(option: LandingOption) -> &'static str {
    match option {
        LandingOption::FullStop => "Full Stop",
        LandingOption::TouchAndGo => "Touch & Go",
        LandingOption::LowPass => "Low Pass",
        LandingOption::StopAndGo => "Stop & Go",
    }
}

/// Status-bar prompt while picking a `TDZ` anchor for `option`.
#[must_use]
pub const fn landing_picking_prompt(option: LandingOption, has_tdz_anchors: bool) -> &'static str {
    if !has_tdz_anchors {
        return "No TDZ anchors for this airport · Esc to cancel";
    }
    match option {
        LandingOption::FullStop => "Click a TDZ anchor for Full Stop · Esc to cancel",
        LandingOption::TouchAndGo => "Click a TDZ anchor for Touch & Go · Esc to cancel",
        LandingOption::LowPass => "Click a TDZ anchor for Low Pass · Esc to cancel",
        LandingOption::StopAndGo => "Click a TDZ anchor for Stop & Go · Esc to cancel",
    }
}

/// Concise summary of an active server runway clearance for instructor panels.
#[must_use]
pub fn active_clearance_summary(clearance: &RunwayClearance, mode: MovementMode) -> String {
    match clearance {
        RunwayClearance::Takeoff { runway } => {
            let phase = match mode {
                MovementMode::Lineup => "Line-up",
                MovementMode::TakeoffRoll => "Takeoff roll",
                MovementMode::Airborne => "Departure climb",
                _ => "Takeoff",
            };
            format!("RWY {runway} · {phase}")
        }
        RunwayClearance::Landing { runway, option } => match (option, mode) {
            (LandingOption::StopAndGo, MovementMode::Holding | MovementMode::Parked) => {
                format!("RWY {runway} · Stop & Go ready")
            }
            (LandingOption::StopAndGo, MovementMode::LandingRoll) => {
                format!("RWY {runway} · Stop & Go roll")
            }
            _ => format!("RWY {runway} · {}", landing_option_short_label(*option)),
        },
    }
}

/// Builds `TrainerCommand::Takeoff` only when `ctx.aircraft` is eligible at a `TORA` anchor or
/// stopped on the runway after a stop-and-go.
#[must_use]
pub fn build_takeoff_command(ctx: &OpsContext<'_>) -> Option<TrainerCommand> {
    let runways = ctx.runway_catalog();
    rules::takeoff(&ctx.aircraft.physical, &runways)
        .ok()
        .map(|_| TrainerCommand::Takeoff {
            aircraft_id: ctx.aircraft.aircraft_id.clone(),
        })
}

/// Builds `TrainerCommand::TriggerRejectedTakeoff` only during line-up or takeoff roll.
#[must_use]
pub fn build_reject_takeoff_command(aircraft: &AircraftState) -> Option<TrainerCommand> {
    rules::reject_takeoff(&aircraft.physical).is_ok().then(|| {
        TrainerCommand::TriggerRejectedTakeoff {
            aircraft_id: aircraft.aircraft_id.clone(),
        }
    })
}

/// Builds `TrainerCommand::Land` only for an airborne aircraft targeting a valid `TDZ` anchor.
/// For aircraft inside a traffic pattern, landing is gated strictly to `BASE-TO-FINAL` on the
/// pattern's runway.
#[must_use]
pub fn build_land_command(
    aircraft: &AircraftState,
    anchor: &Anchor,
    option: LandingOption,
) -> Option<TrainerCommand> {
    rules::land(&aircraft.physical, &anchor.ground).ok()?;
    Some(TrainerCommand::Land {
        aircraft_id: aircraft.aircraft_id.clone(),
        anchor_id: anchor.ground.id.clone(),
        option,
    })
}

/// Builds `TrainerCommand::TriggerGoAround` only for an airborne aircraft on an active approach
/// or established on `BASE-TO-FINAL` in a traffic pattern.
#[must_use]
pub fn build_go_around_command(aircraft: &AircraftState) -> Option<TrainerCommand> {
    rules::go_around(&aircraft.physical)
        .is_ok()
        .then(|| TrainerCommand::TriggerGoAround {
            aircraft_id: aircraft.aircraft_id.clone(),
        })
}

impl InstructorInteraction {
    #[must_use]
    pub(crate) const fn landing_selection(
        &self,
    ) -> Option<(&atc_shared::ids::AircraftId, LandingOption)> {
        match (&self.mode, self.selected_aircraft.as_ref()) {
            (InteractionMode::PickLanding { option }, Some(aircraft_id)) => {
                Some((aircraft_id, *option))
            }
            _ => None,
        }
    }

    #[must_use]
    pub(crate) const fn picking_landing(&self) -> bool {
        self.landing_selection().is_some()
    }

    pub(crate) fn cancel_landing(&mut self) -> bool {
        if !matches!(self.mode, InteractionMode::PickLanding { .. }) {
            return false;
        }
        self.mode = InteractionMode::Idle;
        true
    }

    /// Toggles `TDZ` anchor picking for `option` from `AIRCRAFT CONTROL`.
    pub(crate) fn toggle_landing_pick(
        &mut self,
        aircraft: Option<&AircraftState>,
        anchors: &[Anchor],
        option: LandingOption,
    ) -> bool {
        let Some(aircraft) =
            aircraft.filter(|entry| self.selected_aircraft.as_ref() == Some(&entry.aircraft_id))
        else {
            return false;
        };
        if self.mode == (InteractionMode::PickLanding { option }) {
            self.mode = InteractionMode::Idle;
            return true;
        }
        if !can_pick_landing(&aircraft.physical, anchors) {
            return false;
        }
        self.dismiss_menu();
        self.mode = InteractionMode::PickLanding { option };
        true
    }

    /// Resolves a clicked anchor while in `PickLanding`, dispatching `TrainerCommand::Land` only
    /// for a valid `TDZ` anchor and exiting picking mode.
    #[must_use]
    pub(crate) fn pick_landing_target(
        &mut self,
        aircraft: Option<&AircraftState>,
        anchor: &Anchor,
    ) -> Option<TrainerCommand> {
        let (selected_id, option) = self.landing_selection()?;
        let aircraft = aircraft.filter(|entry| &entry.aircraft_id == selected_id)?;
        let command = build_land_command(aircraft, anchor, option)?;
        self.mode = InteractionMode::Idle;
        Some(command)
    }
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LandingOption, MovementMode,
            PhysicalAircraftState, RunwayClearance, SquawkMode, StudentAircraftState,
            WakeTurbulenceCategory,
        },
        ids::AircraftId,
        pattern::{PatternDirection, PatternLeg, PatternManeuver, TrafficPatternState},
        protocol::TrainerCommand,
        AnchorCapability, AnchorSpeedClass, GroundAnchorId, GroundState,
    };

    use super::{
        build_go_around_command, build_land_command, build_reject_takeoff_command,
        build_takeoff_command, runway_eligibility, LANDING_OPTIONS,
    };
    use crate::{
        core::{
            instructor::context::OpsContext,
            role::{InstructorInteraction, InteractionMode},
        },
        sector::Anchor,
    };

    const TORA_36R: (f64, f64) = (50.326_466_111_1, 30.903_933_333_3);
    const TDZ_36R: (f64, f64) = (50.328_552_152_8, 30.904_116_805_6);

    fn anchor(
        id: &str,
        (lat_deg, lon_deg): (f64, f64),
        capabilities: &[AnchorCapability],
    ) -> Anchor {
        Anchor {
            ground: atc_shared::GroundAnchor {
                id: id.into(),
                lat_deg,
                lon_deg,
                speed_class: AnchorSpeedClass::Main,
                capabilities: capabilities.to_vec(),
            },
            position: [0.0, 0.0],
        }
    }

    fn catalog() -> Vec<Anchor> {
        vec![
            anchor("HOLD-A1", (50.326_0, 30.902_0), &[AnchorCapability::Taxi]),
            anchor(
                "RWY-36R-TORA",
                TORA_36R,
                &[AnchorCapability::Taxi, AnchorCapability::Tora],
            ),
            anchor("RWY-36R-TDZ", TDZ_36R, &[AnchorCapability::Tdz]),
        ]
    }

    fn aircraft(
        ground_state: GroundState,
        movement_mode: MovementMode,
        (lat_deg, lon_deg): (f64, f64),
    ) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: "A320".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EPWA".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(34_000),
                route: String::new(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                altitude_ft: if ground_state == GroundState::Flight {
                    2_500.0
                } else {
                    0.0
                },
                ground_speed_kt: if ground_state == GroundState::Flight {
                    160.0
                } else {
                    0.0
                },
                air_speed_kt: (ground_state == GroundState::Flight).then_some(160.0),
                movement_mode,
                squawk_mode: SquawkMode::Charlie,
                squawk_code: Some("4201".into()),
                ground_state,
                ..PhysicalAircraftState::parked_at(lat_deg, lon_deg, 360.0)
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    #[test]
    fn takeoff_requires_tora_anchor_or_stopped_stop_and_go() {
        let anchors = catalog();

        let at_hold = aircraft(
            GroundState::TaxiOut,
            MovementMode::Holding,
            (50.326_0, 30.902_0),
        );
        assert!(runway_eligibility(&at_hold.physical, &anchors)
            .takeoff_runway
            .is_none());
        assert!(build_takeoff_command(&OpsContext::new(&at_hold, &anchors)).is_none());

        for state in [GroundState::TaxiOut, GroundState::DepReady] {
            let at_tora = aircraft(state, MovementMode::Holding, TORA_36R);
            let elig = runway_eligibility(&at_tora.physical, &anchors);
            assert_eq!(elig.takeoff_runway.as_deref(), Some("36R"));
            assert!(!elig.post_stop_and_go);
            assert!(matches!(
                build_takeoff_command(&OpsContext::new(&at_tora, &anchors)),
                Some(TrainerCommand::Takeoff { aircraft_id }) if aircraft_id == at_tora.aircraft_id
            ));
        }

        let mut rolling = aircraft(GroundState::TaxiOut, MovementMode::Taxiing, TORA_36R);
        rolling.physical.ground_speed_kt = 8.0;
        assert!(build_takeoff_command(&OpsContext::new(&rolling, &anchors)).is_none());

        let mut post_sng = aircraft(
            GroundState::DepReady,
            MovementMode::Holding,
            (50.335, 30.905),
        );
        post_sng.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36R".into(),
            option: LandingOption::StopAndGo,
        });
        let elig = runway_eligibility(&post_sng.physical, &anchors);
        assert_eq!(elig.takeoff_runway.as_deref(), Some("36R"));
        assert!(elig.post_stop_and_go);
        assert!(build_takeoff_command(&OpsContext::new(&post_sng, &anchors)).is_some());

        post_sng.physical.movement_mode = MovementMode::LandingRoll;
        post_sng.physical.ground_speed_kt = 45.0;
        assert!(build_takeoff_command(&OpsContext::new(&post_sng, &anchors)).is_none());
    }

    #[test]
    fn landing_options_require_airborne_aircraft_and_tdz_anchor() {
        let anchors = catalog();
        let hold = &anchors[0];
        let tora = &anchors[1];
        let tdz = &anchors[2];

        let airborne = aircraft(GroundState::Flight, MovementMode::Airborne, (50.25, 30.91));
        assert!(runway_eligibility(&airborne.physical, &anchors).can_land);
        assert!(!runway_eligibility(&airborne.physical, &anchors[..2]).can_land);

        for option in LANDING_OPTIONS {
            assert!(build_land_command(&airborne, hold, option).is_none());
            assert!(build_land_command(&airborne, tora, option).is_none());
            let cmd = build_land_command(&airborne, tdz, option)
                .expect("TDZ anchor accepts all four landing options");
            assert!(matches!(
                cmd,
                TrainerCommand::Land {
                    aircraft_id,
                    anchor_id,
                    option: actual,
                } if aircraft_id == airborne.aircraft_id
                    && anchor_id == GroundAnchorId::new("RWY-36R-TDZ")
                    && actual == option
            ));
        }

        let grounded = aircraft(GroundState::Arrived, MovementMode::Holding, TDZ_36R);
        assert!(build_land_command(&grounded, tdz, LandingOption::FullStop).is_none());
    }

    #[test]
    fn go_around_and_reject_takeoff_are_gated_to_active_approach_and_takeoff_roll() {
        let mut airborne = aircraft(GroundState::Flight, MovementMode::Airborne, (50.25, 30.91));
        assert!(build_go_around_command(&airborne).is_none());

        airborne.physical.runway_clearance = Some(RunwayClearance::Takeoff {
            runway: "36R".into(),
        });
        assert!(build_go_around_command(&airborne).is_none());

        airborne.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36R".into(),
            option: LandingOption::FullStop,
        });
        assert!(matches!(
            build_go_around_command(&airborne),
            Some(TrainerCommand::TriggerGoAround { aircraft_id }) if aircraft_id == airborne.aircraft_id
        ));

        let mut dep = aircraft(GroundState::DepReady, MovementMode::Holding, TORA_36R);
        assert!(build_reject_takeoff_command(&dep).is_none());
        for mode in [MovementMode::Lineup, MovementMode::TakeoffRoll] {
            dep.physical.movement_mode = mode;
            assert!(matches!(
                build_reject_takeoff_command(&dep),
                Some(TrainerCommand::TriggerRejectedTakeoff { aircraft_id })
                    if aircraft_id == dep.aircraft_id
            ));
        }
    }

    #[test]
    fn landing_pick_state_machine_rejects_non_tdz_and_pattern_aircraft() {
        let anchors = catalog();
        let airborne = aircraft(GroundState::Flight, MovementMode::Airborne, (50.25, 30.91));
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(airborne.aircraft_id.clone()),
            ..Default::default()
        };

        // Pattern aircraft cannot enter interactive TDZ pick (they use direct PatternLand).
        let mut in_pattern = airborne.clone();
        in_pattern.physical.traffic_pattern = Some(TrafficPatternState {
            runway: "36R".into(),
            direction: PatternDirection::Left,
            leg: PatternLeg::BaseToFinal,
            maneuver: PatternManeuver::Normal,
            joining_via: None,
            overhead_joining: false,
        });
        assert!(!interaction.toggle_landing_pick(
            Some(&in_pattern),
            &anchors,
            LandingOption::FullStop
        ));

        assert!(interaction.toggle_landing_pick(
            Some(&airborne),
            &anchors,
            LandingOption::TouchAndGo
        ));
        assert_eq!(
            interaction.mode,
            InteractionMode::PickLanding {
                option: LandingOption::TouchAndGo
            }
        );

        assert!(interaction
            .pick_landing_target(Some(&airborne), &anchors[1])
            .is_none());
        assert!(interaction.picking_landing());

        let command = interaction
            .pick_landing_target(Some(&airborne), &anchors[2])
            .expect("TDZ click dispatches Land");
        assert!(matches!(
            command,
            TrainerCommand::Land {
                option: LandingOption::TouchAndGo,
                anchor_id,
                ..
            } if anchor_id == GroundAnchorId::new("RWY-36R-TDZ")
        ));
        assert_eq!(interaction.mode, InteractionMode::Idle);
    }
}
