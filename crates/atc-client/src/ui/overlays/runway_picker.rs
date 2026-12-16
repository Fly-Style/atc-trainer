use gpui::{div, prelude::*, px, rgb, FontWeight, SharedString};

use crate::{
    core::{
        student::runways::{RunwayPickerProps, RunwayUse, RUNWAY_PICKER_WIDTH},
        workspace::UserIntent,
        UiTone,
    },
    ui::{
        theme::{BORDER, MUTED, TEXT},
        widgets::{action_button, empty_note, overlay_shell, popover_header, ButtonSize},
        UiDispatcher,
    },
};

pub(crate) fn render_runway_picker(
    props: &RunwayPickerProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    overlay_shell("runway-in-use-popover", RUNWAY_PICKER_WIDTH)
        .absolute()
        .top_full()
        .left_0()
        .mt_1()
        .shadow_md()
        .on_mouse_down_out({
            let dispatch = dispatch.clone();
            move |_, window, cx| dispatch.emit_intent(UserIntent::DismissRunwayPicker, window, cx)
        })
        .child(popover_header(
            props.header.clone(),
            "runway-picker-close",
            dispatch.intent_callback(UserIntent::DismissRunwayPicker),
        ))
        .child(render_rows(props, dispatch))
        .child(
            div()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(rgb(BORDER))
                .text_xs()
                .text_color(rgb(MUTED))
                .child(props.footer.clone()),
        )
}

fn render_rows(props: &RunwayPickerProps, dispatch: &UiDispatcher) -> impl IntoElement {
    div()
        .id("runway-picker-rows")
        .flex()
        .flex_col()
        .max_h(px(260.0))
        .overflow_y_scroll()
        .py_1()
        .when(props.rows.is_empty(), |list| {
            list.child(empty_note("No runways published for this airport."))
        })
        .children(props.rows.iter().map(|row| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_1()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(
                            div()
                                .w(px(38.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_sm()
                                .text_color(rgb(TEXT))
                                .child(row.name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(row.course.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(toggle_pill(
                            ("rwy-dep", row.index),
                            "DEP",
                            row.dep_active,
                            UiTone::Active,
                            row.name.clone(),
                            RunwayUse::Dep,
                            dispatch,
                        ))
                        .child(toggle_pill(
                            ("rwy-arr", row.index),
                            "ARR",
                            row.arr_active,
                            UiTone::Info,
                            row.name.clone(),
                            RunwayUse::Arr,
                            dispatch,
                        )),
                )
        }))
}

fn toggle_pill(
    id: (&'static str, usize),
    label: &'static str,
    active: bool,
    active_tone: UiTone,
    runway: SharedString,
    kind: RunwayUse,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    action_button(
        id,
        label,
        if active { active_tone } else { UiTone::Muted },
        true,
        ButtonSize::Compact,
        false,
        dispatch.intent_callback(UserIntent::ToggleActiveRunway { runway, kind }),
    )
    .w(px(44.0))
    .when(active, |el| el.font_weight(FontWeight::SEMIBOLD))
}
