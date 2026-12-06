use gpui::{deferred, div, prelude::*, px, rgb};

use crate::core::{
    lists::{ListToggleButtonProps, TrafficListKind},
    runways::{RunwayButtonProps, RunwayPickerProps},
    view_model::{HostBannerProps, ScenarioBarProps, StudentBannerProps, ToolbarProps},
};

use super::{
    overlays::runway_picker::render_runway_picker,
    theme::{
        toolbar_button, AIRCRAFT_SELECTED, ANCHOR_MAIN, BORDER, BUTTON_BG, BUTTON_HOVER, MUTED,
        PANEL, PILL_CYAN_BG, SELECTED, TEXT,
    },
    UiDispatcher, UiEvent,
};

pub(super) fn render_toolbar(props: &ToolbarProps<'_>, dispatch: &UiDispatcher) -> gpui::Div {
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
            let has_runway_button = props.runway_button.is_some();
            bar.child(
                div()
                    .when(!has_runway_button, |label| label.flex_1())
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(MUTED))
                    .child(name.clone()),
            )
            .when_some(props.runway_button.as_ref(), |bar, button| {
                bar.child(render_runway_control(
                    button,
                    props.runway_picker.as_ref(),
                    dispatch,
                ))
                .child(div().flex_1().min_w_0())
            })
            .when_some(props.list_buttons.as_ref(), |bar, buttons| {
                bar.children(
                    buttons
                        .iter()
                        .map(|button| render_list_toggle_button(button, dispatch)),
                )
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
    props: &ScenarioBarProps<'_>,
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
        .when_some(props.summary, |row, summary| {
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
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(div().text_color(rgb(MUTED)).child("HOSTING"))
        .child(div().text_color(rgb(MUTED)).child(props.summary.clone()))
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
        )
}

pub(super) fn render_student_banner(props: &StudentBannerProps<'_>) -> gpui::Div {
    banner().text_color(rgb(MUTED)).child(props.summary.clone())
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
