use std::borrow::Cow;

use atc_shared::{
    aircraft::{FlightRuleType, WakeTurbulenceCategory},
    ids::AircraftId,
};
use gpui::{
    deferred, div, prelude::*, px, rgb, Entity, FontWeight, MouseButton, Pixels, SharedString,
};

use crate::{
    core::{
        lists::{
            flight_rule_code, ArrivalListProps, ArrivalRow, CellEditorBodyProps, CellEditorProps,
            DepartureListProps, DepartureRow, EditableListCell, ListFilter, SidMatch,
            TrafficListKind, TrafficListsOverlayProps,
        },
        transfers::control_accent_rgb,
    },
    ui::{
        text_input::TextInput,
        theme::{
            AIRCRAFT_SELECTED, ANCHOR_MAIN, BORDER, BUTTON_BG, BUTTON_HOVER, HINT_AMBER_BG,
            LIST_HEADER_BG, LIST_ROW_HOVER, MUTED, PANEL, PILL_CYAN_BG, ROUTE_AMBER, SELECTED,
            SID_MISMATCH_CORAL, TEXT,
        },
        UiDispatcher, UiEvent,
    },
};

const COL_CALLSIGN: Pixels = px(64.0);
const COL_ATYP: Pixels = px(36.0);
const COL_WAKE: Pixels = px(14.0);
const COL_FR: Pixels = px(14.0);
const COL_ADES: Pixels = px(38.0);
const COL_RWY: Pixels = px(32.0);
const COL_SID: Pixels = px(58.0);
const COL_CLMB: Pixels = px(38.0);
const COL_ASSR: Pixels = px(36.0);
const COL_STS: Pixels = px(36.0);
const COL_RMK: Pixels = px(64.0);
const COL_ALT: Pixels = px(38.0);
const CELL_EDITOR_WIDTH: Pixels = px(190.0);

pub(crate) fn render_departures_overlay(
    props: &TrafficListsOverlayProps,
    list: &DepartureListProps,
    cell_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let editor = props
        .active_editor
        .as_ref()
        .filter(|editor| editor.list == TrafficListKind::Departures);
    let hint = (!props.read_only)
        .then(|| {
            props
                .edit_hint
                .as_ref()
                .filter(|(kind, _)| *kind == TrafficListKind::Departures)
                .map(|(_, text)| text.clone())
        })
        .flatten();

    list_shell("departures-overlay")
        .top(px(12.0))
        .left(px(12.0))
        .child(render_list_header(
            TrafficListKind::Departures,
            format!("DEPARTURES · {} ({})", props.airport_icao, list.total_count).into(),
            props.read_only,
            list.filter,
            list.collapsed,
            dispatch,
        ))
        .when(!list.collapsed, |panel| {
            panel
                .when_some(hint, |panel, text| panel.child(render_edit_hint(text)))
                .child(render_departures_columns_header(list.show_altitude))
                .child(render_departures_rows(
                    &list.rows,
                    props.read_only,
                    list.show_altitude,
                    dispatch,
                ))
        })
        .when_some(editor, |panel, editor| {
            panel.child(
                deferred(render_cell_editor(
                    editor,
                    cell_input,
                    editor_left_offset(TrafficListKind::Departures, editor.cell),
                    false,
                    dispatch,
                ))
                .with_priority(1),
            )
        })
}

