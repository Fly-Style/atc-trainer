use gpui::{div, prelude::*, px, rgb, FontWeight, MouseButton};

use crate::{
    core::control_panel::{
        ControlPanelAction, ControlPanelProps, GroundStateTone, RouteSlotProps,
        TerminalActionProps, CONTROL_PANEL_INSET, CONTROL_PANEL_WIDTH,
    },
    ui::{
        theme::{
            AIRCRAFT_SELECTED, ANCHOR_HOVERED, ANCHOR_MAIN, BORDER, MUTED, PANEL, SELECTED, TEXT,
        },
        UiDispatcher, UiEvent,
    },
};

use super::route_box::render_route_box;

const BUTTON_BG: u32 = 0x25_2a_2b;
const BUTTON_HOVER_BG: u32 = 0x34_3b_3b;
const BUTTON_DISABLED_BG: u32 = 0x1c_20_21;
const BUTTON_DISABLED_BORDER: u32 = 0x2a_2e_2f;
const BUTTON_DISABLED_TEXT: u32 = 0x6c_75_73;
const STOP_ACTIVE_BG: u32 = 0x3a_2e_19;
const STOP_ACTIVE_HOVER_BG: u32 = 0x4a_3a_20;
const PILL_CYAN_BG: u32 = 0x1b_33_3c;
const PILL_MUTED_BG: u32 = 0x22_26_27;
const ROUTE_CUE_BG: u32 = 0x1d_21_22;

const fn pill_colors(tone: GroundStateTone) -> (u32, u32, u32) {
    match tone {
        GroundStateTone::Green => (SELECTED, AIRCRAFT_SELECTED, AIRCRAFT_SELECTED),
        GroundStateTone::Amber => (STOP_ACTIVE_BG, ANCHOR_HOVERED, ANCHOR_HOVERED),
        GroundStateTone::Cyan => (PILL_CYAN_BG, ANCHOR_MAIN, ANCHOR_MAIN),
        GroundStateTone::Muted => (PILL_MUTED_BG, BORDER, MUTED),
    }
}

pub(crate) fn render_control_panel(
    props: &ControlPanelProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let (pill_bg, pill_border, pill_text) = pill_colors(props.state_tone);
    let motion_color = if props.motion_status.is_amber() {
        ANCHOR_HOVERED
    } else {
        MUTED
    };

    div()
        .id("aircraft-control-panel")
        .absolute()
        .top(CONTROL_PANEL_INSET)
        .right(CONTROL_PANEL_INSET)
        .w(CONTROL_PANEL_WIDTH)
        .max_w_full()
        .when_some(props.max_height, |card, max_h| card.max_h(max_h))
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .occlude()
        .overflow_hidden()
        .rounded_sm()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .child(render_header(dispatch))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_sm()
                                .text_color(rgb(TEXT))
                                .truncate()
                                .child(props.callsign.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(props.type_and_wake.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px_2()
                        .py(px(2.0))
                        .rounded_sm()
                        .border_1()
                        .bg(rgb(pill_bg))
                        .border_color(rgb(pill_border))
                        .text_xs()
                        .text_color(rgb(pill_text))
                        .child(props.state_label),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .text_xs()
                .child(div().text_color(rgb(MUTED)).child(props.speed_heading.clone()))
                .child(div().text_color(rgb(MUTED)).child("·"))
                .child(
                    div()
                        .text_color(rgb(motion_color))
                        .child(props.motion_status.label()),
                ),
        )
        .child(
            div()
                .border_t_1()
                .border_color(rgb(BORDER))
                .pt_2()
                .child(render_route_slot(&props.route_slot, dispatch)),
        )
        .child(render_actions(props, dispatch))
}

fn render_header(dispatch: &UiDispatcher) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(div().text_xs().text_color(rgb(MUTED)).child("AIRCRAFT CONTROL"))
        .child(
            div()
                .id("control-panel-close")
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
                .on_click(dispatch.callback(UiEvent::CloseControlPanel))
                .child("×"),
        )
}

fn render_route_slot(slot: &RouteSlotProps, dispatch: &UiDispatcher) -> impl IntoElement {
    match slot {
        RouteSlotProps::Editable(route_box) => {
            render_route_box(route_box, dispatch).into_any_element()
        }
        RouteSlotProps::Disabled { cue } => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).child("TAXI ROUTE"))
            .child(
                div()
                    .px_2()
                    .py_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(ROUTE_CUE_BG))
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(*cue),
            )
            .into_any_element(),
    }
}

fn render_actions(props: &ControlPanelProps, dispatch: &UiDispatcher) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .border_t_1()
        .border_color(rgb(BORDER))
        .pt_2()
        .child(
            div()
                .flex()
                .gap_2()
                .child(action_button(
                    "control-panel-move",
                    "Move",
                    props.can_move,
                    false,
                    ControlPanelAction::Move,
                    dispatch,
                ))
                .child(action_button(
                    "control-panel-stop",
                    "Stop",
                    props.can_stop,
                    true,
                    ControlPanelAction::Stop,
                    dispatch,
                )),
        )
        .when_some(props.terminal, |section, terminal| {
            section.child(render_terminal_action(terminal, dispatch))
        })
}

fn action_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    amber_when_enabled: bool,
    action: ControlPanelAction,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let base = div()
        .id(id)
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .text_xs()
        .child(label);

    if enabled {
        let (bg, border, hover_bg) = if amber_when_enabled {
            (STOP_ACTIVE_BG, ANCHOR_HOVERED, STOP_ACTIVE_HOVER_BG)
        } else {
            (BUTTON_BG, BORDER, BUTTON_HOVER_BG)
        };
        base.bg(rgb(bg))
            .border_color(rgb(border))
            .text_color(rgb(TEXT))
            .cursor_pointer()
            .hover(move |button| button.bg(rgb(hover_bg)))
            .on_click(dispatch.callback(UiEvent::ControlPanelAction(action)))
    } else {
        base.bg(rgb(BUTTON_DISABLED_BG))
            .border_color(rgb(BUTTON_DISABLED_BORDER))
            .text_color(rgb(BUTTON_DISABLED_TEXT))
    }
}

fn render_terminal_action(
    terminal: TerminalActionProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let button = div()
        .id("control-panel-terminal")
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .text_xs()
        .child(terminal.label);

    let button = if terminal.enabled {
        button
            .bg(rgb(BUTTON_BG))
            .border_color(rgb(BORDER))
            .text_color(rgb(TEXT))
            .cursor_pointer()
            .hover(|button| button.bg(rgb(BUTTON_HOVER_BG)))
            .on_click(dispatch.callback(UiEvent::ControlPanelAction(terminal.action)))
    } else {
        button
            .bg(rgb(BUTTON_DISABLED_BG))
            .border_color(rgb(BUTTON_DISABLED_BORDER))
            .text_color(rgb(BUTTON_DISABLED_TEXT))
    };

    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(button)
        .when_some(terminal.disabled_reason, |section, reason| {
            section.child(div().text_xs().text_color(rgb(MUTED)).child(reason))
        })
}
