mod aircraft;
mod airport;
mod airspace;
mod anchors;
mod approach_gate;
mod pattern;
mod route;

use std::sync::Arc;

use gpui::{canvas, div, prelude::*, px, rgb, MouseButton};

use crate::core::{
    anchors::{airport_anchors, AnchorPaintMode},
    camera::{project_map_point, viewport},
    control_panel::{CONTROL_PANEL_INSET, CONTROL_PANEL_WIDTH},
    traffic::{self, TrafficSource},
    transfers::TRANSFERS_HUD_WIDTH,
    view_model::MapWorkspaceViewModel,
};

use super::{
    overlays::{
        context_menu::render_context_menu,
        control_panel::render_control_panel,
        flight_plan::render_flight_plan_overlay,
        pushback_picker::render_pushback_picker,
        traffic_lists::{render_arrivals_overlay, render_departures_overlay},
        transfers_hud::render_transfers_hud,
    },
    theme::MUTED,
    UiDispatcher, UiEvent, WorkspaceWidgets,
};

pub(super) fn render_map_area(
    mut props: MapWorkspaceViewModel<'_>,
    widgets: WorkspaceWidgets<'_>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let list_cell_input = widgets.list_cell_input;
    let canvas = map_canvas(&mut props, widgets);

    div()
        .id("airport-map")
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, {
            let dispatch = dispatch.clone();
            move |event, window, cx| {
                dispatch.emit(
                    UiEvent::MapMouseDown {
                        position: event.position,
                        button: event.button,
                    },
                    window,
                    cx,
                );
            }
        })
        .when(props.chrome.allow_aircraft_menu, |map| {
            let dispatch = dispatch.clone();
            map.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                dispatch.emit(
                    UiEvent::MapMouseDown {
                        position: event.position,
                        button: event.button,
                    },
                    window,
                    cx,
                );
            })
        })
        .when(props.chrome.picking_pushback, |map| {
            let dispatch = dispatch.clone();
            map.on_mouse_down_out(move |_, window, cx| {
                dispatch.emit(UiEvent::CancelPushback, window, cx);
            })
        })
        .when(props.chrome.picking_landing, |map| {
            let dispatch = dispatch.clone();
            map.on_mouse_down_out(move |_, window, cx| {
                dispatch.emit(UiEvent::CancelLanding, window, cx);
            })
        })
        .on_mouse_up(MouseButton::Left, {
            let dispatch = dispatch.clone();
            move |event, window, cx| {
                dispatch.emit(
                    UiEvent::MapMouseUp {
                        position: event.position,
                    },
                    window,
                    cx,
                );
            }
        })
        .on_mouse_up_out(MouseButton::Left, {
            let dispatch = dispatch.clone();
            move |_, window, cx| dispatch.emit(UiEvent::MapMouseUpOut, window, cx)
        })
        .on_mouse_move({
            let dispatch = dispatch.clone();
            move |event, window, cx| {
                dispatch.emit(
                    UiEvent::MapMouseMove {
                        position: event.position,
                        dragging: event.dragging(),
                    },
                    window,
                    cx,
                );
            }
        })
        .on_hover({
            let dispatch = dispatch.clone();
            move |hovered, window, cx| {
                dispatch.emit(UiEvent::MapHoverChanged { hovered: *hovered }, window, cx);
            }
        })
        .on_scroll_wheel({
            let dispatch = dispatch.clone();
            move |event, window, cx| {
                dispatch.emit(
                    UiEvent::MapScrollWheel {
                        position: event.position,
                        delta_y: f64::from(event.delta.pixel_delta(px(34.0)).y),
                    },
                    window,
                    cx,
                );
            }
        })
        .child(canvas)
        .when_some(props.chrome.airport, |map, airport| {
            let north_right = if props.control_panel.is_some() {
                CONTROL_PANEL_WIDTH + CONTROL_PANEL_INSET * 2.0
            } else {
                px(16.0)
            };
            let show_airport_badge = props
                .traffic_lists
                .as_ref()
                .is_none_or(|lists| lists.departures.is_none());
            map.when(show_airport_badge, |map| {
                map.child(div().absolute().top_3().left_4().child(airport.id.clone()))
            })
            .child(
                div()
                    .absolute()
                    .top_3()
                    .right(north_right)
                    .text_color(rgb(MUTED))
                    .child("↑ N"),
            )
        })
        .when(props.sector.is_none(), |map| {
            map.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(MUTED))
                    .child("Choose a local sector .isc file to view its airport layout."),
            )
        })
        .children(props.traffic_lists.as_ref().and_then(|lists| {
            lists
                .departures
                .as_ref()
                .map(|dep| render_departures_overlay(lists, dep, list_cell_input, dispatch))
        }))
        .children(props.traffic_lists.as_ref().and_then(|lists| {
            lists
                .arrivals
                .as_ref()
                .map(|arr| render_arrivals_overlay(lists, arr, list_cell_input, dispatch))
        }))
        .children(
            props
                .flight_plan
                .as_ref()
                .map(|flight_plan| {
                    let right_offset = if props.transfers_hud.is_some() {
                        TRANSFERS_HUD_WIDTH + px(24.0)
                    } else {
                        px(12.0)
                    };
                    render_flight_plan_overlay(flight_plan, right_offset, dispatch)
                }),
        )
        .children(
            props
                .transfers_hud
                .as_ref()
                .map(|hud| render_transfers_hud(hud, dispatch)),
        )
        .children(
            props
                .control_panel
                .as_ref()
                .map(|panel| render_control_panel(panel, dispatch)),
        )
        .children(
            props
                .menu
                .as_ref()
                .map(|menu| render_context_menu(menu, list_cell_input, dispatch)),
        )
        .children(
            props
                .pushback
                .as_ref()
                .map(|picker| render_pushback_picker(picker, dispatch)),
        )
}

