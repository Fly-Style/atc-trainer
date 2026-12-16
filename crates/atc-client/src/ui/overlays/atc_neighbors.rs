use gpui::{div, prelude::*, px, rgb, Entity, FontWeight, SharedString};

use crate::{
    core::{
        instructor::transfer::{
            AtcNeighborGroup, AtcNeighborRow, AtcNeighborsPopoverProps, ATC_NEIGHBORS_WIDTH,
        },
        workspace::{AtcNeighborsIntent, UserIntent},
    },
    ui::{
        text_input::TextInput,
        theme::{AIRCRAFT_SELECTED, BORDER, LIST_ROW_HOVER, MUTED, SELECTED, TEXT},
        widgets::{empty_note, overlay_shell, popover_header},
        UiDispatcher,
    },
};

pub(crate) fn render_atc_neighbors_popover(
    props: &AtcNeighborsPopoverProps,
    filter_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    overlay_shell("atc-neighbors-popover", ATC_NEIGHBORS_WIDTH)
        .absolute()
        .top_full()
        .left_0()
        .mt_1()
        .shadow_md()
        .on_mouse_down_out({
            let dispatch = dispatch.clone();
            move |_, window, cx| {
                dispatch.emit_intent(
                    UserIntent::AtcNeighbors(AtcNeighborsIntent::Dismiss),
                    window,
                    cx,
                )
            }
        })
        .child(popover_header(
            props.header.clone(),
            "atc-neighbors-close",
            dispatch.intent_callback(UserIntent::AtcNeighbors(AtcNeighborsIntent::Dismiss)),
        ))
        .child(render_rows(props, dispatch))
        .when_some(filter_input, |popover, input| {
            popover.child(
                div()
                    .px_2()
                    .py_2()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .text_xs()
                    .child(input.clone()),
            )
        })
}

fn render_rows(props: &AtcNeighborsPopoverProps, dispatch: &UiDispatcher) -> impl IntoElement {
    let mut prev_group: Option<AtcNeighborGroup> = None;
    let empty_label = if props.has_filter {
        "No matching [ATC] stations."
    } else {
        "No [ATC] stations available."
    };

    div()
        .id("atc-neighbors-rows")
        .flex()
        .flex_col()
        .max_h(px(240.0))
        .overflow_y_scroll()
        .py_1()
        .when(props.rows.is_empty(), |list| {
            list.child(empty_note(empty_label))
        })
        .children(props.rows.iter().enumerate().map(|(index, row)| {
            let group_break = prev_group.is_some_and(|prev| prev != row.group);
            prev_group = Some(row.group);
            render_station_row(index, row, group_break, dispatch)
        }))
}

fn render_station_row(
    index: usize,
    row: &AtcNeighborRow,
    group_break: bool,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let callsign_color = if row.locked_by_student {
        MUTED
    } else if row.active {
        AIRCRAFT_SELECTED
    } else {
        TEXT
    };
    let indicator = if row.locked_by_student {
        "STU"
    } else if row.active {
        "✓"
    } else {
        "—"
    };
    let indicator_color = if row.active { AIRCRAFT_SELECTED } else { MUTED };

    div()
        .id(("atc-neighbor-row", index))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_1()
        .when(group_break, |el| {
            el.mt_1().pt(px(5.0)).border_t_1().border_color(rgb(BORDER))
        })
        .when(row.active, |el| el.bg(rgb(SELECTED)))
        .when(!row.locked_by_student, |el| {
            el.cursor_pointer()
                .when(!row.active, |el| {
                    el.hover(|style| style.bg(rgb(LIST_ROW_HOVER)))
                })
                .on_click(dispatch.intent_callback(UserIntent::AtcNeighbors(
                    AtcNeighborsIntent::ToggleEmulated(row.callsign.clone()),
                )))
        })
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .when(row.active, |el| el.font_weight(FontWeight::SEMIBOLD))
                        .text_color(rgb(callsign_color))
                        .truncate()
                        .child(SharedString::new(row.callsign.as_str())),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(row.frequency_mhz.clone()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(indicator_color))
                .child(indicator),
        )
}
