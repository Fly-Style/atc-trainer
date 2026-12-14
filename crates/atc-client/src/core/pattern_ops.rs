use atc_shared::{
    aircraft::{AircraftState, LandingOption, PhysicalAircraftState},
    pattern::{
        normalize_runway_designator, PatternDeparture, PatternDirection, PatternJoinMode,
        PatternLeg, PatternManeuver, TrafficPatternDefinition, TrafficPatternGeometry,
        TrafficPatternState, VfrReportingPoint,
    },
    protocol::TrainerCommand,
    GroundAnchor, GroundAnchorId, GroundState,
};

use crate::sector::{Airport, Anchor};

use super::{
    anchors::{runway_designator, supports_runway_landing, supports_runway_takeoff},
    runway_ops::runway_eligibility,
    vectoring::is_vectorable,
};

const EXTENSION_CUE_M: f64 = 1_852.0;
const ORBIT_CUE_RADIUS_M: f64 = 380.0;

/// Borrowed airport/session metadata used by VFR traffic pattern menus and control panels.
#[derive(Debug, Clone, Copy, Default)]
pub struct PatternContext<'a> {
    pub published: &'a [TrafficPatternDefinition],
    pub vfr_points: &'a [VfrReportingPoint],
    pub active_runway: Option<&'a str>,
}

/// Available runway entry for joining or viewing a VFR traffic pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternRunwayChoice {
    pub runway: String,
    pub default_direction: PatternDirection,
    pub published: bool,
}

/// Pure, projected map-space segment for one leg of a traffic pattern circuit.
#[derive(Debug, Clone, PartialEq)]
pub struct PatternLegSegment {
    pub leg: PatternLeg,
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub active: bool,
}

/// Optional dashed extension cue shown to instructors when an aircraft is extending upwind/downwind.
#[derive(Debug, Clone, PartialEq)]
pub struct PatternExtensionCue {
    pub start: [f64; 2],
    pub end: [f64; 2],
}

/// Optional orbit ring cue shown to instructors when an aircraft is orbiting in the pattern.
#[derive(Debug, Clone, PartialEq)]
pub struct PatternOrbitCue {
    pub center: [f64; 2],
    pub radius_m: f64,
    pub direction: PatternDirection,
}

/// Read-only 2D circuit geometry projected into the viewed airport's local metre frame.
#[derive(Debug, Clone, PartialEq)]
pub struct PatternCircuitOverlay {
    pub runway: String,
    pub direction: PatternDirection,
    /// Ordered circuit legs: `[Upwind, Crosswind, Downwind, Base]`.
    pub segments: [PatternLegSegment; 4],
    /// Final leg from final turn point to `TDZ` (active alongside `Base` on `BASE-TO-FINAL`).
    pub final_start: [f64; 2],
    pub final_end: [f64; 2],
    pub final_active: bool,
    pub extension_cue: Option<PatternExtensionCue>,
    pub orbit_cue: Option<PatternOrbitCue>,
    pub instructor_highlighted: bool,
}

/// Finds the `TDZ` anchor matching `runway` (case-insensitive, normalized designator).
#[must_use]
pub fn find_tdz_anchor_for_runway<'a>(anchors: &'a [Anchor], runway: &str) -> Option<&'a Anchor> {
    let normalized = normalize_runway_designator(runway)?;
    anchors.iter().find(|anchor| {
        supports_runway_landing(anchor)
            && runway_designator(&anchor.id).is_some_and(|rwy| rwy == normalized)
    })
}

/// Returns the published pattern direction for `runway`, falling back to left-hand.
#[must_use]
pub fn published_direction_for(
    published: &[TrafficPatternDefinition],
    runway: &str,
) -> PatternDirection {
    let Some(normalized) = normalize_runway_designator(runway) else {
        return PatternDirection::Left;
    };
    published
        .iter()
        .find(|def| def.runway.eq_ignore_ascii_case(&normalized))
        .map_or(PatternDirection::Left, |def| def.direction)
}