pub(crate) fn render_arrivals_overlay(
    props: &TrafficListsOverlayProps,
    list: &ArrivalListProps,
    cell_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let editor = props
        .active_editor
        .as_ref()
        .filter(|editor| editor.list == TrafficListKind::Arrivals);
    let hint = (!props.read_only)
        .then(|| {
            props
                .edit_hint
                .as_ref()
                .filter(|(kind, _)| *kind == TrafficListKind::Arrivals)
                .map(|(_, text)| text.clone())
        })
        .flatten();

    list_shell("arrivals-overlay")
        .bottom(px(12.0))
        .left(px(12.0))
        .child(render_list_header(
            TrafficListKind::Arrivals,
            format!("ARRIVALS · {} ({})", props.airport_icao, list.total_count).into(),
            props.read_only,
            list.filter,
            list.collapsed,
            dispatch,
        ))
        .when(!list.collapsed, |panel| {
            panel
                .when_some(hint, |panel, text| panel.child(render_edit_hint(text)))
                .child(render_arrivals_columns_header(list.show_altitude))
                .child(render_arrivals_rows(
                    &list.rows,
                    props.read_only,
                    list.show_altitude,
                    dispatch,
                ))
        })
        .when_some(editor, |panel, editor| {
            panel.child(
                deferred(render_cell_editor(
                    editor,
                    cell_input,
                    editor_left_offset(TrafficListKind::Arrivals, editor.cell),
                    true,
                    dispatch,
                ))
                .with_priority(1),
            )
        })
}

fn list_shell(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .absolute()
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
}

