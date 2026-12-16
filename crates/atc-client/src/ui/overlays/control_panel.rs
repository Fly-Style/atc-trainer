use gpui::{div, prelude::*, px, rgb, ElementId, Entity, FontWeight};

use crate::{
    core::{
        instructor::{
            panel::{
                ActionButton, AirborneControlProps, ControlPanelAction, ControlPanelProps,
                PatternControlBody, PatternControlProps, PatternSelectorPill, RouteSlotProps,
                RunwayControlProps, StudentMarksProps, TransferActionBarProps,
                CONTROL_PANEL_INSET, CONTROL_PANEL_WIDTH,
            },
            vectoring::AirborneEditField,
        },
        workspace::UserIntent,
        UiTone,
    },
    ui::{
        text_input::TextInput,
        theme::{
            control_accent_rgb, ANCHOR_HOVERED, ANCHOR_MAIN, BORDER, BUTTON_DISABLED, MUTED, TEXT,
            VECTOR_ORANGE,
        },
        widgets::{
            action_button, badge, button_grid, close_button, overlay_shell, section, value_chip,
            ButtonSize,
        },
        UiDispatcher, UiEvent,
    },
};

use super::route_box::render_route_box;

pub(crate) fn render_control_panel(
    props: &ControlPanelProps,
    airborne_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let motion_color = if props.motion_status.is_amber() {
        ANCHOR_HOVERED
    } else {
        MUTED
    };

    overlay_shell("aircraft-control-panel", CONTROL_PANEL_WIDTH)
        .absolute()
        .top(CONTROL_PANEL_INSET)
        .right(CONTROL_PANEL_INSET)
        .max_w_full()
        .when_some(props.max_height, |card, max_h| card.max_h(max_h))
        .gap_2()
        .p_3()
        .overflow_hidden()
        .overflow_y_scroll()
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
                .child(badge(props.state_label, props.state_tone)),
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
        .when_some(props.airborne.as_ref(), |card, airborne| {
            card.child(render_airborne_section(airborne, airborne_input, dispatch))
        })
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
                    action_button(
                        "control-panel-flight-plan",
                        "Flight Plan",
                        UiTone::Neutral,
                        true,
                        ButtonSize::Regular,
                        false,
                        dispatch.intent_callback(UserIntent::OpenFlightPlan),
                    )
                    .w_full(),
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
        .child(close_button(
            "control-panel-close",
            false,
            dispatch.intent_callback(UserIntent::SelectAircraft(None)),
        ))
}

fn panel_button(
    id: impl Into<ElementId>,
    button: &ActionButton,
    size: ButtonSize,
    flex_fill: bool,
    dispatch: &UiDispatcher,
) -> gpui::Stateful<gpui::Div> {
    action_button(
        id,
        button.label.clone(),
        button.tone,
        button.enabled,
        size,
        flex_fill,
        dispatch.callback(UiEvent::ControlPanelAction(button.action.clone())),
    )
}

fn render_selector_pill(
    id: impl Into<ElementId>,
    pill: &PatternSelectorPill,
    active_tone: UiTone,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    action_button(
        id,
        pill.label.clone(),
        if pill.active {
            active_tone
        } else {
            UiTone::Muted
        },
        true,
        ButtonSize::Compact,
        false,
        dispatch.callback(UiEvent::ControlPanelAction(pill.action.clone())),
    )
    .when(pill.active, |el| el.font_weight(FontWeight::SEMIBOLD))
}

