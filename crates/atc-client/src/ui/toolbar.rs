use gpui::{deferred, div, prelude::*, px, rgb, Entity, FontWeight, MouseButton, SharedString};

use crate::core::{
    flight_plan::FlightPlanButtonProps,
    instructor::transfer::{
        AtcNeighborsButtonProps, AtcNeighborsPopoverProps, TransfersButtonProps,
    },
    lists::{ListToggleButtonProps, TrafficListKind},
    map::airspace::{
        AirspaceLayer, AirspaceMenuButtonProps, AirspaceMenuPopoverProps, AIRSPACE_MENU_WIDTH,
    },
    student::runways::{RunwayButtonProps, RunwayPickerProps},
    view_model::{
        HostBannerProps, RoleBadgeProps, RoleBadgeTone, ScenarioBarProps, StudentBannerProps,
        ToolbarProps,
    },
};

use super::{
    overlays::{
        atc_neighbors::render_atc_neighbors_popover, runway_picker::render_runway_picker,
    },
    text_input::TextInput,
    theme::{
        toolbar_button, AIRCRAFT_SELECTED, ANCHOR_MAIN, BORDER, BUTTON_BG, BUTTON_HOVER,
        CTR_BOUNDARY, HINT_AMBER_BG, LIST_ROW_HOVER, MUTED, PANEL, PATTERN_CIRCUIT, PILL_CYAN_BG,
        ROUTE_AMBER, SELECTED, TEXT, VFR_POINT,
    },
    UiDispatcher, UiEvent,
};

pub(super) fn render_toolbar(
    props: &ToolbarProps<'_>,
    atc_filter_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .h(px(43.0))
        .flex_shrink_0()
        .bg(rgb(PANEL))
        .border_b_1()
        .border_color(rgb(BORDER))
        .when_some(props.open, |bar, enabled| {
            bar.child(
                toolbar_button("open-sector", "Open Sector…")
                    .when(!enabled, |button| button.text_color(rgb(MUTED)))
                    .when(enabled, |button| {
                        button.on_click(dispatch.callback(UiEvent::OpenSector))
                    }),
            )
        })
        .when_some(props.file_name, |bar, name| {
            let has_left_controls = props.role_badge.is_some()
                || props.position_label.is_some()
                || props.runway_button.is_some()
                || props.atc_neighbors_button.is_some()
                || props.transfers_button.is_some();
            bar.child(
                div()
                    .when(!has_left_controls, |label| label.flex_1())
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(MUTED))
                    .child(name.clone()),
            )
            .when_some(props.role_badge.as_ref(), |bar, badge| {
                bar.child(render_role_badge(badge))
            })
            .when_some(props.position_label.as_ref(), |bar, position| {
                bar.child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child(position.clone()),
                )
            })
            .when_some(props.runway_button.as_ref(), |bar, button| {
                bar.child(render_runway_control(
                    button,
                    props.runway_picker.as_ref(),
                    dispatch,
                ))
            })
            .when_some(props.atc_neighbors_button.as_ref(), |bar, button| {
                bar.child(render_atc_neighbors_control(
                    button,
                    props.atc_neighbors_popover.as_ref(),
                    atc_filter_input,
                    dispatch,
                ))
            })
            .when_some(props.transfers_button.as_ref(), |bar, button| {
                bar.child(render_transfers_toggle_button(button, dispatch))
            })
            .when(has_left_controls, |bar| {
                bar.child(div().flex_1().min_w_0())
            })
            .when_some(props.list_buttons.as_ref(), |bar, buttons| {
                bar.children(
                    buttons
                        .iter()
                        .map(|button| render_list_toggle_button(button, dispatch)),
                )
            })
            .when_some(props.flight_plan_button, |bar, button| {
                bar.child(render_flight_plan_toggle_button(button, dispatch))
            })
            .when_some(props.airspace_button.as_ref(), |bar, button| {
                bar.child(render_airspace_menu_control(
                    button,
                    props.airspace_popover.as_ref(),
                    dispatch,
                ))
            })
            .child(
                toolbar_button("fit", "Fit Airport")
                    .on_click(dispatch.callback(UiEvent::FitAirport)),
            )
        })
        .when_some(props.host.as_ref(), |bar, host| {
            bar.child(
                toolbar_button("host-session", host.label)
                    .when(!host.enabled, |button| button.text_color(rgb(MUTED)))
                    .when(host.enabled, |button| {
                        button.on_click(dispatch.callback(UiEvent::HostSession))
                    }),
            )
        })
        .when(props.join, |bar| {
            bar.child(
                toolbar_button("join-student", "Join as Student")
                    .on_click(dispatch.callback(UiEvent::ShowJoinForm)),
            )
        })
}

