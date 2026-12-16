use atc_shared::{
    aircraft::{aviation_heading, AircraftState, LandingOption, PhysicalAircraftState},
    pattern::{
        normalize_runway_designator, PatternDeparture, PatternDirection, PatternJoinMode,
        PatternLeg, PatternManeuver, TrafficPatternDefinition, TrafficPatternGeometry,
        TrafficPatternState,
    },
    protocol::TrainerCommand,
    rules::{self, Refusal},
    runway::{RunwayCatalog, RunwayDesignator},
    GroundState,
};

use crate::{
    core::{
        map::anchors::{runway_designator, supports_runway_landing},
        role::PatternJoinDraft,
    },
    sector::Anchor,
};

use super::{
    action::{ActionOffer, AircraftAction},
    context::OpsContext,
};

/// Compass headings offered alongside current heading when departing a traffic pattern (`D2`).
pub const DEPART_COMPASS_HEADINGS: [u16; 8] = [360, 45, 90, 135, 180, 225, 270, 315];

/// Ordered direct pattern join legs shared by menu and panel (`D3`).
pub const DIRECT_JOIN_LEGS: [PatternLeg; 4] = [
    PatternLeg::Upwind,
    PatternLeg::Crosswind,
    PatternLeg::Downwind,
    PatternLeg::BaseToFinal,
];

/// Unified refusal cue when a direct `BASE-TO-FINAL` join is blocked from the dead side (`D5`).
pub const DEAD_SIDE_BASE_TO_FINAL_CUE: &str =
    "Base/Final: aircraft is on the far side of the runway";

/// Available runway entry for joining or viewing a VFR traffic pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternRunwayChoice {
    pub runway: String,
    pub default_direction: PatternDirection,
    pub published: bool,
}

/// Departure offer for an aircraft inside a VFR traffic pattern (`D2`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PatternDepartKind {
    CurrentHeading(u16),
    CompassHeading(u16),
    VfrPoint(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PatternDepartOffer {
    pub kind: PatternDepartKind,
    pub offer: ActionOffer,
}

/// Feature-owned tactical maneuver and departure offers for an aircraft inside a pattern.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PatternActiveOffers {
    pub summary: String,
    pub leg: PatternLeg,
    pub maneuver: PatternManeuver,
    pub resume: Option<(&'static str, ActionOffer)>,
    pub extend_upwind: Option<ActionOffer>,
    pub extend_downwind: Option<ActionOffer>,
    pub orbit_left: ActionOffer,
    pub orbit_right: ActionOffer,
    pub departures: Vec<PatternDepartOffer>,
}

/// Direct leg join offer (`Upwind`, `Crosswind`, `Downwind`, `BaseToFinal`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DirectJoinOffer {
    pub leg: PatternLeg,
    pub offer: ActionOffer,
}

/// Feature-owned traffic pattern join offers shared by menu and panel (`D3`, `D4`, `D5`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PatternJoinOffers {
    pub choices: Vec<PatternRunwayChoice>,
    pub selected_runway: String,
    pub selected_direction: PatternDirection,
    pub via_leg: PatternLeg,
    pub direct_legs: [DirectJoinOffer; 4],
    pub overhead: ActionOffer,
    pub vfr_joins: Vec<(String, ActionOffer)>,
    pub dead_side_cue: Option<&'static str>,
}

/// Finds the `TDZ` anchor matching `runway` (case-insensitive, normalized designator).
#[must_use]
pub fn find_tdz_anchor_for_runway<'a>(anchors: &'a [Anchor], runway: &str) -> Option<&'a Anchor> {
    let target = RunwayDesignator::parse(runway)?;
    anchors.iter().find(|anchor| {
        supports_runway_landing(anchor)
            && RunwayDesignator::from_anchor_id(anchor.id()) == Some(target)
    })
}

/// Returns the published pattern direction for `runway`, falling back to left-hand.
#[must_use]
pub fn published_direction_for(
    published: &[TrafficPatternDefinition],
    runway: &str,
) -> PatternDirection {
    let Some(target) = RunwayDesignator::parse(runway) else {
        return PatternDirection::Left;
    };
    published
        .iter()
        .find(|def| RunwayDesignator::parse(&def.runway) == Some(target))
        .map_or(PatternDirection::Left, |def| def.direction)
}

/// Returns all runways at the airport that have a `TDZ` anchor and can fly a VFR traffic pattern,
/// with published patterns ordered first.
#[must_use]
pub fn available_pattern_runways(
    anchors: &[Anchor],
    published: &[TrafficPatternDefinition],
) -> Vec<PatternRunwayChoice> {
    let mut choices = Vec::new();
    for def in published {
        let Some(normalized) = normalize_runway_designator(&def.runway) else {
            continue;
        };
        if find_tdz_anchor_for_runway(anchors, &normalized).is_none()
            || choices
                .iter()
                .any(|entry: &PatternRunwayChoice| entry.runway == normalized)
        {
            continue;
        }
        choices.push(PatternRunwayChoice {
            runway: normalized,
            default_direction: def.direction,
            published: true,
        });
    }

    let mut fallback: Vec<String> = anchors
        .iter()
        .filter(|anchor| supports_runway_landing(anchor))
        .filter_map(|anchor| runway_designator(anchor.id()))
        .filter(|rwy| !choices.iter().any(|entry| entry.runway == *rwy))
        .collect();
    fallback.sort();
    fallback.dedup();
    for runway in fallback {
        choices.push(PatternRunwayChoice {
            runway,
            default_direction: PatternDirection::Left,
            published: false,
        });
    }
    choices
}

