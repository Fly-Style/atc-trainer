use gpui::{div, prelude::*, px, rgb, FontWeight, MouseButton, SharedString};

use crate::{
    core::student::runways::{RunwayPickerProps, RunwayUse, RUNWAY_PICKER_WIDTH},
    ui::{
        theme::{
            AIRCRAFT_SELECTED, ANCHOR_MAIN, BORDER, BUTTON_BG, BUTTON_HOVER, MUTED, PANEL,
            PILL_CYAN_BG, SELECTED, TEXT,
        },
        UiDispatcher, UiEvent,
    },
};

pub(crate) fn render_runway_picker(
    props: &RunwayPickerProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .id("runway-in-use-popover")
        .absolute()
        .top_full()
        .left_0()
        .mt_1()
        .w(RUNWAY_PICKER_WIDTH)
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
            move |_, window, cx| dispatch.emit(UiEvent::DismissRunwayPicker, window, cx)
        })
        .child(render_header(props.header.clone(), dispatch))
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

fn render_header(header: SharedString, dispatch: &UiDispatcher) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .truncate()
                .child(header),
        )
        .child(
            div()
                .id("runway-picker-close")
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
                .on_click(dispatch.callback(UiEvent::DismissRunwayPicker))
                .child("×"),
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
            list.child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("No runways published for this airport."),
            )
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
                            (SELECTED, AIRCRAFT_SELECTED),
                            row.name.clone(),
                            RunwayUse::Dep,
                            dispatch,
                        ))
                        .child(toggle_pill(
                            ("rwy-arr", row.index),
                            "ARR",
                            row.arr_active,
                            (PILL_CYAN_BG, ANCHOR_MAIN),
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
    active_colors: (u32, u32),
    runway: SharedString,
    kind: RunwayUse,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let base = div()
        .id(id)
        .w(px(44.0))
        .py(px(2.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .text_xs()
        .cursor_pointer()
        .on_click(dispatch.callback(UiEvent::ToggleActiveRunway { runway, kind }))
        .child(label);

    if active {
        let (bg, accent) = active_colors;
        base.bg(rgb(bg))
            .border_color(rgb(accent))
            .text_color(rgb(accent))
            .font_weight(FontWeight::SEMIBOLD)
    } else {
        base.bg(rgb(BUTTON_BG))
            .border_color(rgb(BORDER))
            .text_color(rgb(MUTED))
            .hover(|button| button.bg(rgb(BUTTON_HOVER)).text_color(rgb(TEXT)))
    }
}