fn map_canvas(
    props: &mut MapWorkspaceViewModel<'_>,
    widgets: WorkspaceWidgets<'_>,
) -> impl IntoElement {
    let sector = props.sector.map(Arc::clone);
    let selected = props.selected;
    let camera = props.camera;
    let map_bounds = props.airport_bounds;
    let airspace = props.airspace;
    let pattern_overlays = std::mem::take(&mut props.pattern_overlays);
    let approach_gates = std::mem::take(&mut props.approach_gates);
    let anchor_paint = props.anchor_paint;
    let selected_aircraft = props.selected_aircraft.cloned();
    let selected_route = props.selected_route.take();
    let traffic_source = props.traffic.take();
    let visibility = props.visibility;
    let has_overlay = props.has_overlay;
    canvas(
        move |bounds, window, _| {
            let previous = widgets.canvas_bounds.replace(bounds);
            if has_overlay && previous != bounds {
                let owner = widgets.owner;
                window.on_next_frame(move |_, cx| cx.notify(owner));
            }
        },
        move |bounds, (), window, cx| {
            let mut layout = widgets.traffic_layout.borrow_mut();
            layout.labels.clear();
            layout.markers.clear();
            let (Some(sector), Some(map_bounds)) = (&sector, map_bounds) else {
                return;
            };
            let airport = &sector.airports[selected];
            let transform = camera.layout(map_bounds, viewport(bounds));
            let project = |position| project_map_point(transform, bounds.origin, position);
            let anchors = anchor_paint.map_or(&[][..], |_| airport_anchors(Some(airport)));
            if airspace.ctr_boundaries {
                airspace::paint_ctr_boundaries(sector, airport, project, window);
            }
            let airport_labels = airport::paint_airport(
                airport,
                anchors,
                anchor_paint.unwrap_or(AnchorPaintMode::Normal),
                project,
                bounds,
                window,
                cx,
            );
            approach_gate::paint_approach_gates(&approach_gates, project, window);
            if airspace.traffic_patterns {
                pattern::paint_traffic_patterns(&pattern_overlays, project, bounds, window);
            }
            if airspace.vfr_points {
                airspace::paint_vfr_points(airport, project, bounds, airport_labels, window, cx);
            }
            if let Some(route) = &selected_route {
                route::paint_route(route, project, bounds, window, cx);
            }
            if let Some(source) = &traffic_source {
                let (required_airport, aircraft) = match source {
                    TrafficSource::Session(session) => (
                        session.state.airport_icao.as_deref(),
                        session.state.aircraft.as_slice(),
                    ),
                    TrafficSource::Scenario(scenario) => (
                        Some(scenario.airport_icao.as_str()),
                        scenario.aircraft.as_slice(),
                    ),
                };
                let traffic =
                    traffic::build_render_items(required_airport, airport, aircraft, visibility);
                aircraft::paint_aircraft(
                    traffic,
                    &mut layout,
                    selected_aircraft.as_ref(),
                    source.transition_altitude_ft(),
                    transform,
                    bounds,
                    window,
                    cx,
                );
            }
        },
    )
    .size_full()
}
