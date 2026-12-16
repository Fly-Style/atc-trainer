use gpui::{div, prelude::*, px, rgb, FontWeight, MouseButton};

use crate::{
    core::{
        instructor::{
            action::AircraftAction,
            transfer::{TransferHudRow, TransfersHudProps, TRANSFERS_HUD_WIDTH},
        },
        workspace::UserIntent,
        UiTone,
    },
    ui::{
        theme::{
            ANCHOR_MAIN, BORDER, LIST_ROW_HOVER, MUTED, PILL_CYAN_BG, ROUTE_AMBER, SELECTED, TEXT,
        },
        widgets::{action_button, empty_note, overlay_shell, popover_header, ButtonSize},
        UiDispatcher,
    },
};

pub(crate) fn render_transfers_hud(
    props: &TransfersHudProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let empty = props.from_student.is_empty() && props.to_student.is_empty();

    overlay_shell("transfers-hud", TRANSFERS_HUD_WIDTH)
        .absolute()
        .bottom(px(12.0))
        .right(px(12.0))
        .max_w_full()
        .child(popover_header(
            props.header.clone(),
            "transfers-hud-close",
            dispatch.intent_callback(UserIntent::CloseTransfersHud),
        ))
        .child(
            div()
                .id("transfers-hud-body")
                .flex()
                .flex_col()
                .max_h(px(220.0))
                .overflow_y_scroll()
                .py_1()
                .when(empty, |body| {
                    body.child(empty_note("No pending transfers."))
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
        .on_click(dispatch.intent_callback(UserIntent::SelectAircraft(Some(aircraft_id.clone()))))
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
                    UiTone::Active,
                    aircraft_id.clone(),
                    AircraftAction::AcceptOutboundTransfer,
                    dispatch,
                ))
                .child(hud_action_button(
                    ("trf-reject", index),
                    "×",
                    UiTone::Danger,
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
        .on_click(dispatch.intent_callback(UserIntent::SelectAircraft(Some(aircraft_id.clone()))))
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
            UiTone::Neutral,
            aircraft_id,
            AircraftAction::CancelInboundTransfer,
            dispatch,
        ))
}

fn hud_action_button(
    id: (&'static str, usize),
    label: &'static str,
    tone: UiTone,
    aircraft_id: atc_shared::ids::AircraftId,
    action: AircraftAction,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let dispatch = dispatch.clone();
    action_button(
        id,
        label,
        tone,
        true,
        ButtonSize::Compact,
        false,
        move |_, window, cx| {
            cx.stop_propagation();
            dispatch.emit_intent(
                UserIntent::TransferHudAction {
                    aircraft_id: aircraft_id.clone(),
                    action: action.clone(),
                },
                window,
                cx,
            );
        },
    )
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}
