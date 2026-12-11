use gpui::{div, prelude::*, px, rgb, FontWeight, MouseButton};

use crate::{
    core::{
        control_panel::{
            ControlPanelAction, ControlPanelProps, GroundStateTone, PatternControlBody,
            PatternControlProps, PatternSelectorPill, RouteSlotProps, RunwayActionButton,
            RunwayButtonTone, RunwayControlProps, StudentMarksProps, TerminalActionProps,
            TransferActionBarProps, TransferActionButton, TransferButtonTone, CONTROL_PANEL_INSET,
            CONTROL_PANEL_WIDTH,
        },
        transfers::control_accent_rgb,
    },
    ui::{
        theme::{
            AIRCRAFT_SELECTED, ANCHOR_HOVERED, ANCHOR_MAIN, BORDER, BUTTON_BG, BUTTON_DISABLED,
            BUTTON_HOVER, MUTED, PANEL, PILL_CYAN_BG, SELECTED, SID_MISMATCH_CORAL, TEXT,
        },
        UiDispatcher, UiEvent,
    },
};

use super::route_box::render_route_box;

const BUTTON_DISABLED_BG: u32 = 0x1c_20_21;
const BUTTON_DISABLED_BORDER: u32 = 0x2a_2e_2f;
const BUTTON_DISABLED_TEXT: u32 = 0x6c_75_73;
const STOP_ACTIVE_BG: u32 = 0x3a_2e_19;
const STOP_ACTIVE_HOVER_BG: u32 = 0x4a_3a_20;
const PILL_MUTED_BG: u32 = 0x22_26_27;
const REJECT_BG: u32 = 0x35_20_20;
const REJECT_HOVER_BG: u32 = 0x47_29_29;
const ACCEPT_HOVER_BG: u32 = 0x32_54_49;
const OFFER_HOVER_BG: u32 = 0x24_44_50;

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
        .overflow_y_scroll()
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
        .when_some(props.runway.as_ref(), |card, runway| {
            card.child(render_runway_section(runway, dispatch))
        })
        .when_some(props.traffic_pattern.as_ref(), |card, pattern| {
            card.child(render_pattern_section(pattern, dispatch))
        })
        .child(
            div()
                .border_t_1()
                .border_color(rgb(BORDER))
                .pt_2()
                .child(render_route_slot(&props.route_slot, dispatch)),
        )
        .child(render_actions(props, dispatch))
        .when_some(props.student_marks.as_ref(), |card, marks| {
            card.child(render_student_marks(marks))
        })
        .when_some(props.transfer_bar.as_ref(), |card, bar| {
            card.child(render_transfer_bar(bar, dispatch))
        })
        .child(
            div()
                .border_t_1()
                .border_color(rgb(BORDER))
                .pt_2()
                .child(
                    div()
                        .id("control-panel-flight-plan")
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .bg(rgb(BUTTON_BG))
                        .border_color(rgb(BORDER))
                        .text_xs()
                        .text_color(rgb(TEXT))
                        .cursor_pointer()
                        .hover(|button| button.bg(rgb(BUTTON_HOVER)))
                        .on_click(dispatch.callback(UiEvent::OpenFlightPlan))
                        .child("Flight Plan"),
                ),
        )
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

fn render_runway_section(
    runway: &RunwayControlProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let button_rows = runway
        .buttons
        .chunks(2)
        .enumerate()
        .map(|(row_index, chunk)| {
            div()
                .flex()
                .gap_1()
                .children(chunk.iter().enumerate().map(|(col_index, button)| {
                    render_runway_button(row_index * 2 + col_index, button, dispatch)
                }))
        });

    div()
        .flex()
        .flex_col()
        .gap_1()
        .border_t_1()
        .border_color(rgb(BORDER))
        .pt_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(runway.header.clone()),
                )
                .when_some(runway.clearance_summary.as_ref(), |bar, summary| {
                    bar.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(rgb(ANCHOR_MAIN))
                            .child(summary.clone()),
                    )
                }),
        )
        .children(button_rows)
        .when_some(runway.go_around.as_ref(), |section, button| {
            section.child(render_runway_button(10, button, dispatch))
        })
        .when_some(runway.cue, |section, cue| {
            section.child(div().text_xs().text_color(rgb(MUTED)).child(cue))
        })
}