/// True when the aircraft is well on the runway side opposite the circuit, where a direct
/// `BASE-TO-FINAL` join would fly the base leg away from the runway.
#[must_use]
pub fn is_on_dead_side(
    physical: &PhysicalAircraftState,
    anchors: &[Anchor],
    published: &[TrafficPatternDefinition],
    runway: &str,
    direction: PatternDirection,
) -> bool {
    let anchors: Vec<GroundAnchor> = anchors
        .iter()
        .filter(|anchor| supports_runway_landing(anchor) || supports_runway_takeoff(anchor))
        .map(Anchor::to_ground_anchor)
        .collect();
    TrafficPatternGeometry::resolve(&anchors, published, runway, Some(direction)).is_some_and(
        |geometry| {
            let (_, side_m) = geometry.to_local(physical.lat_deg, physical.lon_deg);
            side_m < -0.5 * geometry.downwind_offset_m
        },
    )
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
        .filter_map(|anchor| runway_designator(&anchor.id))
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
    if let Some(active) = active_runway.and_then(normalize_runway_designator) {
        if let Some(exact_pub) = choices
            .iter()
            .find(|choice| choice.published && choice.runway == active)
        {
            return Some(exact_pub);
        }
        if let Some(prefix) = active.get(..2) {
            if let Some(published_axis) = choices
                .iter()
                .find(|choice| choice.published && choice.runway.starts_with(prefix))
            {
                return Some(published_axis);
            }
        }
        if let Some(exact) = choices.iter().find(|choice| choice.runway == active) {
            return Some(exact);
        }
        if let Some(prefix) = active.get(..2) {
            if let Some(same_axis) = choices
                .iter()
                .find(|choice| choice.runway.starts_with(prefix))
            {
                return Some(same_axis);
            }
        }
    }
    choices.first()
}

/// Returns whether the viewed airport/session has any resolvable VFR traffic pattern geometry.
#[must_use]
pub fn airport_has_traffic_patterns(
    airport: &Airport,
    _session_published: Option<&[TrafficPatternDefinition]>,
) -> bool {
    airport.anchors.as_ref().is_ok_and(|anchors| {
        anchors.iter().any(|anchor| {
            supports_runway_landing(anchor) && runway_designator(&anchor.id).is_some()
        })
    })
}

fn runway_ground_anchors(airport: &Airport) -> Option<Vec<GroundAnchor>> {
    let local = airport.anchors.as_ref().ok()?;
    Some(
        local
            .iter()
            .filter(|anchor| supports_runway_landing(anchor) || supports_runway_takeoff(anchor))
            .map(Anchor::to_ground_anchor)
            .collect(),
    )
}

/// Projects the active VFR traffic pattern circuit(s) for the 2D map canvas.
///
/// `instructor_selected` MUST be `None` for students so instructor-only leg highlights and
/// maneuver cues are never exposed outside the instructor role.
#[must_use]
pub fn build_pattern_overlay(
    airport: &Airport,
    session_published: Option<&[TrafficPatternDefinition]>,
    active_runway: Option<&str>,
    instructor_selected: Option<&AircraftState>,
) -> Vec<PatternCircuitOverlay> {
    let published = effective_published(airport, session_published);
    let Some(anchors) = runway_ground_anchors(airport) else {
        return Vec::new();
    };

    // If the instructor has selected an aircraft already inside a traffic pattern, show its exact
    // runway & direction with active-leg highlighting and any tactical maneuver cue.
    if let Some(aircraft) = instructor_selected {
        if let Some(pattern) = aircraft.physical.traffic_pattern.as_ref() {
            if let Some(geometry) = TrafficPatternGeometry::resolve(
                &anchors,
                published,
                &pattern.runway,
                Some(pattern.direction),
            ) {
                return vec![project_circuit(
                    airport,
                    &geometry,
                    Some((pattern, &aircraft.physical)),
                )];
            }
        }
    }

    // Otherwise display the active/published aerodrome traffic pattern cleanly without overlapping
    // reciprocal direction labels.
    let target_runway = selected_display_runway(
        &anchors,
        published,
        active_runway,
        instructor_selected.map(|ac| &ac.physical),
        airport.anchors.as_deref().unwrap_or(&[]),
    );
    let Some(runway) = target_runway else {
        return Vec::new();
    };
    let Some(geometry) = TrafficPatternGeometry::resolve(&anchors, published, &runway, None) else {
        return Vec::new();
    };
    vec![project_circuit(airport, &geometry, None)]
}