/// Selects the preferred default pattern runway for an airport/session context,
/// prioritizing published patterns on the active runway or active runway axis.
#[must_use]
pub fn preferred_pattern_runway<'a>(
    choices: &'a [PatternRunwayChoice],
    active_runway: Option<&str>,
) -> Option<&'a PatternRunwayChoice> {
    if choices.is_empty() {
        return None;
    }
    if let Some(active) = active_runway.and_then(RunwayDesignator::parse) {
        if let Some(exact_pub) = choices.iter().find(|choice| {
            choice.published && RunwayDesignator::parse(&choice.runway) == Some(active)
        }) {
            return Some(exact_pub);
        }
        if let Some(published_axis) = choices.iter().find(|choice| {
            choice.published
                && RunwayDesignator::parse(&choice.runway)
                    .is_some_and(|candidate| candidate.same_axis(active))
        }) {
            return Some(published_axis);
        }
        if let Some(exact) = choices
            .iter()
            .find(|choice| RunwayDesignator::parse(&choice.runway) == Some(active))
        {
            return Some(exact);
        }
        if let Some(same_axis) = choices.iter().find(|choice| {
            RunwayDesignator::parse(&choice.runway)
                .is_some_and(|candidate| candidate.same_axis(active))
        }) {
            return Some(same_axis);
        }
    }
    choices.first()
}

/// Short leg token for compact headers and badges (`UPW`, `XWD`, `DWD`, `B-F`).
#[must_use]
pub const fn pattern_leg_compact_code(leg: PatternLeg) -> &'static str {
    match leg {
        PatternLeg::Upwind => "UPW",
        PatternLeg::Crosswind => "XWD",
        PatternLeg::Downwind => "DWD",
        PatternLeg::BaseToFinal => "B-F",
    }
}

/// Concise label for the active maneuver override on a traffic pattern aircraft.
#[must_use]
pub const fn pattern_maneuver_badge(maneuver: PatternManeuver) -> Option<&'static str> {
    match maneuver {
        PatternManeuver::Normal => None,
        PatternManeuver::ExtendedUpwind => Some("EXT UPW"),
        PatternManeuver::ExtendedDownwind => Some("EXT DWD"),
        PatternManeuver::OrbitLeft => Some("ORBIT L"),
        PatternManeuver::OrbitRight => Some("ORBIT R"),
    }
}

/// Contextual label for `TrainerCommand::ResumePattern`.
#[must_use]
pub const fn resume_action_label(maneuver: PatternManeuver) -> Option<&'static str> {
    match maneuver {
        PatternManeuver::Normal => None,
        PatternManeuver::ExtendedUpwind => Some("Turn Xwind"),
        PatternManeuver::ExtendedDownwind => Some("Turn Base"),
        PatternManeuver::OrbitLeft | PatternManeuver::OrbitRight => Some("Resume"),
    }
}

/// Compact summary of the aircraft's current traffic pattern runway and entry state
/// (omits the leg/maneuver badge rendered alongside it so it never repeats or truncates).
#[must_use]
pub fn pattern_state_summary(pattern: &TrafficPatternState) -> String {
    let dir = pattern.direction.short_label();
    if let Some(point) = pattern.joining_via.as_deref() {
        return format!("{} ({dir}) · VIA {point}", pattern.runway);
    }
    if pattern.overhead_joining {
        return format!("{} ({dir}) · OVERHEAD", pattern.runway);
    }
    format!("RWY {} ({dir})", pattern.runway)
}

/// Short leg label for compact buttons.
#[must_use]
pub const fn pattern_leg_short_label(leg: PatternLeg) -> &'static str {
    match leg {
        PatternLeg::Upwind => "Upwind",
        PatternLeg::Crosswind => "Crosswind",
        PatternLeg::Downwind => "Downwind",
        PatternLeg::BaseToFinal => "Base/Final",
    }
}

/// Eligibility summary for tactical VFR pattern commands on an aircraft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PatternManeuverEligibility {
    pub can_extend_upwind: bool,
    pub can_extend_downwind: bool,
    pub can_orbit_left: bool,
    pub can_orbit_right: bool,
    pub can_resume: bool,
    pub can_depart: bool,
    pub can_land_in_pattern: bool,
}

#[must_use]
pub fn pattern_maneuver_eligibility(
    physical: &PhysicalAircraftState,
    anchors: &[Anchor],
) -> PatternManeuverEligibility {
    if physical.traffic_pattern.is_none() {
        return PatternManeuverEligibility::default();
    }
    let airborne = physical.ground_state == GroundState::Flight;
    let runways = RunwayCatalog::from_anchors(anchors.iter().map(|anchor| &anchor.ground));
    PatternManeuverEligibility {
        can_extend_upwind: rules::extend_pattern(physical, PatternLeg::Upwind).is_ok(),
        can_extend_downwind: rules::extend_pattern(physical, PatternLeg::Downwind).is_ok(),
        can_orbit_left: rules::orbit_in_pattern(physical, PatternDirection::Left).is_ok(),
        can_orbit_right: rules::orbit_in_pattern(physical, PatternDirection::Right).is_ok(),
        can_resume: rules::resume_pattern(physical).is_ok(),
        can_depart: airborne,
        can_land_in_pattern: rules::can_land_any(physical, &runways).is_ok(),
    }
}