fn render_runway_button(
    index: usize,
    button: &RunwayActionButton,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let base = div()
        .id(("control-panel-runway", index))
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .text_xs()
        .child(button.label.clone());

    if !button.enabled {
        return base
            .bg(rgb(BUTTON_DISABLED_BG))
            .border_color(rgb(BUTTON_DISABLED_BORDER))
            .text_color(rgb(BUTTON_DISABLED_TEXT));
    }

    let (bg, border, text, hover_bg) = match button.tone {
        RunwayButtonTone::Normal => (BUTTON_BG, BORDER, TEXT, BUTTON_HOVER),
        RunwayButtonTone::AcceptGreen => (
            SELECTED,
            AIRCRAFT_SELECTED,
            AIRCRAFT_SELECTED,
            ACCEPT_HOVER_BG,
        ),
        RunwayButtonTone::ActiveCyan => (PILL_CYAN_BG, ANCHOR_MAIN, ANCHOR_MAIN, OFFER_HOVER_BG),
        RunwayButtonTone::WarnAmber => (
            STOP_ACTIVE_BG,
            ANCHOR_HOVERED,
            ANCHOR_HOVERED,
            STOP_ACTIVE_HOVER_BG,
        ),
    };
    base.bg(rgb(bg))
        .border_color(rgb(border))
        .text_color(rgb(text))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(hover_bg)))
        .on_click(dispatch.callback(UiEvent::ControlPanelAction(button.action.clone())))
}

fn render_pattern_section(
    pattern: &PatternControlProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let section = div()
        .flex()
        .flex_col()
        .gap_1()
        .border_t_1()
        .border_color(rgb(BORDER))
        .pt_2()
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .truncate()
                .child(pattern.header.clone()),
        );

    match &pattern.body {
        PatternControlBody::Active {
            summary,
            leg_label,
            maneuver_badge,
            maneuvers,
            depart_buttons,
        } => {
            let maneuver_rows = maneuvers.chunks(2).enumerate().map(|(row_idx, chunk)| {
                div()
                    .flex()
                    .gap_1()
                    .children(chunk.iter().enumerate().map(|(col_idx, button)| {
                        render_runway_button(100 + row_idx * 2 + col_idx, button, dispatch)
                    }))
            });
            section
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .bg(rgb(BUTTON_DISABLED))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT))
                                .truncate()
                                .child(summary.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_1()
                                .py(px(1.0))
                                .rounded_sm()
                                .border_1()
                                .bg(rgb(if maneuver_badge.is_some() {
                                    STOP_ACTIVE_BG
                                } else {
                                    PILL_CYAN_BG
                                }))
                                .border_color(rgb(if maneuver_badge.is_some() {
                                    ANCHOR_HOVERED
                                } else {
                                    ANCHOR_MAIN
                                }))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(if maneuver_badge.is_some() {
                                    ANCHOR_HOVERED
                                } else {
                                    ANCHOR_MAIN
                                }))
                                .child(maneuver_badge.unwrap_or(*leg_label)),
                        ),
                )
                .children(maneuver_rows)
                .when(!depart_buttons.is_empty(), |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .pt_1()
                            .child(div().text_xs().text_color(rgb(MUTED)).child("DEPART PATTERN"))
                            .child(div().flex().flex_wrap().gap_1().children(
                                depart_buttons.iter().enumerate().map(|(idx, button)| {
                                    render_compact_pattern_button(200 + idx, button, dispatch)
                                }),
                            )),
                    )
                })
        }
        PatternControlBody::Join {
            runways,
            directions,
            leg_buttons,
            vfr_buttons,
        } => {
            let leg_rows = leg_buttons.chunks(2).enumerate().map(|(row_idx, chunk)| {
                div()
                    .flex()
                    .gap_1()
                    .children(chunk.iter().enumerate().map(|(col_idx, button)| {
                        render_runway_button(300 + row_idx * 2 + col_idx, button, dispatch)
                    }))
            });
            section
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(div().flex().flex_wrap().gap_1().children(
                            runways.iter().enumerate().map(|(idx, pill)| {
                                render_pattern_pill(("pat-rwy", idx), pill, dispatch)
                            }),
                        ))
                        .child(div().flex().flex_shrink_0().gap_1().children(
                            directions.iter().enumerate().map(|(idx, pill)| {
                                render_pattern_pill(("pat-dir", idx), pill, dispatch)
                            }),
                        )),
                )
                .children(leg_rows)
                .when(!vfr_buttons.is_empty(), |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .pt_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child("JOIN VIA VFR → DOWNWIND"),
                            )
                            .child(div().flex().flex_wrap().gap_1().children(
                                vfr_buttons.iter().enumerate().map(|(idx, button)| {
                                    render_compact_pattern_button(400 + idx, button, dispatch)
                                }),
                            )),
                    )
                })
        }
    }
}