fn effective_published<'a>(
    airport: &'a Airport,
    session_published: Option<&'a [TrafficPatternDefinition]>,
) -> &'a [TrafficPatternDefinition] {
    session_published
        .filter(|list| !list.is_empty())
        .unwrap_or(&airport.traffic_patterns)
}

fn selected_display_runway(
    anchors: &[GroundAnchor],
    published: &[TrafficPatternDefinition],
    active_runway: Option<&str>,
    instructor_physical: Option<&PhysicalAircraftState>,
    local_anchors: &[Anchor],
) -> Option<String> {
    if let Some(physical) = instructor_physical {
        if let Some(takeoff_rwy) = runway_eligibility(physical, local_anchors).takeoff_runway {
            if TrafficPatternGeometry::resolve(anchors, published, &takeoff_rwy, None).is_some() {
                return Some(takeoff_rwy);
            }
        }
    }

    let resolvable_published: Vec<&str> = published
        .iter()
        .filter(|def| {
            TrafficPatternGeometry::resolve(anchors, published, &def.runway, None).is_some()
        })
        .map(|def| def.runway.as_str())
        .collect();

    if let Some(active) = active_runway.and_then(normalize_runway_designator) {
        if resolvable_published
            .iter()
            .any(|rwy| rwy.eq_ignore_ascii_case(&active))
        {
            return Some(active);
        }
        if let Some(prefix) = active.get(..2) {
            if let Some(matching_pub) = resolvable_published
                .iter()
                .find(|rwy| rwy.starts_with(prefix))
            {
                return normalize_runway_designator(matching_pub);
            }
        }
        if TrafficPatternGeometry::resolve(anchors, published, &active, None).is_some() {
            return Some(active);
        }
    }

    if let Some(first_pub) = resolvable_published.first() {
        return normalize_runway_designator(first_pub);
    }

    anchors
        .iter()
        .filter(|anchor| {
            anchor
                .capabilities
                .contains(&atc_shared::AnchorCapability::Tdz)
        })
        .filter_map(|anchor| runway_designator(anchor.id.as_str()))
        .find(|rwy| TrafficPatternGeometry::resolve(anchors, published, rwy, None).is_some())
}