fn render_list_header(
    kind: TrafficListKind,
    title: SharedString,
    read_only: bool,
    filter: ListFilter,
    collapsed: bool,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let tag = match kind {
        TrafficListKind::Departures => "dep",
        TrafficListKind::Arrivals => "arr",
    };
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
                        .child(title),
                )
                .when(read_only, |bar| {
                    bar.child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(ANCHOR_MAIN))
                            .bg(rgb(PILL_CYAN_BG))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(ANCHOR_MAIN))
                            .child("READ-ONLY"),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(filter_pill(
                    (tag, 0),
                    "ALL",
                    filter == ListFilter::All,
                    kind,
                    ListFilter::All,
                    dispatch,
                ))
                .child(filter_pill(
                    (tag, 1),
                    "MINE",
                    filter == ListFilter::Mine,
                    kind,
                    ListFilter::Mine,
                    dispatch,
                ))
                .child(header_icon_button(
                    (tag, 2),
                    if collapsed { "▸" } else { "▾" },
                    UiEvent::ToggleTrafficListCollapsed(kind),
                    dispatch,
                ))
                .child(header_icon_button(
                    (tag, 3),
                    "×",
                    UiEvent::CloseTrafficList(kind),
                    dispatch,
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
    div()
        .id(id)
        .px(px(5.0))
        .py(px(1.0))
        .rounded_sm()
        .border_1()
        .text_xs()
        .cursor_pointer()
        .when(active, |pill| {
            pill.bg(rgb(SELECTED))
                .border_color(rgb(AIRCRAFT_SELECTED))
                .text_color(rgb(AIRCRAFT_SELECTED))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!active, |pill| {
            pill.bg(rgb(BUTTON_BG))
                .border_color(rgb(BORDER))
                .text_color(rgb(MUTED))
                .hover(|style| style.bg(rgb(BUTTON_HOVER)).text_color(rgb(TEXT)))
        })
        .on_click(dispatch.callback(UiEvent::SetTrafficListFilter { kind, filter }))
        .child(label)
}

fn header_icon_button(
    id: (&'static str, usize),
    label: &'static str,
    event: UiEvent,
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
        .on_click(dispatch.callback(event))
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

fn render_departures_columns_header(show_altitude: bool) -> impl IntoElement {
    columns_header_row()
        .child(col_header("CALLSIGN", COL_CALLSIGN))
        .child(col_header("ATYP", COL_ATYP))
        .child(col_header("W", COL_WAKE))
        .child(col_header("FR", COL_FR))
        .child(col_header("ADES", COL_ADES))
        .child(col_header("RWY", COL_RWY))
        .child(col_header("SID", COL_SID))
        .child(col_header("CLMB", COL_CLMB))
        .child(col_header("aSSR", COL_ASSR))
        .child(col_header("STS", COL_STS))
        .child(col_header("RMK", COL_RMK))
        .when(show_altitude, |row| row.child(col_header("ALT", COL_ALT)))
}

fn render_arrivals_columns_header(show_altitude: bool) -> impl IntoElement {
    columns_header_row()
        .child(col_header("CALLSIGN", COL_CALLSIGN))
        .child(col_header("ATYP", COL_ATYP))
        .child(col_header("W", COL_WAKE))
        .child(col_header("FR", COL_FR))
        .child(col_header("RWY", COL_RWY))
        .child(col_header("aSSR", COL_ASSR))
        .child(col_header("STS", COL_STS))
        .child(col_header("RMK", COL_RMK))
        .when(show_altitude, |row| row.child(col_header("ALT", COL_ALT)))
}

fn columns_header_row() -> gpui::Div {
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
}

fn col_header(label: &'static str, width: Pixels) -> impl IntoElement {
    div()
        .w(width)
        .flex_shrink_0()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .truncate()
        .child(label)
}

fn render_departures_rows(
    rows: &[DepartureRow],
    read_only: bool,
    show_altitude: bool,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .id("departures-rows")
        .flex()
        .flex_col()
        .max_h(px(240.0))
        .overflow_y_scroll()
        .when(rows.is_empty(), |container| {
            container.child(empty_rows_placeholder("No departures"))
        })
        .children(rows.iter().enumerate().map(|(index, row)| {
            render_departure_row(index, row, read_only, show_altitude, dispatch)
        }))
}

fn render_arrivals_rows(
    rows: &[ArrivalRow],
    read_only: bool,
    show_altitude: bool,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .id("arrivals-rows")
        .flex()
        .flex_col()
        .max_h(px(180.0))
        .overflow_y_scroll()
        .when(rows.is_empty(), |container| {
            container.child(empty_rows_placeholder("No arrivals"))
        })
        .children(rows.iter().enumerate().map(|(index, row)| {
            render_arrival_row(index, row, read_only, show_altitude, dispatch)
        }))
}

fn empty_rows_placeholder(text: &'static str) -> impl IntoElement {
    div()
        .px_3()
        .py_2()
        .text_xs()
        .text_color(rgb(MUTED))
        .child(text)
}

#[expect(
    clippy::too_many_lines,
    reason = "Legacy departure row renderer; scheduled for split in post-Phase 5 cleanup (#148)."
)]
fn render_departure_row(
    index: usize,
    row: &DepartureRow,
    read_only: bool,
    show_altitude: bool,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let accent = control_accent_rgb(row.control_state);
    let is_vfr = row.flight_rules == FlightRuleType::Vfr;
    let rwy_text = opt_cell_text(row.assigned_runway.as_deref(), "---");
    let rwy_color = if row.assigned_runway.is_some() {
        AIRCRAFT_SELECTED
    } else {
        MUTED
    };
    let (sid_text, sid_color): (SharedString, u32) = match row.sid_match {
        SidMatch::Vfr => (SharedString::new_static("VFR"), MUTED),
        SidMatch::Mismatch => (
            opt_cell_text(row.assigned_sid.as_deref(), "---"),
            SID_MISMATCH_CORAL,
        ),
        SidMatch::Valid | SidMatch::Unverified => match &row.assigned_sid {
            Some(sid) => (sid.clone().into(), AIRCRAFT_SELECTED),
            None => (SharedString::new_static("---"), MUTED),
        },
    };
    let climb_color = if row.climb_label == "---" {
        MUTED
    } else {
        ANCHOR_MAIN
    };
    let assr_text = opt_cell_text(row.assigned_squawk.as_deref(), "----");
    let assr_color = if row.assigned_squawk.is_some() {
        ROUTE_AMBER
    } else {
        MUTED
    };
    let sts_label = row.status.short_label();
    let sts_text = SharedString::new_static(sts_label.unwrap_or("---"));
    let sts_color = if sts_label.is_some() {
        AIRCRAFT_SELECTED
    } else {
        MUTED
    };
    let rmk_text = opt_cell_text(row.scratchpad.as_deref(), "---");
    let rmk_color = if row.scratchpad.is_some() {
        TEXT
    } else {
        MUTED
    };

    row_container(
        ("dep-row", index),
        &row.aircraft_id,
        row.selected,
        accent,
        dispatch,
    )
    .child(static_cell(
        row.callsign.clone().into(),
        COL_CALLSIGN,
        accent,
        true,
    ))
    .child(static_cell(
        row.aircraft_type.clone().into(),
        COL_ATYP,
        TEXT,
        false,
    ))
    .child(static_cell(
        row.wake.as_code().into(),
        COL_WAKE,
        wake_color(row.wake),
        true,
    ))
    .child(static_cell(
        flight_rule_code(row.flight_rules).into(),
        COL_FR,
        flight_rule_color(row.flight_rules),
        true,
    ))
    .child(static_cell(row.ades.clone().into(), COL_ADES, TEXT, false))
    .child(editable_cell(
        EditableCellSpec {
            id: ("dep-rwy", index),
            text: rwy_text,
            width: COL_RWY,
            color: rwy_color,
            interactive: !read_only,
            list: TrafficListKind::Departures,
            aircraft_id: &row.aircraft_id,
            cell: EditableListCell::Runway,
        },
        dispatch,
    ))
    .child(editable_cell(
        EditableCellSpec {
            id: ("dep-sid", index),
            text: sid_text,
            width: COL_SID,
            color: sid_color,
            interactive: !read_only && !is_vfr,
            list: TrafficListKind::Departures,
            aircraft_id: &row.aircraft_id,
            cell: EditableListCell::Sid,
        },
        dispatch,
    ))
    .child(editable_cell(
        EditableCellSpec {
            id: ("dep-clmb", index),
            text: match &row.climb_label {
                Cow::Borrowed(text) => SharedString::new_static(text),
                Cow::Owned(text) => text.clone().into(),
            },
            width: COL_CLMB,
            color: climb_color,
            interactive: !read_only && !is_vfr,
            list: TrafficListKind::Departures,
            aircraft_id: &row.aircraft_id,
            cell: EditableListCell::Climb,
        },
        dispatch,
    ))
    .child(editable_cell(
        EditableCellSpec {
            id: ("dep-assr", index),
            text: assr_text,
            width: COL_ASSR,
            color: assr_color,
            interactive: !read_only,
            list: TrafficListKind::Departures,
            aircraft_id: &row.aircraft_id,
            cell: EditableListCell::Squawk,
        },
        dispatch,
    ))
    .child(editable_cell(
        EditableCellSpec {
            id: ("dep-sts", index),
            text: sts_text,
            width: COL_STS,
            color: sts_color,
            interactive: !read_only,
            list: TrafficListKind::Departures,
            aircraft_id: &row.aircraft_id,
            cell: EditableListCell::Status,
        },
        dispatch,
    ))
    .child(editable_cell(
        EditableCellSpec {
            id: ("dep-rmk", index),
            text: rmk_text,
            width: COL_RMK,
            color: rmk_color,
            interactive: !read_only,
            list: TrafficListKind::Departures,
            aircraft_id: &row.aircraft_id,
            cell: EditableListCell::Remarks,
        },
        dispatch,
    ))
    .when(show_altitude, |el| {
        let (text, color) = match row.altitude_label.as_deref() {
            Some(alt) => (SharedString::from(alt.to_owned()), ANCHOR_MAIN),
            None => (SharedString::new_static("GND"), MUTED),
        };
        el.child(static_cell(text, COL_ALT, color, false))
    })
}

fn render_arrival_row(
    index: usize,
    row: &ArrivalRow,
    read_only: bool,
    show_altitude: bool,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let accent = control_accent_rgb(row.control_state);
    let rwy_text = opt_cell_text(row.assigned_runway.as_deref(), "---");
    let rwy_color = if row.assigned_runway.is_some() {
        AIRCRAFT_SELECTED
    } else {
        MUTED
    };
    let assr_text = opt_cell_text(row.assigned_squawk.as_deref(), "----");
    let assr_color = if row.assigned_squawk.is_some() {
        ROUTE_AMBER
    } else {
        MUTED
    };
    let sts_label = row.status.short_label();
    let sts_text = SharedString::new_static(sts_label.unwrap_or("---"));
    let sts_color = if sts_label.is_some() {
        AIRCRAFT_SELECTED
    } else {
        MUTED
    };
    let rmk_text = opt_cell_text(row.scratchpad.as_deref(), "---");
    let rmk_color = if row.scratchpad.is_some() {
        TEXT
    } else {
        MUTED
    };

    row_container(
        ("arr-row", index),
        &row.aircraft_id,
        row.selected,
        accent,
        dispatch,
    )
    .child(static_cell(
        row.callsign.clone().into(),
        COL_CALLSIGN,
        accent,
        true,
    ))
    .child(static_cell(
        row.aircraft_type.clone().into(),
        COL_ATYP,
        TEXT,
        false,
    ))
    .child(static_cell(
        row.wake.as_code().into(),
        COL_WAKE,
        wake_color(row.wake),
        true,
    ))
    .child(static_cell(
        flight_rule_code(row.flight_rules).into(),
        COL_FR,
        flight_rule_color(row.flight_rules),
        true,
    ))
    .child(editable_cell(
        EditableCellSpec {
            id: ("arr-rwy", index),
            text: rwy_text,
            width: COL_RWY,
            color: rwy_color,
            interactive: !read_only,
            list: TrafficListKind::Arrivals,
            aircraft_id: &row.aircraft_id,
            cell: EditableListCell::Runway,
        },
        dispatch,
    ))
    .child(editable_cell(
        EditableCellSpec {
            id: ("arr-assr", index),
            text: assr_text,
            width: COL_ASSR,
            color: assr_color,
            interactive: !read_only,
            list: TrafficListKind::Arrivals,
            aircraft_id: &row.aircraft_id,
            cell: EditableListCell::Squawk,
        },
        dispatch,
    ))
    .child(editable_cell(
        EditableCellSpec {
            id: ("arr-sts", index),
            text: sts_text,
            width: COL_STS,
            color: sts_color,
            interactive: !read_only,
            list: TrafficListKind::Arrivals,
            aircraft_id: &row.aircraft_id,
            cell: EditableListCell::Status,
        },
        dispatch,
    ))
    .child(editable_cell(
        EditableCellSpec {
            id: ("arr-rmk", index),
            text: rmk_text,
            width: COL_RMK,
            color: rmk_color,
            interactive: !read_only,
            list: TrafficListKind::Arrivals,
            aircraft_id: &row.aircraft_id,
            cell: EditableListCell::Remarks,
        },
        dispatch,
    ))
    .when(show_altitude, |el| {
        let (text, color) = match row.altitude_label.as_deref() {
            Some(alt) => (SharedString::from(alt.to_owned()), ANCHOR_MAIN),
            None => (SharedString::new_static("GND"), MUTED),
        };
        el.child(static_cell(text, COL_ALT, color, false))
    })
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
        .border_color(rgb(0x21_25_26))
        .cursor_pointer()
        .when(selected, |row| row.bg(rgb(SELECTED)))
        .when(!selected, |row| {
            row.hover(|style| style.bg(rgb(LIST_ROW_HOVER)))
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            left_dispatch.emit(UiEvent::SelectListRow(left_id.clone()), window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            right_dispatch.emit(
                UiEvent::RightClickListRow {
                    aircraft_id: right_id.clone(),
                    position: event.position,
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

fn static_cell(text: SharedString, width: Pixels, color: u32, bold: bool) -> impl IntoElement {
    div()
        .w(width)
        .flex_shrink_0()
        .text_xs()
        .when(bold, |el| el.font_weight(FontWeight::SEMIBOLD))
        .text_color(rgb(color))
        .truncate()
        .child(text)
}

struct EditableCellSpec<'a> {
    id: (&'static str, usize),
    text: SharedString,
    width: Pixels,
    color: u32,
    interactive: bool,
    list: TrafficListKind,
    aircraft_id: &'a AircraftId,
    cell: EditableListCell,
}

fn editable_cell(spec: EditableCellSpec<'_>, dispatch: &UiDispatcher) -> impl IntoElement {
    let base = div()
        .id(spec.id)
        .w(spec.width)
        .flex_shrink_0()
        .px(px(2.0))
        .rounded_sm()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(spec.color))
        .truncate()
        .child(spec.text);

    if spec.interactive {
        let aircraft_id = spec.aircraft_id.clone();
        let list = spec.list;
        let cell = spec.cell;
        let dispatch = dispatch.clone();
        base.cursor_pointer()
            .hover(|style| style.bg(rgb(BUTTON_HOVER)))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                dispatch.emit(
                    UiEvent::OpenListCellEditor {
                        list,
                        aircraft_id: aircraft_id.clone(),
                        cell,
                    },
                    window,
                    cx,
                );
            })
    } else {
        base
    }
}

fn render_cell_editor(
    props: &CellEditorProps,
    cell_input: Option<&Entity<TextInput>>,
    left_offset: Pixels,
    open_above: bool,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let popover = div()
        .id("traffic-list-cell-editor")
        .absolute()
        .left(left_offset)
        .w(CELL_EDITOR_WIDTH)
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
            move |_, window, cx| dispatch.emit(UiEvent::DismissListCellEditor, window, cx)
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
                .child(header_icon_button(
                    ("cell-editor-close", 0),
                    "×",
                    UiEvent::DismissListCellEditor,
                    dispatch,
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
                    .on_click(
                        dispatch.callback(UiEvent::ChooseListCellOption(option.value.clone())),
                    )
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
                    .on_click(dispatch.callback(UiEvent::ChooseListStatusOption(option.status)))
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
                    .child(
                        div()
                            .id("cell-editor-clear")
                            .px_2()
                            .py(px(3.0))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(BUTTON_BG))
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .cursor_pointer()
                            .hover(|style| style.bg(rgb(BUTTON_HOVER)).text_color(rgb(TEXT)))
                            .on_click(dispatch.callback(UiEvent::ClearListCellValue))
                            .child("Clear"),
                    )
                    .child(
                        div()
                            .id("cell-editor-apply")
                            .px_2()
                            .py(px(3.0))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(AIRCRAFT_SELECTED))
                            .bg(rgb(SELECTED))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(AIRCRAFT_SELECTED))
                            .cursor_pointer()
                            .on_click(dispatch.callback(UiEvent::SubmitListCellInput))
                            .child("Apply"),
                    ),
            ),
    }
}

fn opt_cell_text(value: Option<&str>, placeholder: &'static str) -> SharedString {
    match value {
        Some(text) => text.to_owned().into(),
        None => SharedString::new_static(placeholder),
    }
}

const fn wake_color(wake: WakeTurbulenceCategory) -> u32 {
    match wake {
        WakeTurbulenceCategory::Medium => TEXT,
        WakeTurbulenceCategory::Light
        | WakeTurbulenceCategory::Heavy
        | WakeTurbulenceCategory::Super => ROUTE_AMBER,
    }
}

const fn flight_rule_color(rules: FlightRuleType) -> u32 {
    match rules {
        FlightRuleType::Ifr => MUTED,
        FlightRuleType::Vfr => ANCHOR_MAIN,
    }
}

fn editor_left_offset(list: TrafficListKind, cell: EditableListCell) -> Pixels {
    match list {
        TrafficListKind::Departures => match cell {
            EditableListCell::Runway => px(185.0),
            EditableListCell::Sid => px(220.0),
            EditableListCell::Climb => px(270.0),
            EditableListCell::Squawk => px(300.0),
            EditableListCell::Status | EditableListCell::Remarks => px(300.0),
        },
        TrafficListKind::Arrivals => match cell {
            EditableListCell::Runway | EditableListCell::Sid | EditableListCell::Climb => px(130.0),
            EditableListCell::Squawk | EditableListCell::Status | EditableListCell::Remarks => {
                px(155.0)
            }
        },
    }
}