/// Computes feature-owned active traffic pattern offers shared by menu and panel (`D2`).
#[must_use]
pub(crate) fn active_offers(ctx: &OpsContext<'_>) -> Option<PatternActiveOffers> {
    let physical = &ctx.aircraft.physical;
    if physical.ground_state != GroundState::Flight {
        return None;
    }
    let pattern = physical.traffic_pattern.as_ref()?;
    let elig = pattern_maneuver_eligibility(physical, ctx.anchors);

    let resume = resume_action_label(pattern.maneuver).map(|label| {
        (
            label,
            ActionOffer {
                action: AircraftAction::ResumePattern,
                enabled: elig.can_resume,
                reason: None,
            },
        )
    });
    let extend_upwind = elig
        .can_extend_upwind
        .then_some(ActionOffer::enabled(AircraftAction::ExtendUpwind));
    let extend_downwind = elig
        .can_extend_downwind
        .then_some(ActionOffer::enabled(AircraftAction::ExtendDownwind));
    let orbit_left = if elig.can_orbit_left {
        ActionOffer::enabled(AircraftAction::OrbitPattern(PatternDirection::Left))
    } else {
        ActionOffer::disabled(
            AircraftAction::OrbitPattern(PatternDirection::Left),
            "Active",
        )
    };
    let orbit_right = if elig.can_orbit_right {
        ActionOffer::enabled(AircraftAction::OrbitPattern(PatternDirection::Right))
    } else {
        ActionOffer::disabled(
            AircraftAction::OrbitPattern(PatternDirection::Right),
            "Active",
        )
    };

    let current_hdg = aviation_heading(f64::from(physical.heading_deg));
    let mut departures =
        Vec::with_capacity(1 + DEPART_COMPASS_HEADINGS.len() + ctx.vfr_points.len());
    let depart_hdg = |heading_deg: u16| {
        let dep = PatternDeparture::Heading {
            heading_deg: f32::from(heading_deg),
        };
        ActionOffer {
            enabled: rules::depart_pattern(physical, &dep).is_ok(),
            action: AircraftAction::DepartPattern(dep),
            reason: None,
        }
    };
    departures.push(PatternDepartOffer {
        kind: PatternDepartKind::CurrentHeading(current_hdg),
        offer: depart_hdg(current_hdg),
    });
    for heading in DEPART_COMPASS_HEADINGS {
        departures.push(PatternDepartOffer {
            kind: PatternDepartKind::CompassHeading(heading),
            offer: depart_hdg(heading),
        });
    }
    for vfr in ctx.vfr_points {
        let dep = PatternDeparture::ViaVfrPoint {
            point_name: vfr.name.clone(),
        };
        departures.push(PatternDepartOffer {
            kind: PatternDepartKind::VfrPoint(vfr.name.clone()),
            offer: ActionOffer {
                enabled: rules::depart_pattern(physical, &dep).is_ok(),
                action: AircraftAction::DepartPattern(dep),
                reason: None,
            },
        });
    }

    Some(PatternActiveOffers {
        summary: pattern_state_summary(pattern),
        leg: pattern.leg,
        maneuver: pattern.maneuver,
        resume,
        extend_upwind,
        extend_downwind,
        orbit_left,
        orbit_right,
        departures,
    })
}

/// Computes feature-owned pattern join offers shared by menu and panel (`D3`, `D4`, `D5`).
#[must_use]
pub(crate) fn join_offers(
    ctx: &OpsContext<'_>,
    draft: &PatternJoinDraft,
) -> Option<PatternJoinOffers> {
    let aircraft = ctx.aircraft;
    if aircraft.physical.ground_state != GroundState::Flight
        || aircraft.physical.traffic_pattern.is_some()
        || !aircraft.can_fly_traffic_pattern()
    {
        return None;
    }

    let choices = available_pattern_runways(ctx.anchors, ctx.published_patterns);
    let default_choice = preferred_pattern_runway(&choices, ctx.active_runway)?;
    let selected_choice = draft
        .runway
        .as_deref()
        .and_then(|rwy| choices.iter().find(|c| c.runway.eq_ignore_ascii_case(rwy)))
        .unwrap_or(default_choice);
    let selected_direction = draft.direction.unwrap_or(selected_choice.default_direction);
    let selected_runway = selected_choice.runway.clone();
    let via_leg = draft.via_leg.unwrap_or(PatternLeg::Downwind);

    let runways = ctx.runway_catalog();
    let geometry = TrafficPatternGeometry::resolve_from_catalog(
        &runways,
        ctx.published_patterns,
        &selected_runway,
        Some(selected_direction),
    )?;

    let mut dead_side_cue = None;
    let direct_legs = DIRECT_JOIN_LEGS.map(|leg| {
        let join = PatternJoinMode::Direct { leg };
        let result = rules::join_pattern(aircraft, &join, &geometry);
        let action = AircraftAction::JoinTrafficPattern {
            runway: selected_runway.clone(),
            direction: Some(selected_direction),
            join,
        };
        let offer = match result {
            Ok(()) => ActionOffer::enabled(action),
            Err(Refusal::BaseToFinalDeadSide) => {
                dead_side_cue = Some(DEAD_SIDE_BASE_TO_FINAL_CUE);
                ActionOffer::disabled(action, DEAD_SIDE_BASE_TO_FINAL_CUE)
            }
            Err(_) => ActionOffer::disabled(action, "Unavailable"),
        };
        DirectJoinOffer { leg, offer }
    });

    let overhead_join = PatternJoinMode::Overhead;
    let overhead = ActionOffer {
        enabled: rules::join_pattern(aircraft, &overhead_join, &geometry).is_ok(),
        action: AircraftAction::JoinTrafficPattern {
            runway: selected_runway.clone(),
            direction: Some(selected_direction),
            join: overhead_join,
        },
        reason: None,
    };

    let vfr_joins = ctx
        .vfr_points
        .iter()
        .map(|vfr| {
            let join = PatternJoinMode::ViaVfrPoint {
                point_name: vfr.name.clone(),
                target_leg: via_leg,
            };
            let offer = ActionOffer {
                enabled: rules::join_pattern(aircraft, &join, &geometry).is_ok(),
                action: AircraftAction::JoinTrafficPattern {
                    runway: selected_runway.clone(),
                    direction: Some(selected_direction),
                    join,
                },
                reason: None,
            };
            (vfr.name.clone(), offer)
        })
        .collect();

    Some(PatternJoinOffers {
        choices,
        selected_runway,
        selected_direction,
        via_leg,
        direct_legs,
        overhead,
        vfr_joins,
        dead_side_cue,
    })
}