fn project_circuit(
    airport: &Airport,
    geometry: &TrafficPatternGeometry,
    active_aircraft: Option<(&TrafficPatternState, &PhysicalAircraftState)>,
) -> PatternCircuitOverlay {
    let project = |(lat, lon): (f64, f64)| airport.project_geo(lat, lon);
    let tdz = project((geometry.tdz_lat_deg, geometry.tdz_lon_deg));
    let [upwind_turn, downwind_entry, base_turn, final_turn] =
        geometry.circuit_corners().map(project);

    let active_leg = active_aircraft
        .filter(|(pat, _)| pat.joining_via.is_none() && !pat.overhead_joining)
        .map(|(pat, _)| pat.leg);

    let segments = [
        PatternLegSegment {
            leg: PatternLeg::Upwind,
            start: tdz,
            end: upwind_turn,
            active: active_leg == Some(PatternLeg::Upwind),
        },
        PatternLegSegment {
            leg: PatternLeg::Crosswind,
            start: upwind_turn,
            end: downwind_entry,
            active: active_leg == Some(PatternLeg::Crosswind),
        },
        PatternLegSegment {
            leg: PatternLeg::Downwind,
            start: downwind_entry,
            end: base_turn,
            active: active_leg == Some(PatternLeg::Downwind),
        },
        PatternLegSegment {
            leg: PatternLeg::BaseToFinal,
            start: base_turn,
            end: final_turn,
            active: active_leg == Some(PatternLeg::BaseToFinal),
        },
    ];

    let extension_cue = active_aircraft.and_then(|(pat, _)| match pat.maneuver {
        PatternManeuver::ExtendedUpwind => Some(PatternExtensionCue {
            start: upwind_turn,
            end: project(geometry.from_local(geometry.upwind_turn_along_m + EXTENSION_CUE_M, 0.0)),
        }),
        PatternManeuver::ExtendedDownwind => Some(PatternExtensionCue {
            start: base_turn,
            end: project(geometry.from_local(
                geometry.base_turn_along_m - EXTENSION_CUE_M,
                geometry.downwind_offset_m,
            )),
        }),
        PatternManeuver::Normal | PatternManeuver::OrbitLeft | PatternManeuver::OrbitRight => None,
    });

    let orbit_cue = active_aircraft.and_then(|(pat, physical)| {
        let direction = match pat.maneuver {
            PatternManeuver::OrbitLeft => PatternDirection::Left,
            PatternManeuver::OrbitRight => PatternDirection::Right,
            PatternManeuver::Normal
            | PatternManeuver::ExtendedUpwind
            | PatternManeuver::ExtendedDownwind => return None,
        };
        let pos = airport.project_geo(physical.lat_deg, physical.lon_deg);
        let heading_rad = f64::from(physical.heading_deg).to_radians();
        let (sin_h, cos_h) = heading_rad.sin_cos();
        let sign = direction.sign();
        // Perpendicular to heading in east/north metres.
        let center = [
            pos[0] + sign * cos_h * ORBIT_CUE_RADIUS_M,
            pos[1] - sign * sin_h * ORBIT_CUE_RADIUS_M,
        ];
        Some(PatternOrbitCue {
            center,
            radius_m: ORBIT_CUE_RADIUS_M,
            direction,
        })
    });

    PatternCircuitOverlay {
        runway: geometry.runway.clone(),
        direction: geometry.direction,
        segments,
        final_start: final_turn,
        final_end: tdz,
        final_active: active_leg == Some(PatternLeg::BaseToFinal),
        extension_cue,
        orbit_cue,
        instructor_highlighted: active_aircraft.is_some(),
    }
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
    pub in_pattern: bool,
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
    let Some(pat) = physical.traffic_pattern.as_ref() else {
        return PatternManeuverEligibility::default();
    };
    let airborne = physical.ground_state == GroundState::Flight;
    let established = airborne && pat.joining_via.is_none() && !pat.overhead_joining;
    PatternManeuverEligibility {
        in_pattern: true,
        can_extend_upwind: established
            && pat.leg == PatternLeg::Upwind
            && pat.maneuver == PatternManeuver::Normal,
        can_extend_downwind: established
            && pat.leg == PatternLeg::Downwind
            && pat.maneuver == PatternManeuver::Normal,
        can_orbit_left: airborne && pat.maneuver != PatternManeuver::OrbitLeft,
        can_orbit_right: airborne && pat.maneuver != PatternManeuver::OrbitRight,
        can_resume: airborne && pat.maneuver != PatternManeuver::Normal,
        can_depart: airborne,
        can_land_in_pattern: airborne
            && pat.can_accept_landing()
            && find_tdz_anchor_for_runway(anchors, &pat.runway).is_some(),
    }
}

/// Builds `TrainerCommand::TakeoffIntoPattern` when the aircraft is ready at a `TORA` anchor
/// (or stopped after a stop-and-go) on a runway with a `TDZ` anchor.
#[must_use]
pub fn build_takeoff_into_pattern_command(
    aircraft: &AircraftState,
    anchors: &[Anchor],
    direction: Option<PatternDirection>,
) -> Option<TrainerCommand> {
    if !aircraft.can_fly_traffic_pattern() {
        return None;
    }
    let runway = runway_eligibility(&aircraft.physical, anchors).takeoff_runway?;
    find_tdz_anchor_for_runway(anchors, &runway)?;
    Some(TrainerCommand::TakeoffIntoPattern {
        aircraft_id: aircraft.aircraft_id.clone(),
        direction,
    })
}