fn banner() -> gpui::Div {
    div()
        .px_3()
        .py_2()
        .flex_shrink_0()
        .bg(rgb(PANEL))
        .border_b_1()
        .border_color(rgb(BORDER))
}

pub(super) fn render_scenario_bar(
    props: &ScenarioBarProps,
    dispatch: &UiDispatcher,
) -> gpui::Div {
    banner()
        .flex()
        .items_center()
        .gap_3()
        .child(
            toolbar_button("load-scenario", "Load Scenario…").when(props.enabled, |button| {
                button.on_click(dispatch.callback(UiEvent::LoadScenario))
            }),
        )
        .when_some(props.summary.as_ref(), |row, summary| {
            row.child(div().flex_1().min_w_0().truncate().child(summary.clone()))
                .when(props.enabled, |row| {
                    row.child(
                        toolbar_button("clear-scenario", "Clear Scenario")
                            .on_click(dispatch.callback(UiEvent::ClearScenario)),
                    )
                })
        })
}

pub(super) fn render_host_banner(
    props: &HostBannerProps<'_>,
    dispatch: &UiDispatcher,
) -> gpui::Div {
    banner()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(div().text_color(rgb(MUTED)).child("HOSTING"))
                .child(div().text_color(rgb(MUTED)).child(props.summary.clone()))
                .when_some(props.student_label.as_ref(), |row, student| {
                    row.child(div().text_color(rgb(TEXT)).child(student.clone()))
                })
                .child(div().child(props.address.clone()))
                .child(
                    toolbar_button("copy-address", "Copy Address")
                        .on_click(dispatch.callback(UiEvent::CopyAddress)),
                )
                .child(div().text_color(rgb(MUTED)).child("Student join:"))
                .child(div().child(props.join_string.clone()))
                .child(
                    toolbar_button("copy-join", "Copy Join String")
                        .on_click(dispatch.callback(UiEvent::CopyInvitation)),
                ),
        )
        .when_some(props.metar.as_ref(), |bar, metar| {
            bar.child(render_metar_strip(metar))
        })
}

pub(super) fn render_student_banner(props: &StudentBannerProps) -> gpui::Div {
    banner()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .text_xs()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .flex_1()
                .min_w_0()
                .when_some(props.metar.as_ref(), |row, metar| {
                    row.child(div().flex_shrink_0().text_color(rgb(MUTED)).child("METAR"))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(TEXT))
                                .child(metar.clone()),
                        )
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(rgb(MUTED))
                .child(props.status_summary.clone()),
        )
}

fn render_metar_strip(metar: &SharedString) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .text_xs()
        .child(div().flex_shrink_0().text_color(rgb(MUTED)).child("METAR"))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(rgb(TEXT))
                .child(metar.clone()),
        )
}

fn render_role_badge(badge: &RoleBadgeProps) -> impl IntoElement {
    let (bg, border, text) = match badge.tone {
        RoleBadgeTone::Student => (SELECTED, AIRCRAFT_SELECTED, AIRCRAFT_SELECTED),
        RoleBadgeTone::Instructor => (HINT_AMBER_BG, ROUTE_AMBER, ROUTE_AMBER),
    };
    div()
        .flex_shrink_0()
        .px_2()
        .py(px(2.0))
        .rounded_sm()
        .border_1()
        .bg(rgb(bg))
        .border_color(rgb(border))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(text))
        .child(badge.label)
}