/// Builds `TrainerCommand::TakeoffIntoPattern` when the aircraft is ready at a `TORA` anchor
/// (or stopped after a stop-and-go) on a runway with a `TDZ` anchor.
#[must_use]
pub fn build_takeoff_into_pattern_command(
    ctx: &OpsContext<'_>,
    direction: Option<PatternDirection>,
) -> Option<TrainerCommand> {
    let runways = ctx.runway_catalog();
    rules::takeoff_into_pattern(ctx.aircraft, &runways).ok()?;
    Some(TrainerCommand::TakeoffIntoPattern {
        aircraft_id: ctx.aircraft.aircraft_id.clone(),
        direction,
    })
}

/// Builds `TrainerCommand::JoinTrafficPattern` for an airborne aircraft targeting a runway with a
/// valid `TDZ` anchor, enforcing dead-side rejection for direct `BASE-TO-FINAL` joins.
#[must_use]
pub fn build_join_pattern_command(
    ctx: &OpsContext<'_>,
    runway: &str,
    direction: Option<PatternDirection>,
    join: PatternJoinMode,
) -> Option<TrainerCommand> {
    let runways = ctx.runway_catalog();
    let geometry = TrafficPatternGeometry::resolve_from_catalog(
        &runways,
        ctx.published_patterns,
        runway,
        direction,
    )?;
    rules::join_pattern(ctx.aircraft, &join, &geometry).ok()?;
    Some(TrainerCommand::JoinTrafficPattern {
        aircraft_id: ctx.aircraft.aircraft_id.clone(),
        runway: geometry.runway,
        direction,
        join,
    })
}

/// Builds `TrainerCommand::ExtendUpwind` only on `UPWIND` in normal sequencing.
#[must_use]
pub fn build_extend_upwind_command(aircraft: &AircraftState) -> Option<TrainerCommand> {
    rules::extend_pattern(&aircraft.physical, PatternLeg::Upwind)
        .is_ok()
        .then(|| TrainerCommand::ExtendUpwind {
            aircraft_id: aircraft.aircraft_id.clone(),
        })
}

/// Builds `TrainerCommand::ExtendDownwind` only on `DOWNWIND` in normal sequencing.
#[must_use]
pub fn build_extend_downwind_command(aircraft: &AircraftState) -> Option<TrainerCommand> {
    rules::extend_pattern(&aircraft.physical, PatternLeg::Downwind)
        .is_ok()
        .then(|| TrainerCommand::ExtendDownwind {
            aircraft_id: aircraft.aircraft_id.clone(),
        })
}

/// Builds `TrainerCommand::OrbitPattern` for an airborne aircraft, inside or outside a pattern.
#[must_use]
pub fn build_orbit_pattern_command(
    aircraft: &AircraftState,
    direction: PatternDirection,
) -> Option<TrainerCommand> {
    rules::orbit_pattern(aircraft, direction)
        .is_ok()
        .then(|| TrainerCommand::OrbitPattern {
            aircraft_id: aircraft.aircraft_id.clone(),
            direction,
        })
}

/// Builds `TrainerCommand::ResumePattern` when an orbit or leg extension is active.
#[must_use]
pub fn build_resume_pattern_command(aircraft: &AircraftState) -> Option<TrainerCommand> {
    rules::resume_pattern(&aircraft.physical)
        .is_ok()
        .then(|| TrainerCommand::ResumePattern {
            aircraft_id: aircraft.aircraft_id.clone(),
        })
}

/// Builds `TrainerCommand::DepartTrafficPattern` for an airborne aircraft in a traffic pattern.
#[must_use]
pub fn build_depart_pattern_command(
    aircraft: &AircraftState,
    departure: PatternDeparture,
) -> Option<TrainerCommand> {
    rules::depart_pattern(&aircraft.physical, &departure).ok()?;
    let normalized = match departure {
        PatternDeparture::Heading { heading_deg } => PatternDeparture::Heading {
            heading_deg: heading_deg.rem_euclid(360.0),
        },
        PatternDeparture::ViaVfrPoint { point_name } => PatternDeparture::ViaVfrPoint {
            point_name: point_name.trim().to_owned(),
        },
    };
    Some(TrainerCommand::DepartTrafficPattern {
        aircraft_id: aircraft.aircraft_id.clone(),
        departure: normalized,
    })
}