/// Builds `TrainerCommand::JoinTrafficPattern` for an airborne aircraft targeting a runway with a
/// valid `TDZ` anchor.
#[must_use]
pub fn build_join_pattern_command(
    aircraft: &AircraftState,
    anchors: &[Anchor],
    runway: &str,
    direction: Option<PatternDirection>,
    join: PatternJoinMode,
) -> Option<TrainerCommand> {
    if aircraft.physical.ground_state != GroundState::Flight || !aircraft.can_fly_traffic_pattern()
    {
        return None;
    }
    let normalized = normalize_runway_designator(runway)?;
    find_tdz_anchor_for_runway(anchors, &normalized)?;
    if let PatternJoinMode::ViaVfrPoint { point_name, .. } = &join {
        if point_name.trim().is_empty() {
            return None;
        }
    }
    Some(TrainerCommand::JoinTrafficPattern {
        aircraft_id: aircraft.aircraft_id.clone(),
        runway: normalized,
        direction,
        join,
    })
}

/// Builds `TrainerCommand::ExtendUpwind` only on `UPWIND` in normal sequencing.
#[must_use]
pub fn build_extend_upwind_command(aircraft: &AircraftState) -> Option<TrainerCommand> {
    pattern_maneuver_eligibility(&aircraft.physical, &[])
        .can_extend_upwind
        .then(|| TrainerCommand::ExtendUpwind {
            aircraft_id: aircraft.aircraft_id.clone(),
        })
}

/// Builds `TrainerCommand::ExtendDownwind` only on `DOWNWIND` in normal sequencing.
#[must_use]
pub fn build_extend_downwind_command(aircraft: &AircraftState) -> Option<TrainerCommand> {
    pattern_maneuver_eligibility(&aircraft.physical, &[])
        .can_extend_downwind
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
    let elig = pattern_maneuver_eligibility(&aircraft.physical, &[]);
    let allowed = match direction {
        PatternDirection::Left => elig.can_orbit_left,
        PatternDirection::Right => elig.can_orbit_right,
    } || is_vectorable(aircraft);
    allowed.then(|| TrainerCommand::OrbitPattern {
        aircraft_id: aircraft.aircraft_id.clone(),
        direction,
    })
}

