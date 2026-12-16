use gpui::{div, prelude::*, px, rgb, FontWeight, MouseButton, SharedString};

use crate::{
    core::instructor::{
        action::AircraftAction,
        transfer::{TransferHudRow, TransfersHudProps, TRANSFERS_HUD_WIDTH},
    },
    ui::{
        theme::{
            AIRCRAFT_SELECTED, ANCHOR_MAIN, BORDER, BUTTON_BG, BUTTON_HOVER, LIST_ROW_HOVER, MUTED,
            PANEL, PILL_CYAN_BG, ROUTE_AMBER, SELECTED, SID_MISMATCH_CORAL, TEXT,
        },
        UiDispatcher, UiEvent,
    },
};

const REJECT_BG: u32 = 0x35_20_20;
const REJECT_HOVER_BG: u32 = 0x47_29_29;

pub(crate) fn render_transfers_hud(
    props: &TransfersHudProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let empty = props.from_student.is_empty() && props.to_student.is_empty();

    div()
        .id("transfers-hud")
        .absolute()
        .bottom(px(12.0))
        .right(px(12.0))
        .w(TRANSFERS_HUD_WIDTH)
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
        .child(render_header(props.header.clone(), dispatch))
        .child(
            div()
                .id("transfers-hud-body")
                .flex()
                .flex_col()
                .max_h(px(220.0))
                .overflow_y_scroll()
                .py_1()
                .when(empty, |body| {
                    body.child(
                        div()
                            .px_3()
                            .py_2()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("No pending transfers."),
                    )
                })
                .when(!props.from_student.is_empty(), |body| {
                    body.child(section_label("FROM STUDENT")).children(
                        props
                            .from_student
                            .iter()
                            .enumerate()
                            .map(|(index, row)| render_outbound_row(index, row, dispatch)),
                    )
                })
                .when(!props.to_student.is_empty(), |body| {
                    body.when(!props.from_student.is_empty(), |body| {
                        body.child(div().mt_1().border_t_1().border_color(rgb(BORDER)))
                    })
                    .child(section_label("TO STUDENT"))
                    .children(
                        props
                            .to_student
                            .iter()
                            .enumerate()
                            .map(|(index, row)| render_inbound_row(index, row, dispatch)),
                    )
                }),
        )
}

fn render_header(header: SharedString, dispatch: &UiDispatcher) -> impl IntoElement {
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
                .text_xs()
                .text_color(rgb(MUTED))
                .truncate()
                .child(header),
        )
        .child(
            div()
                .id("transfers-hud-close")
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
                .on_click(dispatch.callback(UiEvent::CloseTransfersHud))
                .child("×"),
        )
}

fn section_label(title: &'static str) -> impl IntoElement {
    div()
        .px_3()
        .pt_1()
        .pb(px(2.0))
        .text_xs()
        .text_color(rgb(MUTED))
        .child(title)
}

fn render_outbound_row(
    index: usize,
    row: &TransferHudRow,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let aircraft_id = row.aircraft_id.clone();
    div()
        .id(("transfers-hud-out", index))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_1()
        .when(row.selected, |el| el.bg(rgb(PILL_CYAN_BG)))
        .when(!row.selected, |el| {
            el.hover(|style| style.bg(rgb(LIST_ROW_HOVER)))
        })
        .cursor_pointer()
        .on_click(dispatch.callback(UiEvent::SelectListRow(aircraft_id.clone())))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_1()
                .min_w_0()
                .text_xs()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(ANCHOR_MAIN))
                        .truncate()
                        .child(row.callsign.clone()),
                )
                .child(div().text_color(rgb(MUTED)).child("→"))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(rgb(TEXT))
                        .child(row.position_tag.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .flex_shrink_0()
                .child(hud_action_button(
                    ("trf-accept", index),
                    "✓",
                    (SELECTED, AIRCRAFT_SELECTED, AIRCRAFT_SELECTED, BUTTON_HOVER),
                    aircraft_id.clone(),
                    AircraftAction::AcceptOutboundTransfer,
                    dispatch,
                ))
                .child(hud_action_button(
                    ("trf-reject", index),
                    "×",
                    (
                        REJECT_BG,
                        SID_MISMATCH_CORAL,
                        SID_MISMATCH_CORAL,
                        REJECT_HOVER_BG,
                    ),
                    aircraft_id,
                    AircraftAction::RejectOutboundTransfer,
                    dispatch,
                )),
        )
}

fn render_inbound_row(
    index: usize,
    row: &TransferHudRow,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let aircraft_id = row.aircraft_id.clone();
    div()
        .id(("transfers-hud-in", index))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_1()
        .when(row.selected, |el| el.bg(rgb(SELECTED)))
        .when(!row.selected, |el| {
            el.hover(|style| style.bg(rgb(LIST_ROW_HOVER)))
        })
        .cursor_pointer()
        .on_click(dispatch.callback(UiEvent::SelectListRow(aircraft_id.clone())))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_1()
                .min_w_0()
                .text_xs()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(ROUTE_AMBER))
                        .truncate()
                        .child(row.callsign.clone()),
                )
                .child(div().text_color(rgb(MUTED)).child("←"))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(rgb(TEXT))
                        .child(row.position_tag.clone()),
                ),
        )
        .child(hud_action_button(
            ("trf-cancel", index),
            "Cancel",
            (BUTTON_BG, BORDER, TEXT, BUTTON_HOVER),
            aircraft_id,
            AircraftAction::CancelInboundTransfer,
            dispatch,
        ))
}

fn hud_action_button(
    id: (&'static str, usize),
    label: &'static str,
    colors: (u32, u32, u32, u32),
    aircraft_id: atc_shared::ids::AircraftId,
    action: AircraftAction,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let (bg, border, text, hover_bg) = colors;
    let dispatch = dispatch.clone();
    div()
        .id(id)
        .px_2()
        .py(px(1.0))
        .rounded_sm()
        .border_1()
        .bg(rgb(bg))
        .border_color(rgb(border))
        .text_xs()
        .text_color(rgb(text))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(hover_bg)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            dispatch.emit(
                UiEvent::TransferHudAction {
                    aircraft_id: aircraft_id.clone(),
                    action: action.clone(),
                },
                window,
                cx,
            );
        })
        .child(label)
}
