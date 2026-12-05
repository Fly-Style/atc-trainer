use gpui::{div, prelude::*, px, rgb, MouseButton};

use crate::{
    core::route::{
        waypoint_number_label, RouteAnchorRow, RouteBoxProps, RouteLegSpeed, RoutePanelProps,
    },
    ui::{
        theme::{
            AIRCRAFT_SELECTED, ANCHOR_MAIN, BORDER, BUTTON_BG, BUTTON_DISABLED, BUTTON_HOVER,
            MUTED, PANEL, ROUTE_AMBER, SELECTED, TEXT,
        },
        UiDispatcher, UiEvent,
    },
};

const ROUTE_PANEL_WIDTH: f32 = 280.0;
const ROUTE_LIST_MAX_HEIGHT: f32 = 168.0;

pub(crate) fn render_route_panel(
    props: &RoutePanelProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .id("route-panel-overlay")
        .absolute()
        .top_3()
        .right_3()
        .w(px(ROUTE_PANEL_WIDTH))
        .occlude()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_sm()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pb_2()
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT))
                        .truncate()
                        .child(props.callsign.clone()),
                )
                .child(
                    div()
                        .id("close-route-panel")
                        .px_1()
                        .rounded_sm()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(BUTTON_HOVER)).text_color(rgb(TEXT)))
                        .on_click(dispatch.callback(UiEvent::DeselectAircraft))
                        .child("×"),
                ),
        )
        .child(render_route_box(&props.route_box, dispatch))
}

pub(crate) fn render_route_box(props: &RouteBoxProps, dispatch: &UiDispatcher) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(props.header.clone()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(route_action_button(
                    "route-pick",
                    "+ Pick",
                    props.can_edit,
                    props.picking,
                    UiEvent::ToggleRoutePicking,
                    dispatch,
                ))
                .child(route_action_button(
                    "route-undo",
                    "Undo",
                    props.can_undo,
                    false,
                    UiEvent::UndoRouteAnchor,
                    dispatch,
                ))
                .child(route_action_button(
                    "route-clear",
                    "Clear",
                    props.can_clear,
                    false,
                    UiEvent::ClearRoute,
                    dispatch,
                )),
        )
        .child(render_route_list(props))
}

fn route_action_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    active: bool,
    event: UiEvent,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    let (bg, border, text_color) = if active {
        (SELECTED, AIRCRAFT_SELECTED, TEXT)
    } else if enabled {
        (BUTTON_BG, BORDER, TEXT)
    } else {
        (BUTTON_DISABLED, BORDER, MUTED)
    };
    div()
        .id(id)
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .py_1()
        .px_2()
        .rounded_sm()
        .text_xs()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_color(rgb(text_color))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .when(!active, |button| button.hover(|style| style.bg(rgb(BUTTON_HOVER))))
                .on_click(dispatch.callback(event))
        })
        .child(label)
}

fn render_route_list(props: &RouteBoxProps) -> impl IntoElement {
    div()
        .id("route-anchor-list")
        .flex()
        .flex_col()
        .gap_1()
        .max_h(px(ROUTE_LIST_MAX_HEIGHT))
        .overflow_y_scroll()
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .when(props.rows.is_empty(), |list| {
            list.child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(props.empty_hint),
            )
        })
        .children(props.rows.iter().map(render_route_row))
}

fn render_route_row(row: &RouteAnchorRow) -> gpui::Div {
    let speed_color = row.leg_speed.map(|speed| match speed {
        RouteLegSpeed::Main30Kt => ANCHOR_MAIN,
        RouteLegSpeed::Standard15Kt if row.is_current_target => TEXT,
        RouteLegSpeed::Standard15Kt => MUTED,
    });
    let index_label = waypoint_number_label(row.index);
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_sm()
        .text_xs()
        .when(row.is_current_target, |el| el.bg(rgb(SELECTED)))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .w(px(16.0))
                        .flex_shrink_0()
                        .text_color(rgb(if row.is_current_target {
                            AIRCRAFT_SELECTED
                        } else {
                            MUTED
                        }))
                        .child(index_label),
                )
                .child(
                    div()
                        .truncate()
                        .text_color(rgb(TEXT))
                        .child(row.anchor_id.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .flex_shrink_0()
                .when_some(row.leg_speed.zip(speed_color), |el, (speed, color)| {
                    el.child(div().text_color(rgb(color)).child(speed.label()))
                })
                .when(row.is_current_target, |el| {
                    el.child(
                        div()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .bg(rgb(ROUTE_AMBER)),
                    )
                }),
        )
}