fn render_airborne_section(
    airborne: &AirborneControlProps,
    airborne_input: Option<&Entity<TextInput>>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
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
                .child(div().text_xs().text_color(rgb(MUTED)).child("AIRBORNE"))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(VECTOR_ORANGE))
                        .child(airborne.envelope_hint.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .child(value_chip(
                    "airborne-edit-hdg",
                    "HDG",
                    airborne.heading_label.clone(),
                    airborne.active_editor == Some(AirborneEditField::Heading),
                    dispatch.callback(UiEvent::ControlPanelAction(
                        ControlPanelAction::OpenAirborneEditor(AirborneEditField::Heading),
                    )),
                ))
                .child(
                    panel_button(
                        "airborne-toggle-vector",
                        &airborne.vector_button,
                        ButtonSize::Compact,
                        false,
                        dispatch,
                    )
                    .font_weight(FontWeight::SEMIBOLD),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .children(airborne.turn_pills.iter().enumerate().map(|(index, pill)| {
                    render_selector_pill(("airborne-turn-pill", index), pill, UiTone::Orange, dispatch)
                }))
                .children(airborne.heading_steps.iter().enumerate().map(|(index, btn)| {
                    panel_button(("airborne-step-btn", index), btn, ButtonSize::Compact, true, dispatch)
                })),
        )
        .child(render_step_row(30, &airborne.orbit_buttons, dispatch))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .pt_1()
                .child(value_chip(
                    "airborne-edit-alt",
                    "ALT",
                    airborne.altitude_label.clone(),
                    airborne.active_editor == Some(AirborneEditField::Altitude),
                    dispatch.callback(UiEvent::ControlPanelAction(
                        ControlPanelAction::OpenAirborneEditor(AirborneEditField::Altitude),
                    )),
                ))
                .child(div().text_xs().text_color(rgb(MUTED)).child("click to type")),
        )
        .child(render_step_row(10, &airborne.altitude_steps, dispatch))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .pt_1()
                .child(value_chip(
                    "airborne-edit-spd",
                    "SPD",
                    airborne.speed_label.clone(),
                    airborne.active_editor == Some(AirborneEditField::Speed),
                    dispatch.callback(UiEvent::ControlPanelAction(
                        ControlPanelAction::OpenAirborneEditor(AirborneEditField::Speed),
                    )),
                ))
                .child(panel_button(
                    "airborne-resume-speed",
                    &airborne.resume_speed_button,
                    ButtonSize::Compact,
                    false,
                    dispatch,
                )),
        )
        .child(render_step_row(20, &airborne.speed_steps, dispatch))
        .when_some(
            airborne.active_editor_label.zip(airborne_input),
            |container, (label, input)| {
                container.child(render_airborne_inline_editor(label, input, dispatch))
            },
        )
        .when_some(airborne.edit_hint.as_ref(), |container, hint| {
            container.child(
                div()
                    .text_xs()
                    .text_color(rgb(ANCHOR_HOVERED))
                    .child(hint.clone()),
            )
        })
}

fn render_step_row(
    id_offset: usize,
    buttons: &[ActionButton],
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .flex()
        .gap_1()
        .children(buttons.iter().enumerate().map(|(index, btn)| {
            panel_button(
                ("airborne-step-btn", id_offset + index),
                btn,
                ButtonSize::Compact,
                true,
                dispatch,
            )
        }))
}

fn render_airborne_inline_editor(
    label: &'static str,
    input: &Entity<TextInput>,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1()
        .pt_1()
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(VECTOR_ORANGE))
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(input.clone()))
        .child(action_button(
            "airborne-input-set",
            "Set",
            UiTone::Active,
            true,
            ButtonSize::Compact,
            false,
            dispatch.callback(UiEvent::SubmitAirborneInput),
        ))
        .child(action_button(
            "airborne-input-cancel",
            "×",
            UiTone::Muted,
            true,
            ButtonSize::Compact,
            false,
            dispatch.callback(UiEvent::ControlPanelAction(
                ControlPanelAction::DismissAirborneEditor,
            )),
        ))
}