/// Builds a direct `TrainerCommand::Land` for an aircraft in a traffic pattern on `BASE-TO-FINAL`,
/// targeting the pattern runway's `TDZ` anchor.
#[must_use]
pub fn build_pattern_land_command(
    ctx: &OpsContext<'_>,
    option: LandingOption,
) -> Option<TrainerCommand> {
    let pat = ctx.aircraft.physical.traffic_pattern.as_ref()?;
    let tdz = find_tdz_anchor_for_runway(ctx.anchors, &pat.runway)?;
    rules::land(&ctx.aircraft.physical, &tdz.ground).ok()?;
    Some(TrainerCommand::Land {
        aircraft_id: ctx.aircraft.aircraft_id.clone(),
        anchor_id: tdz.ground.id.clone(),
        option,
    })
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LandingOption, MovementMode,
            PhysicalAircraftState, SquawkMode, StudentAircraftState, WakeTurbulenceCategory,
        },
        ids::{AircraftId, PositionId, SectorId, SessionId, StudentToken},
        pattern::{
            PatternDeparture, PatternDirection, PatternJoinMode, PatternLeg, PatternManeuver,
            TrafficPatternDefinition, TrafficPatternState, VfrReportingPoint,
            DEFAULT_BASE_EXTENSION_NM, DEFAULT_DOWNWIND_OFFSET_NM, DEFAULT_UPWIND_EXTENSION_NM,
        },
        protocol::{JoinStudentResponse, TrainerCommand},
        role::StudentPositionType,
        AnchorCapability, AnchorSpeedClass, GroundAnchorId, GroundState,
    };
    use gpui::{point, px, size, Bounds};

    use super::*;
    use crate::{
        core::{
            instructor::{
                action::AircraftAction,
                context::OpsContext,
                menu::{context_menu_props, ContextMenuOutcome, MenuAction},
                panel::{control_panel_props, ControlPanelAction, PatternControlBody},
                runway::{build_land_command, runway_eligibility},
            },
            map::{
                pattern_overlay::build_pattern_overlay,
                traffic::{build_render_items, NO_LANDING_CLEARANCE_SUFFIX},
            },
            role::{
                ClientRole, InstructorInteraction, InstructorRoleState, OpenMenu, PatternJoinDraft,
                StudentRoleState,
            },
            visibility::AircraftVisibilityPolicy,
        },
        sector::{Airport, Anchor},
    };

    const TORA_36L: (f64, f64) = (50.321_247_5, 30.879_337_5);
    const TDZ_36L: (f64, f64) = (50.324_584_2, 30.879_592_4);
    const TDZ_18R: (f64, f64) = (50.348_259_5, 30.881_309_3);
    const TORA_18R: (f64, f64) = (50.351_713_9, 30.881_580_6);
    const TDZ_36R: (f64, f64) = (50.328_552_2, 30.904_116_8);

    fn anchor(id: &str, (lat_deg, lon_deg): (f64, f64), caps: &[AnchorCapability]) -> Anchor {
        Anchor {
            ground: atc_shared::GroundAnchor {
                id: id.into(),
                lat_deg,
                lon_deg,
                speed_class: AnchorSpeedClass::Main,
                capabilities: caps.to_vec(),
            },
            position: [0.0, 0.0],
        }
    }

    fn ukbb_anchors() -> Vec<Anchor> {
        use AnchorCapability::{Taxi, Tdz, Tora};
        vec![
            anchor("RWY-36L-TORA", TORA_36L, &[Taxi, Tora]),
            anchor("RWY-36L-TDZ", TDZ_36L, &[Tdz]),
            anchor("RWY-18R-TDZ", TDZ_18R, &[Tdz]),
            anchor("RWY-18R-TORA", TORA_18R, &[Taxi, Tora]),
            anchor("RWY-36R-TDZ", TDZ_36R, &[Tdz]),
        ]
    }

    fn ukbb_published() -> Vec<TrafficPatternDefinition> {
        vec![
            TrafficPatternDefinition {
                runway: "36L".into(),
                direction: PatternDirection::Left,
                pattern_altitude_ft: 1_500.0,
                downwind_offset_nm: DEFAULT_DOWNWIND_OFFSET_NM,
                upwind_extension_nm: DEFAULT_UPWIND_EXTENSION_NM,
                base_extension_nm: DEFAULT_BASE_EXTENSION_NM,
            },
            TrafficPatternDefinition {
                runway: "18R".into(),
                direction: PatternDirection::Right,
                pattern_altitude_ft: 1_500.0,
                downwind_offset_nm: DEFAULT_DOWNWIND_OFFSET_NM,
                upwind_extension_nm: DEFAULT_UPWIND_EXTENSION_NM,
                base_extension_nm: DEFAULT_BASE_EXTENSION_NM,
            },
        ]
    }

    fn ukbb_vfr_points() -> Vec<VfrReportingPoint> {
        vec![VfrReportingPoint {
            name: "BRAVO".into(),
            lat_deg: 50.33,
            lon_deg: 30.80,
            altitude_ft: Some(1500),
        }]
    }

    fn test_airport() -> (tempfile::TempDir, Airport) {
        let dir = tempfile::tempdir().unwrap();
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(dir.path().join("TEST.isc"), "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.321;30.879;50.352;30.882;RUNWAY;\n",
        )
        .unwrap();
        let mut sector = crate::sector::load(&dir.path().join("TEST.isc")).unwrap();
        let mut airport = sector.airports.remove(0);
        airport.set_anchors(ukbb_anchors());
        airport.traffic_patterns = ukbb_published();
        (dir, airport)
    }

    fn test_aircraft(
        ground_state: GroundState,
        movement_mode: MovementMode,
        (lat_deg, lon_deg): (f64, f64),
        traffic_pattern: Option<TrafficPatternState>,
    ) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new("ac_vfr"),
            origin: AircraftOrigin::Scenario,
            callsign: "URVFR".into(),
            aircraft_type: "C172".into(),
            wake_turbulence: WakeTurbulenceCategory::Light,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Vfr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "UKBB".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(1_000),
                route: String::new(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                altitude_ft: if ground_state == GroundState::Flight {
                    1_000.0
                } else {
                    0.0
                },
                ground_speed_kt: if ground_state == GroundState::Flight {
                    85.0
                } else {
                    0.0
                },
                air_speed_kt: (ground_state == GroundState::Flight).then_some(85.0),
                movement_mode,
                squawk_mode: SquawkMode::Charlie,
                squawk_code: Some("7000".into()),
                ground_state,
                traffic_pattern,
                ..PhysicalAircraftState::parked_at(lat_deg, lon_deg, 183.0)
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    fn pattern_state(leg: PatternLeg, maneuver: PatternManeuver) -> TrafficPatternState {
        TrafficPatternState {
            runway: "36L".into(),
            direction: PatternDirection::Left,
            leg,
            maneuver,
            joining_via: None,
            overhead_joining: false,
        }
    }

    #[test]
    fn command_builders_enforce_pattern_leg_and_base_to_final_landing_gates() {
        let anchors = ukbb_anchors();

        let at_tora = test_aircraft(GroundState::DepReady, MovementMode::Holding, TORA_36L, None);
        assert!(matches!(
            build_takeoff_into_pattern_command(&OpsContext::new(&at_tora, &anchors), None),
            Some(TrainerCommand::TakeoffIntoPattern {
                direction: None,
                ..
            })
        ));

        let airborne = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.29, 30.88),
            None,
        );
        assert!(matches!(
            build_join_pattern_command(
                &OpsContext::new(&airborne, &anchors),
                "36l",
                Some(PatternDirection::Left),
                PatternJoinMode::ViaVfrPoint {
                    point_name: "BRAVO".into(),
                    target_leg: PatternLeg::Downwind,
                },
            ),
            Some(TrainerCommand::JoinTrafficPattern { runway, .. }) if runway == "36L"
        ));
        assert!(build_join_pattern_command(
            &OpsContext::new(&at_tora, &anchors),
            "36L",
            None,
            PatternJoinMode::Overhead
        )
        .is_none());

        let upwind = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.35, 30.88),
            Some(pattern_state(PatternLeg::Upwind, PatternManeuver::Normal)),
        );
        assert!(build_extend_upwind_command(&upwind).is_some());
        assert!(build_extend_downwind_command(&upwind).is_none());
        assert!(build_orbit_pattern_command(&upwind, PatternDirection::Left).is_some());
        assert!(build_resume_pattern_command(&upwind).is_none());
        assert!(build_pattern_land_command(
            &OpsContext::new(&upwind, &anchors),
            LandingOption::FullStop
        )
        .is_none());
        assert!(build_land_command(&upwind, &anchors[1], LandingOption::FullStop).is_none());
        assert!(runway_eligibility(&upwind.physical, &anchors).pattern_landing_blocked);

        let downwind = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.33, 30.85),
            Some(pattern_state(PatternLeg::Downwind, PatternManeuver::Normal)),
        );
        assert!(build_extend_upwind_command(&downwind).is_none());
        assert!(build_extend_downwind_command(&downwind).is_some());
        assert!(build_pattern_land_command(
            &OpsContext::new(&downwind, &anchors),
            LandingOption::TouchAndGo
        )
        .is_none());

        let orbiting = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.33, 30.85),
            Some(pattern_state(
                PatternLeg::Downwind,
                PatternManeuver::OrbitLeft,
            )),
        );
        assert!(build_orbit_pattern_command(&orbiting, PatternDirection::Left).is_none());
        assert!(build_orbit_pattern_command(&orbiting, PatternDirection::Right).is_some());
        assert!(build_resume_pattern_command(&orbiting).is_some());
        assert_eq!(
            resume_action_label(PatternManeuver::OrbitLeft),
            Some("Resume")
        );
        assert_eq!(
            resume_action_label(PatternManeuver::ExtendedDownwind),
            Some("Turn Base")
        );
        assert_eq!(
            resume_action_label(PatternManeuver::ExtendedUpwind),
            Some("Turn Xwind")
        );

        let base_final = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.31, 30.87),
            Some(pattern_state(
                PatternLeg::BaseToFinal,
                PatternManeuver::Normal,
            )),
        );
        assert!(runway_eligibility(&base_final.physical, &anchors).can_land);
        assert!(runway_eligibility(&base_final.physical, &anchors).can_go_around);
        assert!(matches!(
            build_pattern_land_command(
                &OpsContext::new(&base_final, &anchors),
                LandingOption::TouchAndGo
            ),
            Some(TrainerCommand::Land {
                anchor_id,
                option: LandingOption::TouchAndGo,
                ..
            }) if anchor_id == GroundAnchorId::new("RWY-36L-TDZ")
        ));
        assert!(build_land_command(&base_final, &anchors[4], LandingOption::FullStop).is_none());
        assert!(matches!(
            build_depart_pattern_command(
                &base_final,
                PatternDeparture::ViaVfrPoint {
                    point_name: " BRAVO ".into()
                }
            ),
            Some(TrainerCommand::DepartTrafficPattern {
                departure: PatternDeparture::ViaVfrPoint { point_name },
                ..
            }) if point_name == "BRAVO"
        ));
    }

    #[test]
    fn circuit_overlay_projects_active_leg_and_cues_only_for_instructors() {
        let (_dir, airport) = test_airport();

        let student_overlays = build_pattern_overlay(&airport, None, Some("36R"), None);
        assert_eq!(student_overlays.len(), 1);
        let chart = &student_overlays[0];
        let tdz_36l =
            find_tdz_anchor_for_runway(airport.anchors.as_deref().unwrap(), "36L").unwrap();
        let expected_tdz = airport.project_geo(tdz_36l.ground.lat_deg, tdz_36l.ground.lon_deg);
        assert!((chart.final_end[0] - expected_tdz[0]).abs() < 1.0);
        assert!((chart.final_end[1] - expected_tdz[1]).abs() < 1.0);
        assert!(chart.segments[2].start[0] < chart.final_end[0]);
        assert!(chart.segments.iter().all(|seg| !seg.active));
        assert!(!chart.final_active);
        assert!(chart.extension_cue.is_none());
        assert!(chart.orbit_cue.is_none());

        let ext_dw = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.33, 30.85),
            Some(pattern_state(
                PatternLeg::Downwind,
                PatternManeuver::ExtendedDownwind,
            )),
        );
        let inst_overlays = build_pattern_overlay(&airport, None, Some("36R"), Some(&ext_dw));
        assert_eq!(inst_overlays.len(), 1);
        let active = &inst_overlays[0];
        assert!(active.segments[2].active);
        assert!(!active.segments[0].active);
        assert!(!active.final_active);
        assert!(active.extension_cue.is_some());
        assert!(active.orbit_cue.is_none());

        let orbit_bf = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.31, 30.87),
            Some(pattern_state(
                PatternLeg::BaseToFinal,
                PatternManeuver::OrbitRight,
            )),
        );
        let orbit_overlays = build_pattern_overlay(&airport, None, Some("36R"), Some(&orbit_bf));
        let orbit = &orbit_overlays[0];
        assert!(orbit.segments[3].active);
        assert!(orbit.final_active);
        assert_eq!(
            orbit.orbit_cue.as_ref().map(|cue| cue.direction),
            Some(PatternDirection::Right)
        );
    }

    #[test]
    fn instructor_menu_and_control_panel_gate_pattern_controls_and_hide_from_students() {
        let anchors = ukbb_anchors();
        let published = ukbb_published();
        let vfr_points = ukbb_vfr_points();
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0)));

        let at_tora = test_aircraft(GroundState::DepReady, MovementMode::Holding, TORA_36L, None);
        let tora_ctx = OpsContext {
            published_patterns: &published,
            vfr_points: &vfr_points,
            active_runway: Some("36R"),
            in_session: true,
            ..OpsContext::new(&at_tora, &anchors)
        };
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(at_tora.aircraft_id.clone()),
            menu: Some(OpenMenu::new(point(px(200.0), px(200.0)))),
            ..Default::default()
        };
        let tora_menu = context_menu_props(&interaction, &tora_ctx, map).unwrap();
        let expected_action =
            MenuAction::Run(AircraftAction::TakeoffIntoPattern { direction: None });
        assert!(tora_menu
            .rows
            .iter()
            .any(|row| row.action.as_ref() == Some(&expected_action)));
        assert!(matches!(
            interaction.choose_menu_action(expected_action, Some(&tora_ctx)),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::TakeoffIntoPattern { .. })
        ));

        let downwind = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.33, 30.85),
            Some(pattern_state(PatternLeg::Downwind, PatternManeuver::Normal)),
        );
        let dw_ctx = OpsContext {
            published_patterns: &published,
            vfr_points: &vfr_points,
            active_runway: Some("36R"),
            in_session: true,
            ..OpsContext::new(&downwind, &anchors)
        };
        let instructor_role = ClientRole::Instructor(Box::new(InstructorRoleState {
            interaction: InstructorInteraction {
                selected_aircraft: Some(downwind.aircraft_id.clone()),
                ..Default::default()
            },
            ..Default::default()
        }));
        let panel = control_panel_props(&instructor_role, Some(&dw_ctx), map).unwrap();
        let runway = panel.runway.unwrap();
        assert!(runway.buttons.iter().all(|btn| !btn.enabled));
        assert_eq!(runway.cue, Some("Land on BASE-TO-FINAL only"));
        let pat = panel.traffic_pattern.unwrap();
        let PatternControlBody::Active { maneuvers, .. } = pat.body else {
            panic!("expected active pattern body");
        };
        assert!(maneuvers
            .iter()
            .any(|btn| btn.action == ControlPanelAction::Run(AircraftAction::ExtendDownwind)));
        assert!(matches!(
            AircraftAction::ExtendDownwind.command(&dw_ctx),
            Some(TrainerCommand::ExtendDownwind { .. })
        ));

        let student_role = ClientRole::Student(StudentRoleState::Admitted {
            address: "127.0.0.1:4000".into(),
            admission: Box::new(JoinStudentResponse {
                student_token: StudentToken::new("tok"),
                session_id: SessionId::new("sess"),
                position_id: PositionId::new("pos"),
                position_type: StudentPositionType::Twr,
                sector_id: SectorId::new("UKBU"),
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
            }),
            interaction: Box::default(),
        });
        assert!(control_panel_props(&student_role, Some(&dw_ctx), map).is_none());
    }

    #[test]
    fn panel_gates_joins_lists_every_vfr_point_and_warns_about_a_missing_landing_clearance() {
        const RUNWAY: &str = "36L";
        let anchors = ukbb_anchors();
        let published = ukbb_published();
        let vfr_points: Vec<_> = (0..7)
            .map(|index| VfrReportingPoint {
                name: format!("P{index}"),
                lat_deg: 50.33,
                lon_deg: 30.80,
                altitude_ft: None,
            })
            .collect();
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0)));
        let panel = |aircraft: &AircraftState, via_leg: Option<PatternLeg>| {
            let role = ClientRole::Instructor(Box::new(InstructorRoleState {
                interaction: InstructorInteraction {
                    selected_aircraft: Some(aircraft.aircraft_id.clone()),
                    pattern_join: PatternJoinDraft {
                        via_leg,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            }));
            let ctx = OpsContext {
                published_patterns: &published,
                vfr_points: &vfr_points,
                active_runway: Some(RUNWAY),
                ..OpsContext::new(aircraft, &anchors)
            };
            control_panel_props(&role, Some(&ctx), map).unwrap()
        };

        let dead_side = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.33, 30.92),
            None,
        );
        let PatternControlBody::Join {
            leg_buttons,
            cue,
            vfr_buttons,
            ..
        } = panel(&dead_side, Some(PatternLeg::Crosswind))
            .traffic_pattern
            .unwrap()
            .body
        else {
            panic!("expected join body");
        };
        assert!(cue.is_some());
        let disabled: Vec<_> = leg_buttons.iter().filter(|b| !b.enabled).collect();
        assert!(matches!(
            disabled.as_slice(),
            [b] if b.label.as_ref() == pattern_leg_short_label(PatternLeg::BaseToFinal)
        ));
        assert_eq!(vfr_buttons.len(), 7);
        assert!(matches!(
            &vfr_buttons[6].action,
            ControlPanelAction::Run(AircraftAction::JoinTrafficPattern {
                join: PatternJoinMode::ViaVfrPoint {
                    target_leg: PatternLeg::Crosswind,
                    ..
                },
                ..
            })
        ));

        let mut jet = dead_side.clone();
        jet.aircraft_type = "B738".into();
        jet.wake_turbulence = WakeTurbulenceCategory::Medium;
        let mut ifr = dead_side;
        ifr.flight_plan.flight_rules = FlightRuleType::Ifr;
        for aircraft in [&jet, &ifr] {
            assert!(panel(aircraft, None).traffic_pattern.is_none());
            assert!(build_join_pattern_command(
                &OpsContext::new(aircraft, &anchors),
                RUNWAY,
                None,
                PatternJoinMode::Overhead
            )
            .is_none());
        }

        let base = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.31, 30.87),
            Some(pattern_state(
                PatternLeg::BaseToFinal,
                PatternManeuver::Normal,
            )),
        );
        let props = panel(&base, None);
        assert!(props
            .runway
            .unwrap()
            .cue
            .unwrap()
            .contains("NO LANDING CLEARANCE"));
        let pattern = props.traffic_pattern.unwrap();
        assert_eq!(pattern.header.as_ref(), "PATTERN · 1000 FT AGL");
        let PatternControlBody::Active { depart_buttons, .. } = pattern.body else {
            panic!("expected active pattern body");
        };
        for wanted in [
            ControlPanelAction::Run(AircraftAction::DepartPattern(PatternDeparture::Heading {
                heading_deg: 270.0,
            })),
            ControlPanelAction::Run(AircraftAction::DepartPattern(
                PatternDeparture::ViaVfrPoint {
                    point_name: "P6".into(),
                },
            )),
        ] {
            assert!(
                depart_buttons.iter().any(|b| b.action == wanted),
                "{wanted:?}"
            );
        }

        let (_dir, airport) = test_airport();
        let traffic = [base];
        for (visibility, warned) in [
            (AircraftVisibilityPolicy::All, true),
            (
                AircraftVisibilityPolicy::Tower {
                    aerodrome_lon_lat: None,
                },
                false,
            ),
        ] {
            let item = build_render_items(None, &airport, &traffic, visibility)
                .next()
                .unwrap();
            let label = item.label(false, 5_000);
            assert_eq!(
                label.rows[1].text.ends_with(NO_LANDING_CLEARANCE_SUFFIX),
                warned
            );
        }
    }

    #[test]
    fn build_join_pattern_command_rejects_dead_side_base_to_final() {
        let anchors = ukbb_anchors();
        let dead_side = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.32, 30.92),
            None,
        );
        assert!(build_join_pattern_command(
            &OpsContext::new(&dead_side, &anchors),
            "36L",
            Some(PatternDirection::Left),
            PatternJoinMode::Direct {
                leg: PatternLeg::BaseToFinal,
            },
        )
        .is_none());
        assert!(build_join_pattern_command(
            &OpsContext::new(&dead_side, &anchors),
            "36L",
            Some(PatternDirection::Left),
            PatternJoinMode::Direct {
                leg: PatternLeg::Downwind,
            },
        )
        .is_some());
    }
}