fn render_pattern_pill(
    id: (&'static str, usize),
    pill: &PatternSelectorPill,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let base = div()
        .id(id)
        .px_2()
        .py(px(2.0))
        .rounded_sm()
        .border_1()
        .text_xs()
        .cursor_pointer()
        .on_click(dispatch.callback(UiEvent::ControlPanelAction(pill.action.clone())))
        .child(pill.label.clone());
    if pill.active {
        base.bg(rgb(PILL_CYAN_BG))
            .border_color(rgb(ANCHOR_MAIN))
            .text_color(rgb(ANCHOR_MAIN))
            .font_weight(FontWeight::SEMIBOLD)
    } else {
        base.bg(rgb(BUTTON_BG))
            .border_color(rgb(BORDER))
            .text_color(rgb(MUTED))
            .hover(|style| style.bg(rgb(BUTTON_HOVER)).text_color(rgb(TEXT)))
    }
}

fn render_compact_pattern_button(
    index: usize,
    button: &RunwayActionButton,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let (bg, border, text, hover_bg) = match button.tone {
        RunwayButtonTone::ActiveCyan => (PILL_CYAN_BG, ANCHOR_MAIN, ANCHOR_MAIN, OFFER_HOVER_BG),
        RunwayButtonTone::AcceptGreen => (
            SELECTED,
            AIRCRAFT_SELECTED,
            AIRCRAFT_SELECTED,
            ACCEPT_HOVER_BG,
        ),
        RunwayButtonTone::WarnAmber => (
            STOP_ACTIVE_BG,
            ANCHOR_HOVERED,
            ANCHOR_HOVERED,
            STOP_ACTIVE_HOVER_BG,
        ),
        RunwayButtonTone::Normal => (BUTTON_BG, BORDER, TEXT, BUTTON_HOVER),
    };
    div()
        .id(("control-panel-pattern-chip", index))
        .px_2()
        .py(px(3.0))
        .rounded_sm()
        .border_1()
        .bg(rgb(bg))
        .border_color(rgb(border))
        .text_xs()
        .text_color(rgb(text))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(hover_bg)))
        .on_click(dispatch.callback(UiEvent::ControlPanelAction(button.action.clone())))
        .child(button.label.clone())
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
                    .bg(rgb(BUTTON_DISABLED))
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
        .when_some(props.terminal.as_ref(), |section, terminal| {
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
            (BUTTON_BG, BORDER, BUTTON_HOVER)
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
    terminal: &TerminalActionProps,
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
            .hover(|button| button.bg(rgb(BUTTON_HOVER)))
            .on_click(dispatch.callback(UiEvent::ControlPanelAction(terminal.action.clone())))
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

fn render_student_marks(marks: &StudentMarksProps) -> impl IntoElement {
    let control_color = control_accent_rgb(marks.control_state);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .border_t_1()
        .border_color(rgb(BORDER))
        .pt_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .text_xs()
                .text_color(rgb(MUTED))
                .child("STUDENT MARKS")
                .child("READ-ONLY"),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(BUTTON_DISABLED))
                .text_xs()
                .child(
                    div()
                        .text_color(rgb(TEXT))
                        .truncate()
                        .child(marks.line_one.clone()),
                )
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(marks.line_two.clone()),
                )
                .child(
                    div()
                        .text_color(rgb(control_color))
                        .truncate()
                        .child(marks.control_label.clone()),
                ),
        )
}

fn render_transfer_bar(bar: &TransferActionBarProps, dispatch: &UiDispatcher) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .border_t_1()
        .border_color(rgb(BORDER))
        .pt_2()
        .child(
            div()
                .text_xs()
                .text_color(rgb(MUTED))
                .truncate()
                .child(bar.header.clone()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(
                    bar.buttons
                        .iter()
                        .enumerate()
                        .map(|(index, button)| render_transfer_button(index, button, dispatch)),
                ),
        )
}

fn render_transfer_button(
    index: usize,
    button: &TransferActionButton,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let (bg, border, text, hover_bg) = match button.tone {
        TransferButtonTone::AcceptGreen => {
            (SELECTED, AIRCRAFT_SELECTED, AIRCRAFT_SELECTED, ACCEPT_HOVER_BG)
        }
        TransferButtonTone::RejectCoral => {
            (REJECT_BG, SID_MISMATCH_CORAL, SID_MISMATCH_CORAL, REJECT_HOVER_BG)
        }
        TransferButtonTone::CancelAmber => {
            (STOP_ACTIVE_BG, ANCHOR_HOVERED, ANCHOR_HOVERED, STOP_ACTIVE_HOVER_BG)
        }
        TransferButtonTone::OfferCyan => {
            (PILL_CYAN_BG, ANCHOR_MAIN, ANCHOR_MAIN, OFFER_HOVER_BG)
        }
    };
    div()
        .id(("control-panel-transfer", index))
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .bg(rgb(bg))
        .border_color(rgb(border))
        .text_xs()
        .text_color(rgb(text))
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(hover_bg)))
        .on_click(dispatch.callback(UiEvent::ControlPanelAction(button.action.clone())))
        .child(button.label.clone())
}
