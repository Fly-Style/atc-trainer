use atc_shared::ids::AircraftId;
use gpui::{
    deferred, div, prelude::*, px, rgb, Entity, FontWeight, MouseButton, Pixels, SharedString,
};

use crate::{
    core::{
        lists::{
            ActiveListCellEditor, ListCell, ListCellTone, ListColumnId, ListFilter,
            TrafficListKind, TrafficListPanelProps, TrafficListRow, CELL_EDITOR_WIDTH_PX,
        },
        student::marks::CellEditorBodyProps,
        workspace::{ListIntent, UserIntent},
        UiTone,
    },
    ui::{
        text_input::TextInput,
        theme::{
            control_accent_rgb, AIRCRAFT_SELECTED, ANCHOR_MAIN, BORDER, BUTTON_BG, BUTTON_HOVER,
            HINT_AMBER_BG, LIST_HEADER_BG, LIST_ROW_BORDER, LIST_ROW_HOVER, MUTED, ROUTE_AMBER,
            SELECTED, SID_MISMATCH_CORAL, TEXT,
        },
        widgets::{
            action_button, auto_overlay_shell, badge, close_button, empty_note, overlay_shell,
            ButtonSize,
        },
        UiDispatcher, UiEvent,
    },
};

pub(crate) fn render_traffic_list_overlay(
    panel: &TrafficListPanelProps,
    read_only: bool,
    cell_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let (shell_id, open_above) = match panel.kind {
        TrafficListKind::Departures => ("departures-overlay", false),
        TrafficListKind::Arrivals => ("arrivals-overlay", true),
    };
    let shell = auto_overlay_shell(shell_id)
        .absolute()
        .left(px(12.0))
        .shadow_md();
    let positioned = if open_above {
        shell.bottom(px(12.0))
    } else {
        shell.top(px(12.0))
    };

    positioned
        .child(render_list_header(panel, read_only, dispatch))
        .when(!panel.collapsed, |container| {
            container
                .when_some(panel.edit_hint.as_ref(), |container, text| {
                    container.child(render_edit_hint(text.clone()))
                })
                .child(render_columns_header(&panel.columns))
                .child(render_list_rows(panel, dispatch))
        })
        .when_some(panel.active_editor.as_ref(), |container, editor| {
            container.child(
                deferred(render_cell_editor(
                    editor,
                    cell_input,
                    open_above,
                    dispatch,
                ))
                .with_priority(1),
            )
        })
}

fn list_tag(kind: TrafficListKind) -> &'static str {
    match kind {
        TrafficListKind::Departures => "dep",
        TrafficListKind::Arrivals => "arr",
    }
}

fn render_list_header(
    panel: &TrafficListPanelProps,
    read_only: bool,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let tag = list_tag(panel.kind);
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px_2()
        .py(px(5.0))
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child(panel.title.clone()),
                )
                .when(read_only, |bar| bar.child(badge("READ-ONLY", UiTone::Info))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(filter_pill(
                    (tag, 0usize),
                    "ALL",
                    panel.filter == ListFilter::All,
                    panel.kind,
                    ListFilter::All,
                    dispatch,
                ))
                .child(filter_pill(
                    (tag, 1usize),
                    "MINE",
                    panel.filter == ListFilter::Mine,
                    panel.kind,
                    ListFilter::Mine,
                    dispatch,
                ))
                .child(header_icon_button(
                    (tag, 2usize),
                    if panel.collapsed { "▸" } else { "▾" },
                    UserIntent::List(ListIntent::ToggleCollapsed(panel.kind)),
                    dispatch,
                ))
                .child(close_button(
                    (tag, 3usize),
                    true,
                    dispatch.intent_callback(UserIntent::List(ListIntent::Close(panel.kind))),
                )),
        )
}

fn filter_pill(
    id: (&'static str, usize),
    label: &'static str,
    active: bool,
    kind: TrafficListKind,
    filter: ListFilter,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let tone = if active {
        UiTone::Active
    } else {
        UiTone::Muted
    };
    action_button(
        id,
        label,
        tone,
        true,
        ButtonSize::Compact,
        false,
        dispatch.intent_callback(UserIntent::List(ListIntent::SetFilter { kind, filter })),
    )
    .when(active, |pill| pill.font_weight(FontWeight::SEMIBOLD))
}

fn header_icon_button(
    id: (&'static str, usize),
    label: &'static str,
    intent: UserIntent,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(18.0))
        .h(px(18.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .text_xs()
        .text_color(rgb(MUTED))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(BUTTON_BG)).text_color(rgb(TEXT)))
        .on_click(dispatch.intent_callback(intent))
        .child(label)
}

fn render_edit_hint(hint: SharedString) -> impl IntoElement {
    div()
        .px_2()
        .py(px(3.0))
        .border_b_1()
        .border_color(rgb(BORDER))
        .bg(rgb(HINT_AMBER_BG))
        .text_xs()
        .text_color(rgb(ROUTE_AMBER))
        .child(hint)
}

fn render_columns_header(columns: &[ListColumnId]) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .px(px(6.0))
        .py(px(3.0))
        .bg(rgb(LIST_HEADER_BG))
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(div().w(px(5.0)).flex_shrink_0())
        .children(columns.iter().copied().map(|col| {
            div()
                .w(col.width())
                .flex_shrink_0()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .truncate()
                .child(col.label())
        }))
}