fn render_flight_plan_toggle_button(
    button: FlightPlanButtonProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .id("toggle-flight-plan")
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .cursor_pointer()
        .when(button.open, |el| {
            el.bg(rgb(SELECTED))
                .border_color(rgb(AIRCRAFT_SELECTED))
                .text_color(rgb(AIRCRAFT_SELECTED))
        })
        .when(!button.open, |el| {
            el.bg(rgb(BUTTON_BG))
                .border_color(rgb(BORDER))
                .text_color(rgb(TEXT))
                .hover(|style| style.bg(rgb(BUTTON_HOVER)))
        })
        .on_click(dispatch.callback(UiEvent::ToggleFlightPlan))
        .child("FPL")
}

fn render_airspace_menu_control(
    button: &AirspaceMenuButtonProps,
    popover: Option<&AirspaceMenuPopoverProps>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let toggle_id = if button.open {
        "airspace-menu-toggle-open"
    } else {
        "airspace-menu-toggle-closed"
    };
    let highlighted = button.open || button.active_count > 0;
    let toggle = div()
        .id(toggle_id)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .cursor_pointer()
        .when(highlighted, |el| {
            el.bg(rgb(PILL_CYAN_BG))
                .border_color(rgb(ANCHOR_MAIN))
                .text_color(rgb(ANCHOR_MAIN))
        })
        .when(!highlighted, |el| {
            el.bg(rgb(BUTTON_BG))
                .border_color(rgb(BORDER))
                .text_color(rgb(MUTED))
                .hover(|style| style.bg(rgb(BUTTON_HOVER)).text_color(rgb(TEXT)))
        })
        .when(!button.open, |el| {
            el.on_click(dispatch.callback(UiEvent::ToggleAirspaceMenu))
        })
        .child(button.label.clone());

    div()
        .relative()
        .flex_shrink_0()
        .child(toggle)
        .when_some(popover, |wrapper, props| {
            wrapper.child(
                deferred(render_airspace_menu_popover(props, dispatch)).with_priority(1),
            )
        })
}