/// Builds `TrainerCommand::ResumePattern` when an orbit or leg extension is active.
#[must_use]
pub fn build_resume_pattern_command(aircraft: &AircraftState) -> Option<TrainerCommand> {
    pattern_maneuver_eligibility(&aircraft.physical, &[])
        .can_resume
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
    if !pattern_maneuver_eligibility(&aircraft.physical, &[]).can_depart {
        return None;
    }
    let normalized = match departure {
        PatternDeparture::Heading { heading_deg } => {
            if !heading_deg.is_finite() {
                return None;
            }
            PatternDeparture::Heading {
                heading_deg: heading_deg.rem_euclid(360.0),
            }
        }
        PatternDeparture::ViaVfrPoint { point_name } => {
            let trimmed = point_name.trim();
            if trimmed.is_empty() {
                return None;
            }
            PatternDeparture::ViaVfrPoint {
                point_name: trimmed.to_owned(),
            }
        }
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
    aircraft: &AircraftState,
    anchors: &[Anchor],
    option: LandingOption,
) -> Option<TrainerCommand> {
    if aircraft.physical.ground_state != GroundState::Flight {
        return None;
    }
    let pat = aircraft.physical.traffic_pattern.as_ref()?;
    if !pat.can_accept_landing() {
        return None;
    }
    let tdz = find_tdz_anchor_for_runway(anchors, &pat.runway)?;
    Some(TrainerCommand::Land {
        aircraft_id: aircraft.aircraft_id.clone(),
        anchor_id: GroundAnchorId::new(tdz.id.as_str()),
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
            context_menu::{context_menu_props_with_patterns, ContextMenuOutcome, MenuAction},
            control_panel::{
                command_for_action_in_session, control_panel_props_with_patterns,
                ControlPanelAction, PatternControlBody,
            },
            role::{ClientRole, InstructorInteraction, InstructorRoleState, StudentRoleState},
            runway_ops::{build_land_command, runway_eligibility},
            traffic::{build_render_items, NO_LANDING_CLEARANCE_SUFFIX},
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
            id: id.into(),
            lat_deg,
            lon_deg,
            position: [0.0, 0.0],
            speed_class: AnchorSpeedClass::Main,
            capabilities: caps.to_vec(),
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
        airport.anchors = Ok(ukbb_anchors());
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
                lat_deg,
                lon_deg,
                heading_deg: 183.0,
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
                vertical_speed_fpm: 0.0,
                movement_mode,
                squawk_mode: SquawkMode::Charlie,
                squawk_code: Some("7000".into()),
                stand_label: None,
                ground_state,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
                runway_clearance: None,
                traffic_pattern,
                airborne_targets: None,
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

        // TakeoffIntoPattern from TORA with matching TDZ.
        let at_tora = test_aircraft(GroundState::DepReady, MovementMode::Holding, TORA_36L, None);
        assert!(matches!(
            build_takeoff_into_pattern_command(&at_tora, &anchors, None),
            Some(TrainerCommand::TakeoffIntoPattern {
                direction: None,
                ..
            })
        ));

        // JoinTrafficPattern (direct, overhead, via VFR point).
        let airborne = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.29, 30.88),
            None,
        );
        assert!(matches!(
            build_join_pattern_command(
                &airborne,
                &anchors,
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
            &at_tora,
            &anchors,
            "36L",
            None,
            PatternJoinMode::Overhead
        )
        .is_none());

        // UPWIND: extend upwind allowed, extend downwind blocked, orbits allowed, landing blocked.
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
        assert!(build_pattern_land_command(&upwind, &anchors, LandingOption::FullStop).is_none());
        assert!(build_land_command(&upwind, &anchors[1], LandingOption::FullStop).is_none());
        assert!(runway_eligibility(&upwind.physical, &anchors).pattern_landing_blocked);

        // DOWNWIND: extend downwind allowed, extend upwind blocked, landing still blocked.
        let downwind = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.33, 30.85),
            Some(pattern_state(PatternLeg::Downwind, PatternManeuver::Normal)),
        );
        assert!(build_extend_upwind_command(&downwind).is_none());
        assert!(build_extend_downwind_command(&downwind).is_some());
        assert!(
            build_pattern_land_command(&downwind, &anchors, LandingOption::TouchAndGo).is_none()
        );

        // Orbiting on DOWNWIND enables ResumePattern and prevents duplicate same-side orbit.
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

        // BASE-TO-FINAL unlocks all four landing options directly on RWY-36L-TDZ and rejects wrong runway.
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
            build_pattern_land_command(&base_final, &anchors, LandingOption::TouchAndGo),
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

        // Neutral chart for students (instructor_selected = None) follows active runway axis.
        let student_overlays = build_pattern_overlay(&airport, None, Some("36R"), None);
        assert_eq!(student_overlays.len(), 1);
        let chart = &student_overlays[0];
        assert_eq!(chart.runway, "36L");
        assert_eq!(chart.direction, PatternDirection::Left);
        assert!(!chart.instructor_highlighted);
        assert!(chart.segments.iter().all(|seg| !seg.active));
        assert!(!chart.final_active);
        assert!(chart.extension_cue.is_none());
        assert!(chart.orbit_cue.is_none());

        // Instructor selecting an aircraft on extended downwind gets active leg + extension cue.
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
        assert!(active.instructor_highlighted);
        assert!(active.segments[2].active);
        assert!(!active.segments[0].active);
        assert!(!active.final_active);
        assert!(active.extension_cue.is_some());
        assert!(active.orbit_cue.is_none());

        // Instructor selecting an aircraft orbiting on BASE-TO-FINAL gets Base+Final highlight + orbit cue.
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
        let ctx = PatternContext {
            published: &published,
            vfr_points: &vfr_points,
            active_runway: Some("36R"),
        };
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0)));

        // Instructor context menu at TORA offers both Takeoff and Takeoff & Pattern.
        let at_tora = test_aircraft(GroundState::DepReady, MovementMode::Holding, TORA_36L, None);
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(at_tora.aircraft_id.clone()),
            menu_anchor: Some(point(px(200.0), px(200.0))),
            ..Default::default()
        };
        let tora_menu = context_menu_props_with_patterns(
            &interaction,
            &at_tora,
            &anchors,
            ctx,
            true,
            &[],
            &[],
            atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            map,
        )
        .unwrap();
        assert!(tora_menu
            .rows
            .iter()
            .any(|row| row.action == Some(MenuAction::TakeoffIntoPattern { direction: None })));
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::TakeoffIntoPattern { direction: None },
                Some(&at_tora),
                &anchors,
                true,
                &[],
            ),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::TakeoffIntoPattern { .. })
        ));

        // Instructor control panel on DOWNWIND disables landing and shows Extend Downwind + Orbits.
        let downwind = test_aircraft(
            GroundState::Flight,
            MovementMode::Airborne,
            (50.33, 30.85),
            Some(pattern_state(PatternLeg::Downwind, PatternManeuver::Normal)),
        );
        let instructor_role = ClientRole::Instructor(Box::new(InstructorRoleState {
            interaction: InstructorInteraction {
                selected_aircraft: Some(downwind.aircraft_id.clone()),
                ..Default::default()
            },
            ..Default::default()
        }));
        let panel = control_panel_props_with_patterns(
            &instructor_role,
            Some(&downwind),
            &anchors,
            ctx,
            map,
            true,
            &[],
            atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        )
        .unwrap();
        let runway = panel.runway.unwrap();
        assert!(runway.buttons.iter().all(|btn| !btn.enabled));
        assert_eq!(runway.cue, Some("Land on BASE-TO-FINAL only"));
        let pat = panel.traffic_pattern.unwrap();
        let PatternControlBody::Active { maneuvers, .. } = pat.body else {
            panic!("expected active pattern body");
        };
        assert!(maneuvers
            .iter()
            .any(|btn| btn.action == ControlPanelAction::ExtendDownwind));
        assert!(matches!(
            command_for_action_in_session(
                &downwind,
                ControlPanelAction::ExtendDownwind,
                &anchors,
                &[]
            ),
            Some(TrainerCommand::ExtendDownwind { .. })
        ));

        // Student role never receives the instructor control panel.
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
        assert!(control_panel_props_with_patterns(
            &student_role,
            Some(&downwind),
            &anchors,
            ctx,
            map,
            true,
            &[],
            atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        )
        .is_none());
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
        let ctx = PatternContext {
            published: &published,
            vfr_points: &vfr_points,
            active_runway: Some(RUNWAY),
        };
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0)));
        let panel = |aircraft: &AircraftState, via_leg: Option<PatternLeg>| {
            let role = ClientRole::Instructor(Box::new(InstructorRoleState {
                interaction: InstructorInteraction {
                    selected_aircraft: Some(aircraft.aircraft_id.clone()),
                    pattern_via_leg: via_leg,
                    ..Default::default()
                },
                ..Default::default()
            }));
            control_panel_props_with_patterns(
                &role,
                Some(aircraft),
                &anchors,
                ctx,
                map,
                false,
                &[],
                atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            )
            .unwrap()
        };

        // East of 36L, opposite the left-hand circuit.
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
            ControlPanelAction::JoinTrafficPattern {
                join: PatternJoinMode::ViaVfrPoint {
                    target_leg: PatternLeg::Crosswind,
                    ..
                },
                ..
            }
        ));

        // Jets and IFR flights get no pattern joins.
        let mut jet = dead_side.clone();
        jet.aircraft_type = "B738".into();
        jet.wake_turbulence = WakeTurbulenceCategory::Medium;
        let mut ifr = dead_side;
        ifr.flight_plan.flight_rules = FlightRuleType::Ifr;
        for aircraft in [&jet, &ifr] {
            assert!(panel(aircraft, None).traffic_pattern.is_none());
            assert!(build_join_pattern_command(
                aircraft,
                &anchors,
                RUNWAY,
                None,
                PatternJoinMode::Overhead
            )
            .is_none());
        }

        // Base-to-final without a clearance: cue in the panel, AGL height, chosen departures.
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
            ControlPanelAction::DepartPatternHeading(270),
            ControlPanelAction::DepartPatternVfr("P6".into()),
        ] {
            assert!(
                depart_buttons.iter().any(|b| b.action == wanted),
                "{wanted:?}"
            );
        }

        // The map label warns the instructor only.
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
}