fn render_list_rows(panel: &TrafficListPanelProps, dispatch: &UiDispatcher) -> impl IntoElement {
    let rows_id = match panel.kind {
        TrafficListKind::Departures => "departures-rows",
        TrafficListKind::Arrivals => "arrivals-rows",
    };
    div()
        .id(rows_id)
        .flex()
        .flex_col()
        .max_h(px(f32::from(panel.max_rows_height_px)))
        .overflow_y_scroll()
        .when(panel.rows.is_empty(), |container| {
            container.child(empty_note(panel.empty_label))
        })
        .children(panel.rows.iter().enumerate().map(|(index, row)| {
            render_list_row(panel.kind, index, row, dispatch)
        }))
}

fn render_list_row(
    kind: TrafficListKind,
    index: usize,
    row: &TrafficListRow,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let accent = control_accent_rgb(row.control_state);
    let row_prefix = match kind {
        TrafficListKind::Departures => "dep-row",
        TrafficListKind::Arrivals => "arr-row",
    };
    row_container(
        (row_prefix, index),
        &row.aircraft_id,
        row.selected,
        accent,
        dispatch,
    )
    .children(row.cells.iter().map(|cell| {
        render_list_cell(kind, index, &row.aircraft_id, accent, cell, dispatch)
    }))
}

fn render_list_cell(
    kind: TrafficListKind,
    row_index: usize,
    aircraft_id: &AircraftId,
    accent: u32,
    cell: &ListCell,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let color = list_cell_color(cell.tone, accent);
    let width = cell.column.width();
    let Some(edit_target) = cell.edit else {
        return div()
            .id((cell.column.id_prefix(kind), row_index))
            .w(width)
            .flex_shrink_0()
            .text_xs()
            .when(cell.bold, |el| el.font_weight(FontWeight::SEMIBOLD))
            .text_color(rgb(color))
            .truncate()
            .child(cell.text.clone());
    };

    let aircraft_id = aircraft_id.clone();
    let dispatch = dispatch.clone();
    div()
        .id((cell.column.id_prefix(kind), row_index))
        .w(width)
        .flex_shrink_0()
        .px(px(2.0))
        .rounded_sm()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .truncate()
        .cursor_pointer()
        .hover(|style| style.bg(rgb(BUTTON_HOVER)))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            dispatch.emit_intent(
                UserIntent::List(ListIntent::OpenCellEditor {
                    list: kind,
                    aircraft_id: aircraft_id.clone(),
                    cell: edit_target,
                }),
                window,
                cx,
            );
        })
        .child(cell.text.clone())
}

const fn list_cell_color(tone: ListCellTone, control_accent: u32) -> u32 {
    match tone {
        ListCellTone::ControlAccent => control_accent,
        ListCellTone::Primary => TEXT,
        ListCellTone::Muted => MUTED,
        ListCellTone::Selected => AIRCRAFT_SELECTED,
        ListCellTone::Cyan => ANCHOR_MAIN,
        ListCellTone::Amber => ROUTE_AMBER,
        ListCellTone::Coral => SID_MISMATCH_CORAL,
    }
}

fn row_container(
    id: (&'static str, usize),
    aircraft_id: &AircraftId,
    selected: bool,
    accent: u32,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    let left_id = aircraft_id.clone();
    let right_id = aircraft_id.clone();
    let left_dispatch = dispatch.clone();
    let right_dispatch = dispatch.clone();

    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.0))
        .px(px(6.0))
        .py(px(3.0))
        .border_b_1()
        .border_color(rgb(LIST_ROW_BORDER))
        .cursor_pointer()
        .when(selected, |row| row.bg(rgb(SELECTED)))
        .when(!selected, |row| {
            row.hover(|style| style.bg(rgb(LIST_ROW_HOVER)))
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            left_dispatch.emit_intent(UserIntent::SelectAircraft(Some(left_id.clone())), window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            right_dispatch.emit_intent(
                UserIntent::OpenAircraftMenu {
                    aircraft_id: Some(right_id.clone()),
                    anchor: event.position,
                },
                window,
                cx,
            );
        })
        .child(
            div()
                .w(px(3.0))
                .h(px(16.0))
                .mr(px(2.0))
                .flex_shrink_0()
                .rounded_sm()
                .bg(rgb(accent)),
        )
}

