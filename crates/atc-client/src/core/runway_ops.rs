use std::f64::consts::PI;

use atc_shared::{
    aircraft::{
        AircraftState, LandingOption, MovementMode, PhysicalAircraftState, RunwayClearance,
    },
    pattern::TrafficPatternState,
    protocol::TrainerCommand,
    GroundAnchorId, GroundState,
};

use crate::sector::Anchor;

use super::{
    anchors::{runway_designator, supports_runway_landing, supports_runway_takeoff},
    pattern_ops::find_tdz_anchor_for_runway,
    role::{InstructorInteraction, InteractionMode},
};

/// Largest distance in metres from a `TORA` anchor where a stationary aircraft can take off.
/// Matches `atc-server`'s `TORA_TOLERANCE_M`.
pub const TORA_TOLERANCE_M: f64 = 10.0;

const METRES_PER_DEGREE: f64 = 6_371_000.0 * PI / 180.0;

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

/// Flat-earth local-plane distance in metres between two `(lat_deg, lon_deg)` points.
#[must_use]
pub fn distance_m(from: (f64, f64), to: (f64, f64)) -> f64 {
    let cos_lat = from.0.to_radians().cos();
    let dlon = (to.1 - from.1 + 180.0).rem_euclid(360.0) - 180.0;
    let east = dlon * cos_lat * METRES_PER_DEGREE;
    let north = (to.0 - from.0) * METRES_PER_DEGREE;
    east.hypot(north)
}

