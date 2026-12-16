mod aircraft;
mod airport;
mod airspace;
mod anchors;
mod approach_gate;
mod pattern;
mod route;
mod vector;

use std::sync::Arc;

use gpui::{canvas, div, prelude::*, px, rgb, FontWeight, MouseButton};

use crate::core::{
    instructor::{
        panel::{CONTROL_PANEL_INSET, CONTROL_PANEL_WIDTH},
        transfer::TRANSFERS_HUD_WIDTH,
    },
    map::{
        anchors::{airport_anchors, AnchorPaintMode},
        camera::{project_map_point, viewport},
    },
    view_model::MapWorkspaceViewModel,
    workspace::{PushbackIntent, UserIntent, VectorIntent},
};

use super::{
    overlays::{
        context_menu::render_context_menu,
        control_panel::render_control_panel,
        flight_plan::render_flight_plan_overlay,
        pushback_picker::render_pushback_picker,
        traffic_lists::render_traffic_list_overlay,
        transfers_hud::render_transfers_hud,
    },
    theme::{MUTED, PANEL, VECTOR_ORANGE},
    UiDispatcher, UiEvent, WorkspaceWidgets,
};

pub(super) fn render_map_area(
    mut props: MapWorkspaceViewModel<'_>,
    widgets: WorkspaceWidgets<'_>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let list_cell_input = widgets.list_cell_input;
    let airborne_input = widgets.airborne_input;
    let vector_badge = props
        .vector_overlay
        .as_ref()
        .map(|overlay| (overlay.badge_position, overlay.badge_text.clone()));
    let canvas = map_canvas(&mut props, widgets);

    let map = bind_map_pointer_handlers(
        div()
            .id("airport-map")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden(),
        &props.chrome,
        dispatch,
    )
    .child(canvas);

    attach_map_overlays(
        map,
        &props,
        vector_badge,
        list_cell_input,
        airborne_input,
        dispatch,
    )
}

fn bind_map_pointer_handlers(
    container: gpui::Stateful<gpui::Div>,
    chrome: &crate::core::view_model::MapChromeProps<'_>,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    container
        .on_mouse_down(MouseButton::Left, {
            let dispatch = dispatch.clone();
            move |event, window, cx| {
                dispatch.emit(
                    UiEvent::MapMouseDown {
                        position: event.position,
                        button: event.button,
                        control_pressed: event.modifiers.control,
                    },
                    window,
                    cx,
                );
            }
        })
        .when(chrome.allow_aircraft_menu, |map| {
            let dispatch = dispatch.clone();
            map.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                dispatch.emit(
                    UiEvent::MapMouseDown {
                        position: event.position,
                        button: event.button,
                        control_pressed: event.modifiers.control,
                    },
                    window,
                    cx,
                );
            })
        })
        .when(chrome.picking_pushback, |map| {
            let dispatch = dispatch.clone();
            map.on_mouse_down_out(move |_, window, cx| {
                dispatch.emit_intent(UserIntent::Pushback(PushbackIntent::Cancel), window, cx);
            })
        })
        .when(chrome.picking_landing, |map| {
            let dispatch = dispatch.clone();
            map.on_mouse_down_out(move |_, window, cx| {
                dispatch.emit_intent(UserIntent::CancelLanding, window, cx);
            })
        })
        .when(chrome.vectoring_heading, |map| {
            let dispatch = dispatch.clone();
            map.on_mouse_down_out(move |_, window, cx| {
                dispatch.emit_intent(UserIntent::Vector(VectorIntent::Cancel), window, cx);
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
                        control_pressed: event.modifiers.control,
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
}

fn attach_map_overlays(
    map: gpui::Stateful<gpui::Div>,
    props: &MapWorkspaceViewModel<'_>,
    vector_badge: Option<(gpui::Point<gpui::Pixels>, gpui::SharedString)>,
    list_cell_input: Option<&gpui::Entity<super::text_input::TextInput>>,
    airborne_input: Option<&gpui::Entity<super::text_input::TextInput>>,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    map.when_some(props.chrome.airport, |map, airport| {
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
            .map(|dep| render_traffic_list_overlay(dep, lists.read_only, list_cell_input, dispatch))
    }))
    .children(props.traffic_lists.as_ref().and_then(|lists| {
        lists
            .arrivals
            .as_ref()
            .map(|arr| render_traffic_list_overlay(arr, lists.read_only, list_cell_input, dispatch))
    }))
    .children(props.flight_plan.as_ref().map(|flight_plan| {
        let right_offset = if props.transfers_hud.is_some() {
            TRANSFERS_HUD_WIDTH + px(24.0)
        } else {
            px(12.0)
        };
        render_flight_plan_overlay(flight_plan, right_offset, dispatch)
    }))
    .children(
        props
            .transfers_hud
            .as_ref()
            .map(|hud| render_transfers_hud(hud, dispatch)),
    )
    .children(vector_badge.map(|(position, text)| {
        div()
            .absolute()
            .left(position.x)
            .top(position.y)
            .px_2()
            .py(px(3.0))
            .rounded_sm()
            .border_1()
            .border_color(rgb(VECTOR_ORANGE))
            .bg(rgb(PANEL))
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(VECTOR_ORANGE))
            .child(text)
    }))
    .children(
        props
            .control_panel
            .as_ref()
            .map(|panel| render_control_panel(panel, airborne_input, dispatch)),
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
    let vector_overlay = props.vector_overlay.take();
    let traffic = std::mem::take(&mut props.traffic);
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
                airspace::paint_ctr_boundaries(airport, project, window);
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
            if !traffic.is_empty() {
                let viewport = aircraft::AircraftPaintViewport { transform, bounds };
                aircraft::paint_aircraft(
                    traffic,
                    &mut layout,
                    selected_aircraft.as_ref(),
                    &viewport,
                    window,
                    cx,
                );
            }
            if let Some(overlay) = &vector_overlay {
                vector::paint_heading_vector(overlay, bounds, window);
            }
        },
    )
    .size_full()
}
