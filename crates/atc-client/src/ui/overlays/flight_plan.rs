use atc_shared::aircraft::FlightRuleType;
use gpui::{div, prelude::*, px, rgb, FontWeight, MouseButton, Pixels, SharedString};

use crate::{
    core::flight_plan::{FlightPlanOverlayProps, FlightPlanProps, EMPTY_FIELD, FLIGHT_PLAN_WIDTH},
    ui::{
        theme::{
            AIRCRAFT_SELECTED, ANCHOR_MAIN, BORDER, BUTTON_BG, MUTED, PANEL, PILL_CYAN_BG,
            SELECTED, TEXT,
        },
        UiDispatcher, UiEvent,
    },
};

pub(crate) fn render_flight_plan_overlay(
    props: &FlightPlanOverlayProps,
    right_offset: Pixels,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .id("flight-plan-strip")
        .absolute()
        .bottom(px(12.0))
        .right(right_offset)
        .w(FLIGHT_PLAN_WIDTH)
        .max_w_full()
        .flex()
        .flex_col()
        .occlude()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .child(render_header(props.plan.as_ref(), dispatch))
        .child(render_body(props.plan.as_ref()))
}

fn render_header(plan: Option<&FlightPlanProps>, dispatch: &UiDispatcher) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .min_w_0()
                .child(div().text_xs().text_color(rgb(MUTED)).child("FLIGHT PLAN"))
                .when_some(plan, |row, fpl| {
                    row.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .truncate()
                            .child(fpl.callsign.clone()),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .flex_shrink_0()
                .when_some(plan, |right, fpl| {
                    let (pill_bg, pill_border, pill_text) = match fpl.flight_rules {
                        FlightRuleType::Ifr => (PILL_CYAN_BG, ANCHOR_MAIN, ANCHOR_MAIN),
                        FlightRuleType::Vfr => (SELECTED, AIRCRAFT_SELECTED, AIRCRAFT_SELECTED),
                    };
                    right
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(fpl.type_and_wake.clone()),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded_sm()
                                .border_1()
                                .bg(rgb(pill_bg))
                                .border_color(rgb(pill_border))
                                .text_xs()
                                .text_color(rgb(pill_text))
                                .child(fpl.flight_rules_label()),
                        )
                })
                .child(
                    div()
                        .id("flight-plan-close")
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .cursor_pointer()
                        .hover(|button| button.bg(rgb(BUTTON_BG)).text_color(rgb(TEXT)))
                        .on_click(dispatch.callback(UiEvent::CloseFlightPlan))
                        .child("×"),
                ),
        )
}

fn render_body(plan: Option<&FlightPlanProps>) -> impl IntoElement {
    let Some(fpl) = plan else {
        return div()
            .px_3()
            .py_2()
            .text_xs()
            .text_color(rgb(MUTED))
            .child("Select an aircraft to view its flight plan.");
    };

    div()
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2()
        .child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(summary_field("ADEP", &fpl.adep))
                .child(summary_field("ADES", &fpl.ades))
                .child(summary_field("ALTN", &fpl.altn))
                .child(summary_field("RFL", &fpl.rfl))
                .child(summary_field("STAND", &fpl.stand)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_2()
                .border_t_1()
                .border_color(rgb(BORDER))
                .child(detail_line("ROUTE", &fpl.route, true))
                .child(detail_line("RMK", &fpl.remarks, false)),
        )
}

fn summary_field(label: &'static str, value: &SharedString) -> impl IntoElement {
    let value_color = if value.as_ref() == EMPTY_FIELD {
        MUTED
    } else {
        TEXT
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().text_xs().text_color(rgb(MUTED)).child(label))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(value_color))
                .truncate()
                .child(value.clone()),
        )
}

fn detail_line(label: &'static str, value: &SharedString, primary_text: bool) -> impl IntoElement {
    let value_color = if !primary_text || value.as_ref() == EMPTY_FIELD {
        MUTED
    } else {
        TEXT
    };
    div()
        .flex()
        .items_start()
        .gap_2()
        .text_xs()
        .child(
            div()
                .w(px(44.0))
                .flex_shrink_0()
                .text_color(rgb(MUTED))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(value_color))
                .child(value.clone()),
        )
}
