use gpui::{div, prelude::*, px, rgb};

use crate::core::view_model::{
    HostBannerProps, ScenarioBarProps, StudentBannerProps, ToolbarProps,
};

use super::{
    theme::{toolbar_button, BORDER, MUTED, PANEL},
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
            bar.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(MUTED))
                    .child(name.clone()),
            )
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