/// Evaluates instructor Tower runway command eligibility for `physical` at `anchors`.
#[must_use]
pub fn runway_eligibility(
    physical: &PhysicalAircraftState,
    anchors: &[Anchor],
) -> RunwayEligibility {
    let stationary = physical.ground_speed_kt == 0.0
        && matches!(
            physical.movement_mode,
            MovementMode::Holding | MovementMode::Parked
        );
    let takeoff_ground_state = matches!(
        physical.ground_state,
        GroundState::TaxiOut | GroundState::DepReady
    );
    let (takeoff_runway, post_stop_and_go) = if stationary && takeoff_ground_state {
        match &physical.runway_clearance {
            Some(RunwayClearance::Landing {
                runway,
                option: LandingOption::StopAndGo,
            }) => (Some(runway.clone()), true),
            _ => {
                let runway = anchors
                    .iter()
                    .filter(|anchor| supports_runway_takeoff(anchor))
                    .find(|anchor| {
                        distance_m(
                            (anchor.lat_deg, anchor.lon_deg),
                            (physical.lat_deg, physical.lon_deg),
                        ) <= TORA_TOLERANCE_M
                    })
                    .and_then(|anchor| runway_designator(&anchor.id));
                (runway, false)
            }
        }
    } else {
        (None, false)
    };

    let can_takeoff_into_pattern = takeoff_runway
        .as_deref()
        .is_some_and(|runway| find_tdz_anchor_for_runway(anchors, runway).is_some());

    let can_reject_takeoff = physical.ground_state == GroundState::DepReady
        && matches!(
            physical.movement_mode,
            MovementMode::Lineup | MovementMode::TakeoffRoll
        );
    let is_airborne = physical.ground_state == GroundState::Flight;
    let (can_land, pattern_landing_blocked) = match physical.traffic_pattern.as_ref() {
        Some(pattern) => {
            if !is_airborne {
                (false, false)
            } else if pattern.can_accept_landing() {
                (
                    find_tdz_anchor_for_runway(anchors, &pattern.runway).is_some(),
                    false,
                )
            } else {
                (false, true)
            }
        }
        None => (is_airborne && anchors.iter().any(supports_runway_landing), false),
    };
    let can_go_around = is_airborne
        && (matches!(
            physical.runway_clearance,
            Some(RunwayClearance::Landing { .. })
        ) || physical
            .traffic_pattern
            .as_ref()
            .is_some_and(TrafficPatternState::can_accept_landing));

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

/// Builds `TrainerCommand::Takeoff` only when `aircraft` is eligible at a `TORA` anchor or
/// stopped on the runway after a stop-and-go.
#[must_use]
pub fn build_takeoff_command(
    aircraft: &AircraftState,
    anchors: &[Anchor],
) -> Option<TrainerCommand> {
    runway_eligibility(&aircraft.physical, anchors)
        .takeoff_runway
        .map(|_| TrainerCommand::Takeoff {
            aircraft_id: aircraft.aircraft_id.clone(),
        })
}

/// Builds `TrainerCommand::TriggerRejectedTakeoff` only during line-up or takeoff roll.
#[must_use]
pub fn build_reject_takeoff_command(aircraft: &AircraftState) -> Option<TrainerCommand> {
    runway_eligibility(&aircraft.physical, &[])
        .can_reject_takeoff
        .then(|| TrainerCommand::TriggerRejectedTakeoff {
            aircraft_id: aircraft.aircraft_id.clone(),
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
    if aircraft.physical.ground_state != GroundState::Flight || !supports_runway_landing(anchor) {
        return None;
    }
    if let Some(pattern) = aircraft.physical.traffic_pattern.as_ref() {
        if !pattern.can_accept_landing() {
            return None;
        }
        let anchor_runway = runway_designator(&anchor.id)?;
        if !anchor_runway.eq_ignore_ascii_case(&pattern.runway) {
            return None;
        }
    }
    Some(TrainerCommand::Land {
        aircraft_id: aircraft.aircraft_id.clone(),
        anchor_id: GroundAnchorId::new(anchor.id.as_str()),
        option,
    })
}

/// Builds `TrainerCommand::TriggerGoAround` only for an airborne aircraft on an active approach.
#[must_use]
pub fn build_go_around_command(aircraft: &AircraftState) -> Option<TrainerCommand> {
    runway_eligibility(&aircraft.physical, &[])
        .can_go_around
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
        if !runway_eligibility(&aircraft.physical, anchors).can_land {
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
        protocol::TrainerCommand,
        AnchorCapability, AnchorSpeedClass, GroundAnchorId, GroundState,
    };

    use super::{
        build_go_around_command, build_land_command, build_reject_takeoff_command,
        build_takeoff_command, runway_eligibility, LANDING_OPTIONS,
    };
    use crate::{
        core::role::{InstructorInteraction, InteractionMode},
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
            id: id.into(),
            lat_deg,
            lon_deg,
            position: [0.0, 0.0],
            speed_class: AnchorSpeedClass::Main,
            capabilities: capabilities.to_vec(),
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
                lat_deg,
                lon_deg,
                heading_deg: 360.0,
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
                vertical_speed_fpm: 0.0,
                movement_mode,
                squawk_mode: SquawkMode::Charlie,
                squawk_code: Some("4201".into()),
                stand_label: None,
                ground_state,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
                runway_clearance: None,
                traffic_pattern: None,
                airborne_targets: None,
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

        // Holding at a non-TORA taxi anchor cannot take off.
        let at_hold = aircraft(
            GroundState::TaxiOut,
            MovementMode::Holding,
            (50.326_0, 30.902_0),
        );
        assert!(runway_eligibility(&at_hold.physical, &anchors)
            .takeoff_runway
            .is_none());
        assert!(build_takeoff_command(&at_hold, &anchors).is_none());

        // Stationary at RWY-36R-TORA in TaxiOut or DepReady can take off.
        for state in [GroundState::TaxiOut, GroundState::DepReady] {
            let at_tora = aircraft(state, MovementMode::Holding, TORA_36R);
            let elig = runway_eligibility(&at_tora.physical, &anchors);
            assert_eq!(elig.takeoff_runway.as_deref(), Some("36R"));
            assert!(!elig.post_stop_and_go);
            assert!(matches!(
                build_takeoff_command(&at_tora, &anchors),
                Some(TrainerCommand::Takeoff { aircraft_id }) if aircraft_id == at_tora.aircraft_id
            ));
        }

        // Still moving onto TORA cannot take off.
        let mut rolling = aircraft(GroundState::TaxiOut, MovementMode::Taxiing, TORA_36R);
        rolling.physical.ground_speed_kt = 8.0;
        assert!(build_takeoff_command(&rolling, &anchors).is_none());

        // Stopped mid-runway (far from TORA) after StopAndGo can take off.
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
        assert!(build_takeoff_command(&post_sng, &anchors).is_some());

        // Still decelerating during StopAndGo landing roll cannot take off yet.
        post_sng.physical.movement_mode = MovementMode::LandingRoll;
        post_sng.physical.ground_speed_kt = 45.0;
        assert!(build_takeoff_command(&post_sng, &anchors).is_none());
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

        // Ground aircraft cannot land at TDZ.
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
    fn landing_pick_state_machine_rejects_non_tdz_and_dispatches_on_tdz() {
        let anchors = catalog();
        let airborne = aircraft(GroundState::Flight, MovementMode::Airborne, (50.25, 30.91));
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(airborne.aircraft_id.clone()),
            ..Default::default()
        };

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

        // Clicking a TORA anchor does not dispatch landing and keeps mode until cancelled.
        assert!(interaction
            .pick_landing_target(Some(&airborne), &anchors[1])
            .is_none());
        assert!(interaction.picking_landing());

        // Clicking a TDZ anchor dispatches and returns to Idle.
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
