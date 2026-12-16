use crate::{
    core::{
        instructor::{
            route::{build_route_overlay, RouteOverlayModel},
            vectoring::{compute_cursor_vector, VectorOverlayModel},
        },
        map::{
            airspace::{
                airspace_menu_props, airspace_paint, AirspaceMenuButtonProps,
                AirspaceMenuPopoverProps, AirspacePaint,
            },
            anchors::AnchorPaintMode,
            approach_gate::{approach_gates, ApproachGate},
            pattern_overlay::{
                airport_has_traffic_patterns, build_pattern_overlay, PatternCircuitOverlay,
            },
            traffic::{build_render_items, TrafficRenderItem},
        },
        role::InstructorInteraction,
        workspace::WorkspaceState,
    },
    sector::Airport,
};

use super::ProjectionContext;

pub(crate) struct MapChromeProps<'a> {
    pub airport: Option<&'a Airport>,
    pub allow_aircraft_menu: bool,
    pub picking_pushback: bool,
    pub picking_landing: bool,
    pub vectoring_heading: bool,
}

pub(super) struct MapProjection<'a> {
    pub chrome: MapChromeProps<'a>,
    pub airspace_button: Option<AirspaceMenuButtonProps>,
    pub airspace_popover: Option<AirspaceMenuPopoverProps>,
    pub airspace: AirspacePaint,
    pub pattern_overlays: Vec<PatternCircuitOverlay>,
    pub approach_gates: Vec<ApproachGate>,
    pub anchor_paint: Option<AnchorPaintMode>,
    pub traffic: Vec<TrafficRenderItem>,
    pub selected_route: Option<RouteOverlayModel>,
    pub vector_overlay: Option<VectorOverlayModel>,
}

pub(super) fn project_map<'a>(ctx: &ProjectionContext<'a>) -> MapProjection<'a> {
    let picking_pushback = ctx
        .interaction
        .is_some_and(|interaction| interaction.pushback_selection().is_some());
    let picking_landing = ctx
        .interaction
        .is_some_and(InstructorInteraction::picking_landing);
    let picking_route = ctx
        .interaction
        .is_some_and(InstructorInteraction::picking_route);
    let vectoring_heading = ctx
        .interaction
        .is_some_and(|interaction| interaction.vector_trigger().is_some());
    let target = ctx
        .interaction
        .and_then(InstructorInteraction::pushback_target_index);

    let traffic = ctx
        .airport
        .zip(ctx.traffic_source.as_ref())
        .map(|(airport, source)| {
            build_render_items(
                source.required_airport(),
                airport,
                source.aircraft(),
                ctx.visibility,
                source.transition_altitude_ft(),
            )
            .collect()
        })
        .unwrap_or_default();

    let selected_route = ctx.interaction.and_then(|interaction| {
        build_route_overlay(
            interaction,
            ctx.selected_aircraft_state?,
            ctx.airport?,
            ctx.required_airport(),
        )
    });

    let vector_overlay = ctx.interaction.and_then(|interaction| {
        interaction.vector_trigger()?;
        compute_cursor_vector(
            ctx.selected_aircraft_state?,
            ctx.airport?,
            ctx.state.camera,
            ctx.state.airport_bounds?,
            ctx.map,
            interaction.vector_cursor?,
            interaction.vector_turn_direction,
        )
    });

    let session_patterns = ctx
        .session
        .map(|session| session.state.traffic_patterns.as_slice());
    let active_runway = ctx
        .session
        .map(|session| session.state.active_runway.as_str())
        .filter(|rwy| !rwy.trim().is_empty())
        .or_else(|| {
            ctx.active_runways.and_then(|active| {
                active
                    .arr_runways()
                    .first()
                    .or_else(|| active.dep_runways().first())
                    .map(String::as_str)
            })
        });

    let (airspace_button, airspace_popover, airspace, pattern_overlays) = ctx.airport.map_or(
        (None, None, AirspacePaint::default(), Vec::new()),
        |airport| {
            let has_patterns = airport_has_traffic_patterns(airport);
            let (button, popover) = airspace_menu_props(
                airport,
                has_patterns,
                ctx.state.airspace,
                ctx.state.airspace_menu_open,
            )
            .map_or((None, None), |(b, p)| (Some(b), p));
            let paint = airspace_paint(airport, has_patterns, ctx.state.airspace);
            let overlays = if paint.traffic_patterns {
                // Instructor-only active-leg and maneuver highlights are strictly gated by
                // `instructor.is_some()` so students only ever see neutral published charts.
                let instructor_selected = ctx.instructor.and(ctx.selected_aircraft_state);
                build_pattern_overlay(
                    airport,
                    session_patterns,
                    active_runway,
                    instructor_selected,
                )
            } else {
                Vec::new()
            };
            (button, popover, paint, overlays)
        },
    );

    let anchor_paint = ctx.instructor.map(|_| {
        if picking_pushback {
            AnchorPaintMode::PickingPushback {
                selected_target: target,
            }
        } else if picking_landing {
            AnchorPaintMode::PickingLanding
        } else if picking_route {
            AnchorPaintMode::PickingRoute
        } else {
            AnchorPaintMode::Normal
        }
    });

    MapProjection {
        chrome: MapChromeProps {
            airport: ctx.airport,
            allow_aircraft_menu: ctx.instructor.is_some()
                || (ctx.admitted_student.is_some() && ctx.session.is_some()),
            picking_pushback,
            picking_landing,
            vectoring_heading,
        },
        airspace_button,
        airspace_popover,
        airspace,
        pattern_overlays,
        approach_gates: arrival_approach_gates(ctx.state),
        anchor_paint,
        traffic,
        selected_route,
        vector_overlay,
    }
}

/// Builds the gates for the tower controller's arrival runways at the airport on the map.
fn arrival_approach_gates(state: &WorkspaceState) -> Vec<ApproachGate> {
    let (Some(active), Some(airport)) = (state.active_runways(), state.airport()) else {
        return Vec::new();
    };
    if state
        .runway_picker_airport()
        .is_none_or(|picker| picker.id != airport.id)
    {
        return Vec::new();
    }
    approach_gates(airport, active.arr_runways())
}
