use gpui::{div, prelude::*, px, rgb, FontWeight, Pixels};

use crate::{
    core::{
        flight_plan::{FlightPlanField, FlightPlanOverlayProps, FlightPlanProps, FLIGHT_PLAN_WIDTH},
        workspace::UserIntent,
    },
    ui::{
        theme::{BORDER, MUTED, TEXT},
        widgets::{badge, close_button, empty_note, overlay_shell},
        UiDispatcher,
    },
};

pub(crate) fn render_flight_plan_overlay(
    props: &FlightPlanOverlayProps,
    right_offset: Pixels,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    overlay_shell("flight-plan-strip", FLIGHT_PLAN_WIDTH)
        .absolute()
        .bottom(px(12.0))
        .right(right_offset)
        .max_w_full()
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
                    right
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(fpl.type_and_wake.clone()),
                        )
                        .child(badge(fpl.flight_rules_label(), fpl.flight_rules_tone()))
                })
                .child(close_button(
                    "flight-plan-close",
                    false,
                    dispatch.intent_callback(UserIntent::CloseFlightPlan),
                )),
        )
}

fn render_body(plan: Option<&FlightPlanProps>) -> impl IntoElement {
    let Some(fpl) = plan else {
        return empty_note("Select an aircraft to view its flight plan.");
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

fn summary_field(label: &'static str, field: &FlightPlanField) -> impl IntoElement {
    let value_color = if field.present { TEXT } else { MUTED };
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
                .child(field.text.clone()),
        )
}

fn detail_line(label: &'static str, field: &FlightPlanField, primary_text: bool) -> impl IntoElement {
    let value_color = if primary_text && field.present {
        TEXT
    } else {
        MUTED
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
                .child(field.text.clone()),
        )
}