fn render_runway_section(
    runway: &RunwayControlProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let button_rows = button_grid(&runway.buttons, 2, |index, button| {
        panel_button(
            ("control-panel-runway", index),
            button,
            ButtonSize::Regular,
            true,
            dispatch,
        )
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
        .when_some(runway.go_around.as_ref(), |container, button| {
            container.child(panel_button(
                ("control-panel-runway", 10usize),
                button,
                ButtonSize::Regular,
                true,
                dispatch,
            ))
        })
        .when_some(runway.cue, |container, cue| {
            container.child(div().text_xs().text_color(rgb(MUTED)).child(cue))
        })
}

fn render_pattern_section(
    pattern: &PatternControlProps,
    dispatch: &UiDispatcher,
) -> impl IntoElement {
    let container = section(pattern.header.clone());
    match &pattern.body {
        PatternControlBody::Active {
            summary,
            leg_label,
            maneuver_badge,
            maneuvers,
            depart_buttons,
        } => {
            let maneuver_rows = button_grid(maneuvers, 2, |index, button| {
                panel_button(
                    ("control-panel-runway", 100 + index),
                    button,
                    ButtonSize::Regular,
                    true,
                    dispatch,
                )
            });
            let badge_tone = if maneuver_badge.is_some() {
                UiTone::Warning
            } else {
                UiTone::Info
            };
            container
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
                        .child(badge(maneuver_badge.unwrap_or(*leg_label), badge_tone)),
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
                                    panel_button(
                                        ("control-panel-pattern-chip", 200 + idx),
                                        button,
                                        ButtonSize::Compact,
                                        false,
                                        dispatch,
                                    )
                                }),
                            )),
                    )
                })
        }
        PatternControlBody::Join {
            runways,
            directions,
            leg_buttons,
            cue,
            via_legs,
            vfr_buttons,
        } => {
            let leg_rows = button_grid(leg_buttons, 2, |index, button| {
                panel_button(
                    ("control-panel-runway", 300 + index),
                    button,
                    ButtonSize::Regular,
                    true,
                    dispatch,
                )
            });
            container
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(div().flex().flex_wrap().gap_1().children(
                            runways.iter().enumerate().map(|(idx, pill)| {
                                render_selector_pill(("pat-rwy", idx), pill, UiTone::Info, dispatch)
                            }),
                        ))
                        .child(div().flex().flex_shrink_0().gap_1().children(
                            directions.iter().enumerate().map(|(idx, pill)| {
                                render_selector_pill(("pat-dir", idx), pill, UiTone::Info, dispatch)
                            }),
                        )),
                )
                .children(leg_rows)
                .when_some(*cue, |el, cue| {
                    el.child(div().text_xs().text_color(rgb(MUTED)).child(cue))
                })
                .when(!vfr_buttons.is_empty(), |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .pt_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div().text_xs().text_color(rgb(MUTED)).child("VIA VFR →"),
                                    )
                                    .children(via_legs.iter().enumerate().map(|(idx, pill)| {
                                        render_selector_pill(
                                            ("pat-via", idx),
                                            pill,
                                            UiTone::Info,
                                            dispatch,
                                        )
                                    })),
                            )
                            .child(div().flex().flex_wrap().gap_1().children(
                                vfr_buttons.iter().enumerate().map(|(idx, button)| {
                                    panel_button(
                                        ("control-panel-pattern-chip", 400 + idx),
                                        button,
                                        ButtonSize::Compact,
                                        false,
                                        dispatch,
                                    )
                                }),
                            )),
                    )
                })
        }
    }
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
                .child(panel_button(
                    "control-panel-move",
                    &props.move_button,
                    ButtonSize::Regular,
                    true,
                    dispatch,
                ))
                .child(panel_button(
                    "control-panel-stop",
                    &props.stop_button,
                    ButtonSize::Regular,
                    true,
                    dispatch,
                )),
        )
        .when_some(props.terminal.as_ref(), |container, terminal| {
            container.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        panel_button(
                            "control-panel-terminal",
                            terminal,
                            ButtonSize::Regular,
                            false,
                            dispatch,
                        )
                        .w_full(),
                    )
                    .when_some(props.terminal_disabled_reason, |el, reason| {
                        el.child(div().text_xs().text_color(rgb(MUTED)).child(reason))
                    }),
            )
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
    section(bar.header.clone()).child(
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(bar.buttons.iter().enumerate().map(|(index, button)| {
                panel_button(
                    ("control-panel-transfer", index),
                    button,
                    ButtonSize::Regular,
                    true,
                    dispatch,
                )
            })),
    )
}
