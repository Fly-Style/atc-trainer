use atc_shared::{
    aircraft::{AircraftState, PhysicalAircraftState},
    geo::METRES_PER_NM,
    pattern::{
        PatternDirection, PatternLeg, PatternManeuver, TrafficPatternDefinition,
        TrafficPatternGeometry, TrafficPatternState,
    },
    performance::AircraftPerformance,
    rules,
    runway::{RunwayCatalog, RunwayDesignator},
};

use crate::sector::Airport;

const EXTENSION_CUE_M: f64 = METRES_PER_NM;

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
    /// Ordered circuit legs: `[Upwind, Crosswind, Downwind, Base]`.
    pub segments: [PatternLegSegment; 4],
    /// Final leg from final turn point to `TDZ` (active alongside `Base` on `BASE-TO-FINAL`).
    pub final_start: [f64; 2],
    pub final_end: [f64; 2],
    pub final_active: bool,
    pub extension_cue: Option<PatternExtensionCue>,
    pub orbit_cue: Option<PatternOrbitCue>,
}

/// Returns whether the viewed airport has any resolvable VFR traffic pattern geometry.
#[must_use]
pub fn airport_has_traffic_patterns(airport: &Airport) -> bool {
    airport.runway_catalog.has_any_tdz()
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
    let runways = &airport.runway_catalog;
    if !runways.has_any_tdz() {
        return Vec::new();
    }

    // If the instructor has selected an aircraft already inside a traffic pattern, show its exact
    // runway & direction with active-leg highlighting and any tactical maneuver cue.
    if let Some(aircraft) = instructor_selected {
        if let Some(pattern) = aircraft.physical.traffic_pattern.as_ref() {
            if let Some(geometry) = TrafficPatternGeometry::resolve_from_catalog(
                runways,
                published,
                &pattern.runway,
                Some(pattern.direction),
            ) {
                return vec![project_circuit(
                    airport,
                    &geometry,
                    Some((pattern, aircraft)),
                )];
            }
        }
    }

    // Otherwise display the active/published aerodrome traffic pattern cleanly without overlapping
    // reciprocal direction labels.
    let target_runway = selected_display_runway(
        runways,
        published,
        active_runway,
        instructor_selected.map(|ac| &ac.physical),
    );
    let Some(runway) = target_runway else {
        return Vec::new();
    };
    let Some(geometry) =
        TrafficPatternGeometry::resolve_from_catalog(runways, published, &runway, None)
    else {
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
    runways: &RunwayCatalog,
    published: &[TrafficPatternDefinition],
    active_runway: Option<&str>,
    instructor_physical: Option<&PhysicalAircraftState>,
) -> Option<String> {
    if let Some(physical) = instructor_physical {
        if let Ok(grant) = rules::takeoff(physical, runways) {
            if runways.tdz(grant.runway).is_some() {
                return Some(grant.runway.to_string());
            }
        }
    }

    let resolvable_published: Vec<RunwayDesignator> = published
        .iter()
        .filter_map(|def| RunwayDesignator::parse(&def.runway))
        .filter(|designator| runways.tdz(*designator).is_some())
        .collect();

    if let Some(active) = active_runway.and_then(RunwayDesignator::parse) {
        if resolvable_published.contains(&active) {
            return Some(active.to_string());
        }
        if let Some(matching_pub) = resolvable_published
            .iter()
            .copied()
            .find(|candidate| candidate.same_axis(active))
        {
            return Some(matching_pub.to_string());
        }
        if runways.tdz(active).is_some() {
            return Some(active.to_string());
        }
    }

    if let Some(first_pub) = resolvable_published.first() {
        return Some(first_pub.to_string());
    }

    runways
        .runways()
        .iter()
        .find(|runway| runway.tdz.is_some())
        .map(|runway| runway.designator.to_string())
}

fn project_circuit(
    airport: &Airport,
    geometry: &TrafficPatternGeometry,
    active_aircraft: Option<(&TrafficPatternState, &AircraftState)>,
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

    let orbit_cue = active_aircraft.and_then(|(pat, aircraft)| {
        let direction = match pat.maneuver {
            PatternManeuver::OrbitLeft => PatternDirection::Left,
            PatternManeuver::OrbitRight => PatternDirection::Right,
            PatternManeuver::Normal
            | PatternManeuver::ExtendedUpwind
            | PatternManeuver::ExtendedDownwind => return None,
        };
        let performance = AircraftPerformance::for_model(aircraft.model());
        let orbit_speed_kt = if pat.leg == PatternLeg::BaseToFinal {
            performance.approach_kt
        } else {
            performance.circuit_kt
        };
        let radius_m = performance.turn_radius_m(orbit_speed_kt);
        let physical = &aircraft.physical;
        let pos = airport.project_geo(physical.lat_deg, physical.lon_deg);
        let heading_rad = f64::from(physical.heading_deg).to_radians();
        let (sin_h, cos_h) = heading_rad.sin_cos();
        let sign = direction.sign();
        // Perpendicular to heading in east/north metres.
        let center = [
            pos[0] + sign * cos_h * radius_m,
            pos[1] - sign * sin_h * radius_m,
        ];
        Some(PatternOrbitCue {
            center,
            radius_m,
            direction,
        })
    });

    PatternCircuitOverlay {
        segments,
        final_start: final_turn,
        final_end: tdz,
        final_active: active_leg == Some(PatternLeg::BaseToFinal),
        extension_cue,
        orbit_cue,
    }
}