fn render_airspace_menu_popover(
    props: &AirspaceMenuPopoverProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .id("airspace-layers-popover")
        .absolute()
        .top_full()
        .right_0()
        .mt_1()
        .w(AIRSPACE_MENU_WIDTH)
        .flex()
        .flex_col()
        .occlude()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .shadow_md()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .on_mouse_down_out({
            let dispatch = dispatch.clone();
            move |_, window, cx| dispatch.emit(UiEvent::DismissAirspaceMenu, window, cx)
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(rgb(BORDER))
                .text_xs()
                .text_color(rgb(MUTED))
                .child("AIRPORT LAYERS"),
        )
        .child(
            div().flex().flex_col().py_1().children(
                props.rows.iter().enumerate().map(|(index, row)| {
                    let accent = match row.layer {
                        AirspaceLayer::CtrBoundaries => CTR_BOUNDARY,
                        AirspaceLayer::VfrPoints => VFR_POINT,
                        AirspaceLayer::TrafficPatterns => PATTERN_CIRCUIT,
                    };
                    div()
                        .id(("airspace-layer-row", index))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .py(px(6.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(LIST_ROW_HOVER)))
                        .on_click(dispatch.callback(UiEvent::ToggleAirspaceLayer(row.layer)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(34.0))
                                        .px_1()
                                        .py(px(1.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_sm()
                                        .border_1()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .when(row.active, |el| {
                                            el.bg(rgb(BUTTON_BG))
                                                .border_color(rgb(accent))
                                                .text_color(rgb(accent))
                                        })
                                        .when(!row.active, |el| {
                                            el.bg(rgb(BUTTON_BG))
                                                .border_color(rgb(BORDER))
                                                .text_color(rgb(MUTED))
                                        })
                                        .child(row.code),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(if row.active { TEXT } else { MUTED }))
                                        .child(row.label),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(if row.active { accent } else { MUTED }))
                                .child(if row.active { "●" } else { "○" }),
                        )
                }),
            ),
        )
}

fn render_list_toggle_button(
    button: &ListToggleButtonProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let id = match button.kind {
        TrafficListKind::Departures => "toggle-dep-list",
        TrafficListKind::Arrivals => "toggle-arr-list",
    };
    div()
        .id(id)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .cursor_pointer()
        .when(button.open, |el| {
            el.bg(rgb(SELECTED))
                .border_color(rgb(AIRCRAFT_SELECTED))
                .text_color(rgb(AIRCRAFT_SELECTED))
        })
        .when(!button.open, |el| {
            el.bg(rgb(BUTTON_BG))
                .border_color(rgb(BORDER))
                .text_color(rgb(TEXT))
                .hover(|style| style.bg(rgb(BUTTON_HOVER)))
        })
        .on_click(dispatch.callback(UiEvent::ToggleTrafficList(button.kind)))
        .child(button.label.clone())
}

fn render_runway_control(
    button: &RunwayButtonProps,
    picker: Option<&RunwayPickerProps>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let toggle_id = if button.open {
        "runway-picker-toggle-open"
    } else {
        "runway-picker-toggle-closed"
    };
    let toggle = div()
        .id(toggle_id)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .cursor_pointer()
        .when(button.open || button.has_active, |el| {
            el.bg(rgb(PILL_CYAN_BG))
                .border_color(rgb(ANCHOR_MAIN))
                .text_color(rgb(ANCHOR_MAIN))
        })
        .when(!(button.open || button.has_active), |el| {
            el.bg(rgb(BUTTON_BG))
                .border_color(rgb(BORDER))
                .text_color(rgb(MUTED))
                .hover(|style| style.bg(rgb(BUTTON_HOVER)).text_color(rgb(TEXT)))
        })
        .when(!button.open, |el| {
            el.on_click(dispatch.callback(UiEvent::ToggleRunwayPicker))
        })
        .child(button.label.clone());

    div()
        .relative()
        .flex_shrink_0()
        .child(toggle)
        .when_some(picker, |wrapper, props| {
            wrapper.child(deferred(render_runway_picker(props, dispatch)).with_priority(1))
        })
}

fn render_atc_neighbors_control(
    button: &AtcNeighborsButtonProps,
    popover: Option<&AtcNeighborsPopoverProps>,
    filter_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let toggle_id = if button.open {
        "atc-neighbors-toggle-open"
    } else {
        "atc-neighbors-toggle-closed"
    };
    let highlighted = button.open || button.active_count > 0;
    let toggle = div()
        .id(toggle_id)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .cursor_pointer()
        .when(highlighted, |el| {
            el.bg(rgb(SELECTED))
                .border_color(rgb(AIRCRAFT_SELECTED))
                .text_color(rgb(AIRCRAFT_SELECTED))
        })
        .when(!highlighted, |el| {
            el.bg(rgb(BUTTON_BG))
                .border_color(rgb(BORDER))
                .text_color(rgb(MUTED))
                .hover(|style| style.bg(rgb(BUTTON_HOVER)).text_color(rgb(TEXT)))
        })
        .when(!button.open, |el| {
            el.on_click(dispatch.callback(UiEvent::ToggleAtcNeighbors))
        })
        .child(button.label.clone());

    div()
        .relative()
        .flex_shrink_0()
        .child(toggle)
        .when_some(popover, |wrapper, props| {
            wrapper.child(
                deferred(render_atc_neighbors_popover(props, filter_input, dispatch))
                    .with_priority(1),
            )
        })
}

fn render_transfers_toggle_button(
    button: &TransfersButtonProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let highlighted = button.open || button.pending_count > 0;
    div()
        .id("toggle-transfers-hud")
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .cursor_pointer()
        .when(highlighted, |el| {
            el.bg(rgb(PILL_CYAN_BG))
                .border_color(rgb(ANCHOR_MAIN))
                .text_color(rgb(ANCHOR_MAIN))
        })
        .when(!highlighted, |el| {
            el.bg(rgb(BUTTON_BG))
                .border_color(rgb(BORDER))
                .text_color(rgb(TEXT))
                .hover(|style| style.bg(rgb(BUTTON_HOVER)))
        })
        .on_click(dispatch.callback(UiEvent::ToggleTransfersHud))
        .child(button.label.clone())
}