fn render_cell_editor(
    active: &ActiveListCellEditor,
    cell_input: Option<&Entity<TextInput>>,
    open_above: bool,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let props = &active.editor;
    let left_offset: Pixels = px(f32::from(active.left_offset_px));
    let popover = overlay_shell(
        "traffic-list-cell-editor",
        px(f32::from(CELL_EDITOR_WIDTH_PX)),
    )
    .absolute()
    .left(left_offset)
    .shadow_md()
    .on_mouse_down_out({
        let dispatch = dispatch.clone();
        move |_, window, cx| {
            dispatch.emit_intent(UserIntent::List(ListIntent::DismissCellEditor), window, cx)
        }
    })
    .child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py(px(4.0))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .truncate()
                    .child(format!("{} · {}", props.callsign, props.title)),
            )
            .child(close_button(
                "cell-editor-close",
                true,
                dispatch.intent_callback(UserIntent::List(ListIntent::DismissCellEditor)),
            )),
    )
    .child(render_cell_editor_body(&props.body, cell_input, dispatch));

    if open_above {
        popover.bottom_full().mb_1()
    } else {
        popover.top_full().mt_1()
    }
}

pub(super) fn render_cell_editor_body(
    body: &CellEditorBodyProps,
    cell_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    match body {
        CellEditorBodyProps::Options {
            options,
            empty_notice,
        } => div()
            .id("cell-editor-options")
            .flex()
            .flex_col()
            .max_h(px(220.0))
            .overflow_y_scroll()
            .py_1()
            .children(options.iter().enumerate().map(|(index, option)| {
                div()
                    .id(("cell-opt", index))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py(px(4.0))
                    .text_xs()
                    .cursor_pointer()
                    .when(option.active, |row| {
                        row.bg(rgb(SELECTED))
                            .text_color(rgb(AIRCRAFT_SELECTED))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!option.active, |row| {
                        row.text_color(rgb(TEXT))
                            .hover(|style| style.bg(rgb(BUTTON_HOVER)))
                    })
                    .on_click(dispatch.intent_callback(UserIntent::List(
                        ListIntent::ChooseCellOption(option.value.clone()),
                    )))
                    .child(option.label.clone())
                    .when_some(option.detail.as_ref(), |row, detail| {
                        row.child(div().text_color(rgb(MUTED)).child(detail.clone()))
                    })
            }))
            .when_some(*empty_notice, |list, notice| {
                list.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(notice),
                )
            }),
        CellEditorBodyProps::Status(options) => div()
            .id("cell-editor-status")
            .flex()
            .flex_col()
            .py_1()
            .children(options.iter().enumerate().map(|(index, option)| {
                div()
                    .id(("cell-sts", index))
                    .px_2()
                    .py(px(4.0))
                    .text_xs()
                    .cursor_pointer()
                    .when(option.active, |row| {
                        row.bg(rgb(SELECTED))
                            .text_color(rgb(AIRCRAFT_SELECTED))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!option.active, |row| {
                        row.text_color(rgb(TEXT))
                            .hover(|style| style.bg(rgb(BUTTON_HOVER)))
                    })
                    .on_click(dispatch.intent_callback(UserIntent::List(
                        ListIntent::ChooseStatusOption(option.status),
                    )))
                    .child(option.label)
            })),
        CellEditorBodyProps::TextInput { error } => div()
            .id("cell-editor-input")
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .when_some(cell_input, |panel, input| panel.child(input.clone()))
            .when_some(error.as_ref(), |panel, error| {
                panel.child(
                    div()
                        .text_xs()
                        .text_color(rgb(SID_MISMATCH_CORAL))
                        .child(error.clone()),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .child(action_button(
                        "cell-editor-clear",
                        "Clear",
                        UiTone::Muted,
                        true,
                        ButtonSize::Compact,
                        false,
                        dispatch.intent_callback(UserIntent::List(ListIntent::ClearCellValue)),
                    ))
                    .child(
                        action_button(
                            "cell-editor-apply",
                            "Apply",
                            UiTone::Active,
                            true,
                            ButtonSize::Compact,
                            false,
                            dispatch.callback(UiEvent::SubmitListCellInput),
                        )
                        .font_weight(FontWeight::SEMIBOLD),
                    ),
            ),
    }
}
