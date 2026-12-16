use std::fmt::Write as _;

use atc_shared::{
    aircraft::{
        AircraftState, FlightRuleType, LabelControlState, LandingOption, PendingTransfer,
        PhysicalAircraftState, TurnDirection,
    },
    pattern::{PatternDirection, PatternLeg, DEFAULT_PATTERN_HEIGHT_FT, OVERHEAD_JOIN_HEIGHT_FT},
    performance::AircraftPerformance,
    GroundState,
};
use gpui::{px, Bounds, Pixels, SharedString};

use crate::core::{
    flight_plan::format_type_and_wake,
    lists::format_climb_altitude,
    role::{ClientRole, InstructorInteraction, InteractionMode},
    UiTone,
};

use super::{
    action::{ActionOffer, AircraftAction},
    context::OpsContext,
    ground::{
        self, ground_state_label, ground_state_tone, is_pushback_in_progress, motion_status,
        MotionStatus,
    },
    pattern::{
        self, pattern_leg_compact_code, pattern_leg_short_label, pattern_maneuver_badge,
        PatternActiveOffers, PatternDepartKind, PatternJoinOffers, DIRECT_JOIN_LEGS,
    },
    route::{route_box_props, RouteBoxProps},
    runway::{self, active_clearance_summary, landing_option_short_label},
    transfer::{
        self, control_visual_state, short_position_tag, ControlVisualState, TransferOffers,
    },
    vectoring::{
        self, current_altitude_ft, current_heading_u16, current_speed_kt, format_altitude_label,
        step_aviation_heading, AirborneEditField,
    },
};

pub(crate) const CONTROL_PANEL_WIDTH: Pixels = px(280.0);
pub(crate) const CONTROL_PANEL_INSET: Pixels = px(12.0);

const ORBIT_LEFT_LABEL: &str = "Orbit L";
const ORBIT_RIGHT_LABEL: &str = "Orbit R";

#[derive(Debug, Clone, PartialEq)]
pub enum ControlPanelAction {
    Run(AircraftAction),
    PickLanding(LandingOption),
    ToggleVectorHeading,
    SetVectorTurnDirection(TurnDirection),
    OpenAirborneEditor(AirborneEditField),
    DismissAirborneEditor,
    SelectPatternJoinRunway(String),
    SelectPatternJoinDirection(PatternDirection),
    SelectPatternViaLeg(PatternLeg),
}

/// Single action button inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionButton {
    pub label: SharedString,
    pub tone: UiTone,
    pub enabled: bool,
    pub action: ControlPanelAction,
}

/// Compact contextual `RUNWAY` control section inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq)]
pub struct RunwayControlProps {
    pub header: SharedString,
    pub clearance_summary: Option<SharedString>,
    pub buttons: Vec<ActionButton>,
    pub go_around: Option<ActionButton>,
    pub cue: Option<&'static str>,
}

/// Selectable pill inside the VFR pattern join or airborne turn section.
#[derive(Debug, Clone, PartialEq)]
pub struct PatternSelectorPill {
    pub label: SharedString,
    pub action: ControlPanelAction,
    pub active: bool,
}

/// Mode-specific body for the compact `TRAFFIC PATTERN` section inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq)]
pub enum PatternControlBody {
    Active {
        summary: SharedString,
        leg_label: &'static str,
        maneuver_badge: Option<&'static str>,
        maneuvers: Vec<ActionButton>,
        depart_buttons: Vec<ActionButton>,
    },
    Join {
        runways: Vec<PatternSelectorPill>,
        directions: [PatternSelectorPill; 2],
        leg_buttons: Vec<ActionButton>,
        cue: Option<&'static str>,
        via_legs: Vec<PatternSelectorPill>,
        vfr_buttons: Vec<ActionButton>,
    },
}

/// Compact VFR traffic pattern control section inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq)]
pub struct PatternControlProps {
    pub header: SharedString,
    pub body: PatternControlBody,
}

/// Compact 3-line read-only summary of student marks displayed inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentMarksProps {
    pub line_one: SharedString,
    pub line_two: SharedString,
    pub control_label: SharedString,
    pub control_state: ControlVisualState,
}

/// Single-row contextual `TRANSFER` action bar inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq)]
pub struct TransferActionBarProps {
    pub header: SharedString,
    pub buttons: Vec<ActionButton>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RouteSlotProps {
    /// Active/editable slot mounting the shared Route Box view model (`#69`).
    Editable(RouteBoxProps),
    /// Disabled slot for pre-taxi, terminal, and airborne states with a concise cue.
    Disabled { cue: &'static str },
}

/// Compact airborne vectoring section inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq)]
pub struct AirborneControlProps {
    pub envelope_hint: SharedString,
    pub vector_button: ActionButton,
    pub heading_label: SharedString,
    pub turn_pills: [PatternSelectorPill; 3],
    pub heading_steps: [ActionButton; 2],
    pub altitude_label: SharedString,
    pub altitude_steps: [ActionButton; 4],
    pub speed_label: SharedString,
    pub speed_steps: [ActionButton; 2],
    pub resume_speed_button: ActionButton,
    pub orbit_buttons: [ActionButton; 2],
    pub active_editor: Option<AirborneEditField>,
    pub active_editor_label: Option<&'static str>,
    pub edit_hint: Option<SharedString>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ControlPanelProps {
    pub callsign: SharedString,
    pub type_and_wake: SharedString,
    pub speed_heading: SharedString,
    pub state_label: &'static str,
    pub route_slot: RouteSlotProps,
    pub airborne: Option<AirborneControlProps>,
    pub runway: Option<RunwayControlProps>,
    pub traffic_pattern: Option<PatternControlProps>,
    pub move_button: ActionButton,
    pub stop_button: ActionButton,
    pub terminal: Option<ActionButton>,
    pub terminal_disabled_reason: Option<&'static str>,
    pub student_marks: Option<StudentMarksProps>,
    pub transfer_bar: Option<TransferActionBarProps>,
    pub max_height: Option<Pixels>,
    pub state_tone: UiTone,
    pub motion_status: MotionStatus,
}

fn offer_button(
    label: impl Into<SharedString>,
    tone: UiTone,
    offer: ActionOffer,
) -> ActionButton {
    ActionButton {
        label: label.into(),
        tone,
        enabled: offer.enabled,
        action: ControlPanelAction::Run(offer.action),
    }
}

fn runway_control_props(
    interaction: &InstructorInteraction,
    ctx: &OpsContext<'_>,
) -> Option<RunwayControlProps> {
    let physical = &ctx.aircraft.physical;
    let runway_offers = runway::offers(ctx);
    let clearance_summary = physical.runway_clearance.as_ref().map(|clearance| {
        SharedString::from(active_clearance_summary(clearance, physical.movement_mode))
    });

    if let Some(takeoff) = runway_offers.takeoff {
        let header = if takeoff.post_stop_and_go {
            format!("RUNWAY · STOP & GO (RWY {})", takeoff.runway).into()
        } else {
            format!("RUNWAY · RWY {} TORA", takeoff.runway).into()
        };
        let mut buttons = vec![offer_button(
            format!("Takeoff RWY {}", takeoff.runway),
            UiTone::Active,
            takeoff.takeoff,
        )];
        if let Some((dir, tp_offer)) = takeoff.takeoff_into_pattern {
            buttons.push(offer_button(
                format!("Takeoff & TP ({})", dir.short_label()),
                UiTone::Info,
                tp_offer,
            ));
        }
        return Some(RunwayControlProps {
            header,
            clearance_summary,
            buttons,
            go_around: None,
            cue: None,
        });
    }

    if let Some(reject) = runway_offers.reject_takeoff {
        return Some(RunwayControlProps {
            header: SharedString::new_static("RUNWAY · TAKEOFF"),
            clearance_summary,
            buttons: vec![offer_button("Reject Takeoff", UiTone::Warning, reject)],
            go_around: None,
            cue: None,
        });
    }

    if let Some(landing) = runway_offers.landing {
        let go_around = runway_offers
            .go_around
            .map(|offer| offer_button("Go Around", UiTone::Warning, offer));

        if let Some(runway) = landing.in_pattern_runway {
            let buttons = landing
                .options
                .into_iter()
                .map(|option| {
                    let tone = if option == LandingOption::FullStop && landing.can_land {
                        UiTone::Info
                    } else {
                        UiTone::Neutral
                    };
                    ActionButton {
                        label: SharedString::new_static(landing_option_short_label(option)),
                        tone,
                        enabled: landing.can_land,
                        action: ControlPanelAction::Run(AircraftAction::PatternLand(option)),
                    }
                })
                .collect();
            let cue = if landing.awaits_landing_clearance {
                Some("NO LANDING CLEARANCE: will go around at TDZ")
            } else if let Some(reason) = landing.reason {
                Some(reason)
            } else {
                Some("Direct to pattern runway TDZ")
            };
            return Some(RunwayControlProps {
                header: format!("RWY {runway} · TDZ").into(),
                clearance_summary,
                buttons,
                go_around,
                cue,
            });
        }

        let picking_option = match interaction.mode {
            InteractionMode::PickLanding { option } => Some(option),
            _ => None,
        };
        let buttons = landing
            .options
            .into_iter()
            .map(|option| {
                let active = picking_option == Some(option);
                let tone = if active {
                    UiTone::Info
                } else {
                    UiTone::Neutral
                };
                ActionButton {
                    label: SharedString::new_static(landing_option_short_label(option)),
                    tone,
                    enabled: landing.can_land,
                    action: ControlPanelAction::PickLanding(option),
                }
            })
            .collect();
        let cue = if let Some(reason) = landing.reason {
            Some(reason)
        } else if picking_option.is_some() {
            Some("Click a TDZ anchor on the map · Esc to cancel")
        } else {
            Some("Select option, then click a TDZ anchor")
        };
        return Some(RunwayControlProps {
            header: SharedString::new_static("RUNWAY · TDZ"),
            clearance_summary,
            buttons,
            go_around,
            cue,
        });
    }

    if runway_offers.landing_roll {
        return Some(RunwayControlProps {
            header: SharedString::new_static("RUNWAY · LANDING ROLL"),
            clearance_summary,
            buttons: Vec::new(),
            go_around: None,
            cue: Some("Decelerating on runway — select taxi route to vacate once stopped"),
        });
    }

    None
}

fn active_pattern_control_props(active: PatternActiveOffers) -> PatternControlProps {
    let mut maneuvers = Vec::with_capacity(4);
    if let Some((label, offer)) = active.resume {
        maneuvers.push(offer_button(label, UiTone::Active, offer));
    }
    if let Some(offer) = active.extend_upwind {
        maneuvers.push(offer_button("Ext Upwind", UiTone::Warning, offer));
    }
    if let Some(offer) = active.extend_downwind {
        maneuvers.push(offer_button("Ext Downwind", UiTone::Warning, offer));
    }
    let orbit_tone = |enabled| {
        if enabled {
            UiTone::Neutral
        } else {
            UiTone::Warning
        }
    };
    maneuvers.push(offer_button(
        ORBIT_LEFT_LABEL,
        orbit_tone(active.orbit_left.enabled),
        active.orbit_left,
    ));
    maneuvers.push(offer_button(
        ORBIT_RIGHT_LABEL,
        orbit_tone(active.orbit_right.enabled),
        active.orbit_right,
    ));

    let depart_buttons = active
        .departures
        .into_iter()
        .map(|dep| {
            let (label, tone) = match dep.kind {
                PatternDepartKind::CurrentHeading(hdg) => {
                    (SharedString::from(format!("HDG {hdg:03}°")), UiTone::Neutral)
                }
                PatternDepartKind::CompassHeading(hdg) => {
                    (SharedString::from(format!("{hdg:03}°")), UiTone::Neutral)
                }
                PatternDepartKind::VfrPoint(name) => {
                    (SharedString::from(format!("→ {name}")), UiTone::Info)
                }
            };
            offer_button(label, tone, dep.offer)
        })
        .collect();

    PatternControlProps {
        header: format!("PATTERN · {DEFAULT_PATTERN_HEIGHT_FT:.0} FT AGL").into(),
        body: PatternControlBody::Active {
            summary: active.summary.into(),
            leg_label: active.leg.label(),
            maneuver_badge: pattern_maneuver_badge(active.maneuver),
            maneuvers,
            depart_buttons,
        },
    }
}

fn join_pattern_control_props(join: PatternJoinOffers) -> PatternControlProps {
    let runways = join
        .choices
        .iter()
        .map(|choice| PatternSelectorPill {
            label: choice.runway.clone().into(),
            action: ControlPanelAction::SelectPatternJoinRunway(choice.runway.clone()),
            active: choice.runway == join.selected_runway,
        })
        .collect();
    let directions = [
        PatternSelectorPill {
            label: SharedString::new_static("L"),
            action: ControlPanelAction::SelectPatternJoinDirection(PatternDirection::Left),
            active: join.selected_direction == PatternDirection::Left,
        },
        PatternSelectorPill {
            label: SharedString::new_static("R"),
            action: ControlPanelAction::SelectPatternJoinDirection(PatternDirection::Right),
            active: join.selected_direction == PatternDirection::Right,
        },
    ];

    let mut leg_buttons = Vec::with_capacity(5);
    for direct in join.direct_legs {
        let tone = if direct.leg == PatternLeg::Downwind {
            UiTone::Info
        } else {
            UiTone::Neutral
        };
        leg_buttons.push(offer_button(
            pattern_leg_short_label(direct.leg),
            tone,
            direct.offer,
        ));
    }
    leg_buttons.push(offer_button(
        format!("Overhead {OVERHEAD_JOIN_HEIGHT_FT:.0} ft"),
        UiTone::Neutral,
        join.overhead,
    ));

    let via_legs = DIRECT_JOIN_LEGS
        .map(|leg| PatternSelectorPill {
            label: SharedString::new_static(pattern_leg_compact_code(leg)),
            action: ControlPanelAction::SelectPatternViaLeg(leg),
            active: leg == join.via_leg,
        })
        .into();

    let vfr_buttons = join
        .vfr_joins
        .into_iter()
        .map(|(name, offer)| offer_button(format!("Via {name}"), UiTone::Neutral, offer))
        .collect();

    PatternControlProps {
        header: SharedString::new_static("PATTERN · JOIN"),
        body: PatternControlBody::Join {
            runways,
            directions,
            leg_buttons,
            cue: join.dead_side_cue,
            via_legs,
            vfr_buttons,
        },
    }
}

fn pattern_control_props(
    interaction: &InstructorInteraction,
    ctx: &OpsContext<'_>,
) -> Option<PatternControlProps> {
    if let Some(active) = pattern::active_offers(ctx) {
        return Some(active_pattern_control_props(active));
    }
    pattern::join_offers(ctx, &interaction.pattern_join).map(join_pattern_control_props)
}

fn terminal_action_props(
    ground: &ground::GroundOffers,
) -> (Option<ActionButton>, Option<&'static str>) {
    let Some(offer) = ground.terminal.as_ref() else {
        return (None, None);
    };
    let label = match offer.action {
        AircraftAction::MarkDepReady => "Mark Dep Ready",
        AircraftAction::Shutdown => "Shutdown",
        _ => return (None, None),
    };
    (
        Some(ActionButton {
            label: SharedString::new_static(label),
            tone: UiTone::Neutral,
            enabled: offer.enabled,
            action: ControlPanelAction::Run(offer.action.clone()),
        }),
        offer.reason,
    )
}

fn route_slot(interaction: &InstructorInteraction, ctx: &OpsContext<'_>) -> RouteSlotProps {
    use GroundState::{
        Arrived, Cleared, DepReady, Flight, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
    };
    let physical = &ctx.aircraft.physical;
    match physical.ground_state {
        Startup | Arrived | TaxiOut | TaxiIn => {
            RouteSlotProps::Editable(route_box_props(interaction, ctx.aircraft, ctx.anchors))
        }
        New | Cleared => RouteSlotProps::Disabled {
            cue: "Right-click label for clearance/pushback",
        },
        Pushback => {
            let cue = if is_pushback_in_progress(physical) {
                "Pushback in progress — right-click label once stopped"
            } else {
                "Right-click label for startup approval"
            };
            RouteSlotProps::Disabled { cue }
        }
        DepReady => RouteSlotProps::Disabled {
            cue: "Ready for departure — taxi route locked",
        },
        Shutdown => RouteSlotProps::Disabled {
            cue: "Aircraft shut down — no ground actions",
        },
        Flight => RouteSlotProps::Disabled {
            cue: "Airborne — ground controls unavailable",
        },
    }
}

#[must_use]
fn format_speed_heading(physical: &PhysicalAircraftState) -> SharedString {
    let speed = if physical.ground_speed_kt.is_finite() && physical.ground_speed_kt > 0.0 {
        physical.ground_speed_kt
    } else {
        0.0
    };
    let heading = atc_shared::aircraft::aviation_heading(f64::from(physical.heading_deg));

    if physical.ground_state == GroundState::Flight {
        let altitude = if physical.altitude_ft.is_finite() && physical.altitude_ft > 0.0 {
            physical.altitude_ft
        } else {
            0.0
        };
        let mut text = String::with_capacity(38);
        let _ = write!(
            text,
            "ALT {altitude:.0} ft · GS {speed:.0} kt · HDG {heading:03}°"
        );
        return SharedString::from(text);
    }

    let mut text = String::with_capacity(24);
    let _ = write!(text, "GS {speed:.0} kt · HDG {heading:03}°");
    SharedString::from(text)
}

fn push_token(target: &mut String, token: &str) {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return;
    }
    if !target.is_empty() {
        target.push_str(" · ");
    }
    target.push_str(trimmed);
}

#[must_use]
pub fn student_marks_props(aircraft: &AircraftState) -> StudentMarksProps {
    let student = &aircraft.student;
    let mut line_one = String::with_capacity(32);
    if let Some(status) = student.status.short_label() {
        push_token(&mut line_one, status);
    }
    if let Some(runway) = student.assigned_runway.as_deref() {
        push_token(&mut line_one, runway);
    }
    if aircraft.flight_plan.flight_rules == FlightRuleType::Vfr {
        push_token(&mut line_one, "VFR");
    } else if let Some(sid) = student.assigned_sid.as_deref() {
        push_token(&mut line_one, sid);
    }
    if let Some(climb) = format_climb_altitude(
        student.assigned_altitude_ft,
        aircraft.flight_plan.flight_rules,
    ) {
        push_token(&mut line_one, &climb);
    }
    let line_one: SharedString = if line_one.is_empty() {
        SharedString::new_static("No student marks")
    } else {
        line_one.into()
    };

    let mut line_two = String::with_capacity(40);
    if let Some(squawk) = student.assigned_squawk.as_deref() {
        push_token(&mut line_two, squawk);
    }
    if let Some(scratchpad) = student.scratchpad.as_deref() {
        push_token(&mut line_two, scratchpad);
    }
    let rules = match aircraft.flight_plan.flight_rules {
        FlightRuleType::Ifr => "IFR",
        FlightRuleType::Vfr => "VFR",
    };
    let adep = aircraft.flight_plan.departure_airfield.trim();
    let ades = aircraft.flight_plan.destination_airfield.trim();
    if !adep.is_empty() || !ades.is_empty() {
        if !line_two.is_empty() {
            line_two.push_str(" · ");
        }
        let _ = write!(line_two, "{rules} {adep}→{ades}");
    } else {
        push_token(&mut line_two, rules);
    }

    let control_state = control_visual_state(student);
    let control_label: SharedString = match &student.pending_transfer {
        Some(PendingTransfer::Inbound { from_position }) => {
            format!("INBOUND ← {from_position}").into()
        }
        Some(PendingTransfer::Outbound { to_position }) => {
            format!("ASSUMED → {to_position}").into()
        }
        None => match student.label_control {
            LabelControlState::Free => SharedString::new_static("FREE"),
            LabelControlState::Assumed => SharedString::new_static("ASSUMED"),
            LabelControlState::Transferred => match &student.transferred_to {
                Some(position) => format!("TRANSFERRED → {position}").into(),
                None => SharedString::new_static("TRANSFERRED"),
            },
        },
    };

    StudentMarksProps {
        line_one,
        line_two: line_two.into(),
        control_label,
        control_state,
    }
}

#[must_use]
pub fn transfer_action_bar_props(ctx: &OpsContext<'_>) -> Option<TransferActionBarProps> {
    let offers = transfer::offers(ctx)?;
    match offers {
        TransferOffers::Outbound {
            to_position,
            accept,
            reject,
        } => Some(TransferActionBarProps {
            header: format!("TRANSFER → {to_position}").into(),
            buttons: vec![
                ActionButton {
                    label: format!("Accept as {}", short_position_tag(to_position.as_str())).into(),
                    tone: UiTone::Active,
                    enabled: true,
                    action: ControlPanelAction::Run(accept.action),
                },
                ActionButton {
                    label: SharedString::new_static("Reject"),
                    tone: UiTone::Danger,
                    enabled: true,
                    action: ControlPanelAction::Run(reject.action),
                },
            ],
        }),
        TransferOffers::Inbound {
            from_position,
            cancel,
        } => Some(TransferActionBarProps {
            header: format!("TRANSFER ← {from_position}").into(),
            buttons: vec![ActionButton {
                label: SharedString::new_static("Cancel Inbound"),
                tone: UiTone::Warning,
                enabled: true,
                action: ControlPanelAction::Run(cancel.action),
            }],
        }),
        TransferOffers::Initiate { neighbors } => {
            let buttons = match neighbors.as_slice() {
                [] => return None,
                [single] => vec![ActionButton {
                    label: format!("Transfer as {}", short_position_tag(single.as_str())).into(),
                    tone: UiTone::Info,
                    enabled: true,
                    action: ControlPanelAction::Run(AircraftAction::InitiateInboundTransfer(
                        single.clone(),
                    )),
                }],
                many => many
                    .iter()
                    .map(|neighbor| ActionButton {
                        label: format!("← {}", short_position_tag(neighbor.as_str())).into(),
                        tone: UiTone::Info,
                        enabled: true,
                        action: ControlPanelAction::Run(AircraftAction::InitiateInboundTransfer(
                            neighbor.clone(),
                        )),
                    })
                    .collect(),
            };
            Some(TransferActionBarProps {
                header: SharedString::new_static("TRANSFER TO STUDENT"),
                buttons,
            })
        }
    }
}

fn airborne_control_props(
    interaction: &InstructorInteraction,
    ctx: &OpsContext<'_>,
) -> Option<AirborneControlProps> {
    let vec_offers = vectoring::offers(ctx.aircraft)?;
    let aircraft = ctx.aircraft;
    let perf = AircraftPerformance::for_model(aircraft.model());
    let (min_kt, max_kt) = perf.speed_envelope_kt();
    let max_alt = perf.max_altitude_i32();
    let targets = aircraft.physical.airborne_targets;
    let turn = interaction.vector_turn_direction;

    let base_hdg = targets
        .and_then(|t| t.heading_deg)
        .unwrap_or_else(|| current_heading_u16(aircraft));
    let heading_label: SharedString = match targets.and_then(|t| t.heading_deg) {
        Some(hdg) => format!("TGT {hdg:03}°").into(),
        None => format!("{base_hdg:03}°").into(),
    };

    let base_alt_ft = targets
        .and_then(|t| t.altitude_ft)
        .unwrap_or_else(|| current_altitude_ft(aircraft));
    let altitude_label: SharedString = match targets.and_then(|t| t.altitude_ft) {
        Some(alt) => format!(
            "TGT {}",
            format_altitude_label(alt, ctx.transition_altitude_ft)
        )
        .into(),
        None => format_altitude_label(base_alt_ft, ctx.transition_altitude_ft),
    };

    let base_spd_kt = targets
        .and_then(|t| t.speed_kt)
        .unwrap_or_else(|| current_speed_kt(aircraft));
    let speed_label: SharedString = match targets.and_then(|t| t.speed_kt) {
        Some(spd) => format!("{spd} kt").into(),
        None => SharedString::new_static("Normal"),
    };

    let make_alt_step = |label: &'static str, delta: i32| {
        let next = (base_alt_ft + delta).clamp(0, max_alt);
        ActionButton {
            label: SharedString::new_static(label),
            tone: UiTone::Neutral,
            enabled: next != base_alt_ft,
            action: ControlPanelAction::Run(AircraftAction::AssignAltitude(next)),
        }
    };
    let make_spd_step = |label: &'static str, delta: i16| {
        let raw = i32::from(base_spd_kt) + i32::from(delta);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped into u16 operating envelope bounds"
        )]
        let next = raw.clamp(i32::from(min_kt), i32::from(max_kt)) as u16;
        ActionButton {
            label: SharedString::new_static(label),
            tone: UiTone::Neutral,
            enabled: next != base_spd_kt || targets.and_then(|t| t.speed_kt).is_none(),
            action: ControlPanelAction::Run(AircraftAction::AssignSpeed(Some(next))),
        }
    };
    let vectoring_active = interaction.vector_trigger().is_some();
    let vector_button = ActionButton {
        label: SharedString::new_static(if vectoring_active {
            "Vectoring… ●"
        } else {
            "Vector (Ctrl)"
        }),
        tone: if vectoring_active {
            UiTone::Orange
        } else {
            UiTone::Neutral
        },
        enabled: true,
        action: ControlPanelAction::ToggleVectorHeading,
    };
    let active_editor = interaction.airborne_editor.as_ref().map(|e| e.field);
    let active_editor_label = active_editor.map(|field| match field {
        AirborneEditField::Heading => "HDG",
        AirborneEditField::Altitude => "ALT",
        AirborneEditField::Speed => "SPD",
    });

    Some(AirborneControlProps {
        envelope_hint: format!("{min_kt}–{max_kt} kt").into(),
        vector_button,
        heading_label,
        turn_pills: [
            PatternSelectorPill {
                label: SharedString::new_static("L"),
                action: ControlPanelAction::SetVectorTurnDirection(TurnDirection::Left),
                active: turn == TurnDirection::Left,
            },
            PatternSelectorPill {
                label: SharedString::new_static("Auto"),
                action: ControlPanelAction::SetVectorTurnDirection(TurnDirection::Shortest),
                active: turn == TurnDirection::Shortest,
            },
            PatternSelectorPill {
                label: SharedString::new_static("R"),
                action: ControlPanelAction::SetVectorTurnDirection(TurnDirection::Right),
                active: turn == TurnDirection::Right,
            },
        ],
        heading_steps: [
            ActionButton {
                label: SharedString::new_static("-10°"),
                tone: UiTone::Neutral,
                enabled: true,
                action: ControlPanelAction::Run(AircraftAction::AssignHeading {
                    heading_deg: step_aviation_heading(base_hdg, -10),
                    turn_direction: TurnDirection::Left,
                }),
            },
            ActionButton {
                label: SharedString::new_static("+10°"),
                tone: UiTone::Neutral,
                enabled: true,
                action: ControlPanelAction::Run(AircraftAction::AssignHeading {
                    heading_deg: step_aviation_heading(base_hdg, 10),
                    turn_direction: TurnDirection::Right,
                }),
            },
        ],
        altitude_label,
        altitude_steps: [
            make_alt_step("-1000", -1_000),
            make_alt_step("-500", -500),
            make_alt_step("+500", 500),
            make_alt_step("+1000", 1_000),
        ],
        speed_label,
        speed_steps: [make_spd_step("-10", -10), make_spd_step("+10", 10)],
        resume_speed_button: ActionButton {
            label: SharedString::new_static("Normal Spd"),
            tone: UiTone::Info,
            enabled: targets.and_then(|t| t.speed_kt).is_some(),
            action: ControlPanelAction::Run(AircraftAction::AssignSpeed(None)),
        },
        orbit_buttons: [
            offer_button(ORBIT_LEFT_LABEL, UiTone::Neutral, vec_offers.orbit_left),
            offer_button(ORBIT_RIGHT_LABEL, UiTone::Neutral, vec_offers.orbit_right),
        ],
        active_editor,
        active_editor_label,
        edit_hint: interaction
            .airborne_editor
            .as_ref()
            .and_then(|e| e.hint.clone()),
    })
}

#[must_use]
pub(crate) fn control_panel_props(
    role: &ClientRole,
    ctx: Option<&OpsContext<'_>>,
    map: Bounds<Pixels>,
) -> Option<ControlPanelProps> {
    let instructor = role.instructor()?;
    let selected_id = instructor.interaction.selected_aircraft.as_ref()?;
    let ctx = ctx.filter(|ctx| &ctx.aircraft.aircraft_id == selected_id)?;
    let aircraft = ctx.aircraft;
    let physical = &aircraft.physical;
    let ground_offers = ground::offers(physical);
    let vertical_margin = CONTROL_PANEL_INSET * 2.0;
    let max_height = (map.size.height > vertical_margin).then(|| map.size.height - vertical_margin);
    let (terminal, terminal_disabled_reason) = terminal_action_props(&ground_offers);

    Some(ControlPanelProps {
        callsign: SharedString::new(aircraft.callsign.as_str()),
        type_and_wake: format_type_and_wake(aircraft),
        speed_heading: format_speed_heading(physical),
        state_label: ground_state_label(physical.ground_state),
        route_slot: route_slot(&instructor.interaction, ctx),
        airborne: airborne_control_props(&instructor.interaction, ctx),
        runway: runway_control_props(&instructor.interaction, ctx),
        traffic_pattern: pattern_control_props(&instructor.interaction, ctx),
        move_button: ActionButton {
            label: SharedString::new_static("Move"),
            tone: UiTone::Neutral,
            enabled: ground_offers.move_ground.is_some_and(|o| o.enabled),
            action: ControlPanelAction::Run(AircraftAction::Move),
        },
        stop_button: ActionButton {
            label: SharedString::new_static("Stop"),
            tone: UiTone::Warning,
            enabled: ground_offers.stop_ground.is_some_and(|o| o.enabled),
            action: ControlPanelAction::Run(AircraftAction::Stop),
        },
        terminal,
        terminal_disabled_reason,
        student_marks: ctx.in_session.then(|| student_marks_props(aircraft)),
        transfer_bar: transfer_action_bar_props(ctx),
        max_height,
        state_tone: ground_state_tone(physical.ground_state),
        motion_status: motion_status(physical),
    })
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
            LandingOption, MovementMode, PendingTransfer, PhysicalAircraftState, RunwayClearance,
            StudentAircraftState, TurnDirection, WakeTurbulenceCategory,
        },
        ids::{AircraftId, AtcCallsign, PositionId, SectorId, SessionId, StudentToken},
        pattern::{
            PatternDeparture, PatternDirection, PatternJoinMode, PatternLeg, PatternManeuver,
            TrafficPatternDefinition, TrafficPatternState, VfrReportingPoint,
            DEFAULT_BASE_EXTENSION_NM, DEFAULT_DOWNWIND_OFFSET_NM, DEFAULT_UPWIND_EXTENSION_NM,
        },
        protocol::{CommandRejectedPayload, JoinStudentResponse, ServerEvent, TrainerCommand},
        role::StudentPositionType,
        session::AtcPosition,
        AnchorCapability, AnchorSpeedClass, GroundAnchorId, GroundState, PushbackPlan,
    };
    use gpui::{point, px, size, Bounds};

    use super::{
        control_panel_props, ActionButton, ControlPanelAction, PatternControlBody, RouteSlotProps,
    };
    use crate::{
        core::{
            instructor::{
                action::AircraftAction,
                context::OpsContext,
                ground::{motion_status, MotionStatus},
                menu::{context_menu_props, MenuAction},
                vectoring::AirborneEditField,
            },
            role::{
                ClientRole, InstructorInteraction, InstructorRoleState, InstructorSubmenu,
                InteractionMode, OpenMenu, PatternJoinDraft, StudentRoleState,
            },
            view_model::{ScreenViewModel, WorkspaceViewModel},
            workspace::{RuntimeEvent, UserIntent, WorkspaceConfig, WorkspaceEffect, WorkspaceState},
        },
        sector::Anchor,
    };

    const TORA_36L: (f64, f64) = (50.321_247_5, 30.879_337_5);
    const TDZ_36L: (f64, f64) = (50.324_584_2, 30.879_592_4);
    const TDZ_18R: (f64, f64) = (50.348_259_5, 30.881_309_3);

    fn sample_aircraft(ground_state: GroundState) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new("ac_101"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: String::new(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                movement_mode: MovementMode::Holding,
                stand_label: Some("101".into()),
                ground_state,
                ..PhysicalAircraftState::parked_at(50.335, 30.887, 90.0)
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    fn vfr_aircraft(
        ground_state: GroundState,
        (lat_deg, lon_deg): (f64, f64),
        traffic_pattern: Option<TrafficPatternState>,
    ) -> AircraftState {
        let mut ac = sample_aircraft(ground_state);
        ac.callsign = "URVFR".into();
        ac.aircraft_type = "C172".into();
        ac.wake_turbulence = WakeTurbulenceCategory::Light;
        ac.flight_plan.flight_rules = FlightRuleType::Vfr;
        ac.physical.lat_deg = lat_deg;
        ac.physical.lon_deg = lon_deg;
        if ground_state == GroundState::Flight {
            ac.physical.movement_mode = MovementMode::Airborne;
            ac.physical.altitude_ft = 1_500.0;
            ac.physical.ground_speed_kt = 90.0;
            ac.physical.air_speed_kt = Some(90.0);
        }
        ac.physical.traffic_pattern = traffic_pattern;
        ac
    }

    fn anchor(id: &str, (lat_deg, lon_deg): (f64, f64), caps: &[AnchorCapability]) -> Anchor {
        Anchor {
            ground: atc_shared::GroundAnchor {
                id: id.into(),
                lat_deg,
                lon_deg,
                speed_class: AnchorSpeedClass::Main,
                capabilities: caps.to_vec(),
            },
            position: [0.0, 0.0],
        }
    }

    fn ukbb_anchors() -> Vec<Anchor> {
        use AnchorCapability::{Taxi, Tdz, Tora};
        vec![
            anchor("RWY-36L-TORA", TORA_36L, &[Taxi, Tora]),
            anchor("RWY-36L-TDZ", TDZ_36L, &[Tdz]),
            anchor("RWY-18R-TDZ", TDZ_18R, &[Tdz]),
        ]
    }

    fn ukbb_published() -> Vec<TrafficPatternDefinition> {
        vec![TrafficPatternDefinition {
            runway: "36L".into(),
            direction: PatternDirection::Left,
            pattern_altitude_ft: 1_500.0,
            downwind_offset_nm: DEFAULT_DOWNWIND_OFFSET_NM,
            upwind_extension_nm: DEFAULT_UPWIND_EXTENSION_NM,
            base_extension_nm: DEFAULT_BASE_EXTENSION_NM,
        }]
    }

    fn instructor_selecting(aircraft_id: &AircraftId, mode: InteractionMode) -> ClientRole {
        ClientRole::Instructor(Box::new(InstructorRoleState {
            interaction: InstructorInteraction {
                selected_aircraft: Some(aircraft_id.clone()),
                mode,
                ..Default::default()
            },
            ..InstructorRoleState::default()
        }))
    }

    fn student_role() -> ClientRole {
        ClientRole::Student(StudentRoleState::Admitted {
            address: "http://127.0.0.1:8080".into(),
            admission: Box::new(JoinStudentResponse {
                student_token: StudentToken::new("stu_1"),
                session_id: SessionId::new("sess_1"),
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                sector_id: SectorId::new("sec_1"),
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
            }),
            interaction: Box::default(),
        })
    }

    fn map_bounds() -> Bounds<gpui::Pixels> {
        Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0)))
    }

    #[test]
    fn hides_panel_when_no_aircraft_selected_or_in_student_mode() {
        let aircraft = sample_aircraft(GroundState::TaxiOut);
        let ctx = OpsContext::new(&aircraft, &[]);
        let unselected = ClientRole::Instructor(Box::default());
        let wrong_selection =
            instructor_selecting(&AircraftId::new("ac_other"), InteractionMode::Idle);
        let selected = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);

        assert!(control_panel_props(&unselected, Some(&ctx), map_bounds()).is_none());
        assert!(control_panel_props(&wrong_selection, Some(&ctx), map_bounds()).is_none());
        assert!(control_panel_props(&selected, None, map_bounds()).is_none());
        assert!(control_panel_props(&selected, Some(&ctx), map_bounds()).is_some());
        assert!(control_panel_props(&student_role(), Some(&ctx), map_bounds()).is_none());
    }

    #[test]
    fn formats_live_telemetry_and_motion_status_including_occupancy_autostop() {
        let mut aircraft = sample_aircraft(GroundState::TaxiOut);
        aircraft.physical.movement_mode = MovementMode::Taxiing;
        aircraft.physical.ground_speed_kt = 14.6;
        aircraft.physical.heading_deg = 271.2;
        let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);

        let moving =
            control_panel_props(&role, Some(&OpsContext::new(&aircraft, &[])), map_bounds())
                .unwrap();
        assert_eq!(moving.callsign.as_ref(), "AUI101");
        assert_eq!(moving.type_and_wake.as_ref(), "B738/M");
        assert_eq!(moving.state_label, "TAXI OUT");
        assert_eq!(moving.speed_heading.as_ref(), "GS 15 kt · HDG 271°");
        assert_eq!(moving.motion_status, MotionStatus::Moving);

        aircraft.physical.movement_mode = MovementMode::Holding;
        aircraft.physical.ground_speed_kt = 0.0;
        aircraft.physical.auto_stopped_for_occupancy = true;
        let auto_stopped =
            control_panel_props(&role, Some(&OpsContext::new(&aircraft, &[])), map_bounds())
                .unwrap();
        assert_eq!(
            auto_stopped.motion_status,
            MotionStatus::AutoStoppedOccupancy
        );
        assert!(auto_stopped.motion_status.is_amber());
        assert_eq!(
            motion_status(&PhysicalAircraftState {
                auto_stopped_for_occupancy: false,
                active_pushback: Some(PushbackPlan {
                    anchor_id: GroundAnchorId::new("PB-1"),
                    facing_deg: 180,
                    with_startup: true,
                }),
                ..aircraft.physical.clone()
            }),
            MotionStatus::PushingBack
        );
    }

    #[test]
    fn projects_route_slot_editable_or_disabled_with_cues_across_all_ten_states() {
        for state in [
            GroundState::Startup,
            GroundState::Arrived,
            GroundState::TaxiOut,
            GroundState::TaxiIn,
        ] {
            let aircraft = sample_aircraft(state);
            let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
            let props =
                control_panel_props(&role, Some(&OpsContext::new(&aircraft, &[])), map_bounds())
                    .unwrap();
            assert!(matches!(props.route_slot, RouteSlotProps::Editable(_)));
        }
        for state in [
            GroundState::New,
            GroundState::Cleared,
            GroundState::Pushback,
            GroundState::DepReady,
            GroundState::Shutdown,
            GroundState::Flight,
        ] {
            let aircraft = sample_aircraft(state);
            let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
            let props =
                control_panel_props(&role, Some(&OpsContext::new(&aircraft, &[])), map_bounds())
                    .unwrap();
            assert!(matches!(props.route_slot, RouteSlotProps::Disabled { .. }));
        }
    }

    #[test]
    fn ground_menu_and_panel_parity() {
        for (state, terminal_action) in [
            (GroundState::TaxiOut, AircraftAction::MarkDepReady),
            (GroundState::TaxiIn, AircraftAction::Shutdown),
        ] {
            for taxiing in [false, true] {
                let mut aircraft = sample_aircraft(state);
                aircraft
                    .physical
                    .active_ground_route
                    .push(GroundAnchorId::new("A1"));
                aircraft.physical.movement_mode = if taxiing {
                    MovementMode::Taxiing
                } else {
                    MovementMode::Holding
                };
                let ctx = OpsContext::new(&aircraft, &[]);
                let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
                let panel = control_panel_props(&role, Some(&ctx), map_bounds()).unwrap();
                let menu_interaction = InstructorInteraction {
                    selected_aircraft: Some(aircraft.aircraft_id.clone()),
                    menu: Some(OpenMenu::new(point(px(120.0), px(120.0)))),
                    ..Default::default()
                };
                let menu = context_menu_props(&menu_interaction, &ctx, map_bounds()).unwrap();

                let menu_has = |act: &AircraftAction| {
                    menu.rows
                        .iter()
                        .any(|r| r.action.as_ref() == Some(&MenuAction::Run(act.clone())))
                };
                assert_eq!(panel.move_button.enabled, menu_has(&AircraftAction::Move));
                assert_eq!(panel.stop_button.enabled, menu_has(&AircraftAction::Stop));
                assert_eq!(
                    panel.terminal.as_ref().is_some_and(|t| t.enabled),
                    menu_has(&terminal_action)
                );
                assert!(matches!(
                    panel.terminal,
                    Some(ActionButton {
                        action: ControlPanelAction::Run(ref act),
                        ..
                    }) if act == &terminal_action
                ));
            }
        }
    }

    #[test]
    fn runway_menu_and_panel_parity_including_d7_and_d8() {
        let anchors = ukbb_anchors();
        let published = ukbb_published();

        // 1. Pattern DOWNWIND -> both disabled with identical reason text (D7)
        let downwind = vfr_aircraft(
            GroundState::Flight,
            (50.33, 30.85),
            Some(TrafficPatternState {
                runway: "36L".into(),
                direction: PatternDirection::Left,
                leg: PatternLeg::Downwind,
                maneuver: PatternManeuver::Normal,
                joining_via: None,
                overhead_joining: false,
            }),
        );
        let ctx = OpsContext {
            published_patterns: &published,
            ..OpsContext::new(&downwind, &anchors)
        };
        let panel = control_panel_props(
            &instructor_selecting(&downwind.aircraft_id, InteractionMode::Idle),
            Some(&ctx),
            map_bounds(),
        )
        .unwrap();
        let menu = context_menu_props(
            &InstructorInteraction {
                selected_aircraft: Some(downwind.aircraft_id.clone()),
                menu: Some(OpenMenu::new(point(px(120.0), px(120.0)))),
                ..Default::default()
            },
            &ctx,
            map_bounds(),
        )
        .unwrap();
        let panel_reason = panel.runway.as_ref().and_then(|r| r.cue);
        assert_eq!(panel_reason, Some("Land on BASE-TO-FINAL only"));
        assert!(menu
            .rows
            .iter()
            .any(|r| r.action.is_none() && r.label.as_ref() == "Land on BASE-TO-FINAL only"));

        // 2. Pattern BASE-TO-FINAL without TDZ anchor -> identical missing-TDZ reason text (D7)
        let base_no_tdz = vfr_aircraft(
            GroundState::Flight,
            (50.31, 30.87),
            Some(TrafficPatternState {
                runway: "36L".into(),
                direction: PatternDirection::Left,
                leg: PatternLeg::BaseToFinal,
                maneuver: PatternManeuver::Normal,
                joining_via: None,
                overhead_joining: false,
            }),
        );
        let no_tdz_ctx = OpsContext::new(&base_no_tdz, &[]);
        let panel_no_tdz = control_panel_props(
            &instructor_selecting(&base_no_tdz.aircraft_id, InteractionMode::Idle),
            Some(&no_tdz_ctx),
            map_bounds(),
        )
        .unwrap();
        let menu_no_tdz = context_menu_props(
            &InstructorInteraction {
                selected_aircraft: Some(base_no_tdz.aircraft_id.clone()),
                menu: Some(OpenMenu::new(point(px(120.0), px(120.0)))),
                ..Default::default()
            },
            &no_tdz_ctx,
            map_bounds(),
        )
        .unwrap();
        assert!(menu_no_tdz.rows.iter().any(|r| {
            r.action.is_none() && r.label.as_ref() == "No TDZ anchor for pattern runway"
        }));
        assert!(panel_no_tdz
            .runway
            .as_ref()
            .unwrap()
            .buttons
            .iter()
            .all(|b| !b.enabled));

        // 3. Airborne outside pattern -> both enable PickLanding + GoAround identically
        let mut approach = sample_aircraft(GroundState::Flight);
        approach.physical.movement_mode = MovementMode::Airborne;
        approach.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36L".into(),
            option: LandingOption::FullStop,
        });
        let app_ctx = OpsContext::new(&approach, &anchors);
        let panel_app = control_panel_props(
            &instructor_selecting(&approach.aircraft_id, InteractionMode::Idle),
            Some(&app_ctx),
            map_bounds(),
        )
        .unwrap();
        let menu_app = context_menu_props(
            &InstructorInteraction {
                selected_aircraft: Some(approach.aircraft_id.clone()),
                menu: Some(OpenMenu::new(point(px(120.0), px(120.0)))),
                ..Default::default()
            },
            &app_ctx,
            map_bounds(),
        )
        .unwrap();
        assert_eq!(
            panel_app.runway.as_ref().unwrap().go_around.is_some(),
            menu_app
                .rows
                .iter()
                .any(|r| r.action == Some(MenuAction::Run(AircraftAction::GoAround)))
        );
        for opt in [
            LandingOption::FullStop,
            LandingOption::TouchAndGo,
            LandingOption::LowPass,
            LandingOption::StopAndGo,
        ] {
            assert_eq!(
                panel_app
                    .runway
                    .as_ref()
                    .unwrap()
                    .buttons
                    .iter()
                    .any(|b| b.enabled && b.action == ControlPanelAction::PickLanding(opt)),
                menu_app
                    .rows
                    .iter()
                    .any(|r| r.action == Some(MenuAction::PickLanding(opt)))
            );
        }
    }

    #[test]
    fn pattern_menu_and_panel_parity_across_d2_d3_d4_d5() {
        let anchors = ukbb_anchors();
        let published = ukbb_published();
        let vfr_points = vec![VfrReportingPoint {
            name: "BRAVO".into(),
            lat_deg: 50.33,
            lon_deg: 30.80,
            altitude_ft: Some(1_500),
        }];

        // D3, D4, D5: Join pattern on dead side with via_leg = Crosswind
        let dead_side = vfr_aircraft(GroundState::Flight, (50.33, 30.92), None);
        let ctx = OpsContext {
            published_patterns: &published,
            vfr_points: &vfr_points,
            active_runway: Some("36L"),
            ..OpsContext::new(&dead_side, &anchors)
        };
        let draft = PatternJoinDraft {
            runway: Some("36L".into()),
            direction: Some(PatternDirection::Left),
            via_leg: Some(PatternLeg::Crosswind),
        };
        let role = ClientRole::Instructor(Box::new(InstructorRoleState {
            interaction: InstructorInteraction {
                selected_aircraft: Some(dead_side.aircraft_id.clone()),
                pattern_join: draft.clone(),
                ..Default::default()
            },
            ..Default::default()
        }));
        let panel = control_panel_props(&role, Some(&ctx), map_bounds()).unwrap();
        let menu_interaction = InstructorInteraction {
            selected_aircraft: Some(dead_side.aircraft_id.clone()),
            pattern_join: draft,
            menu: Some(OpenMenu {
                anchor: point(px(120.0), px(120.0)),
                submenu: Some(InstructorSubmenu::Pattern),
            }),
            ..Default::default()
        };
        let menu = context_menu_props(&menu_interaction, &ctx, map_bounds()).unwrap();

        let PatternControlBody::Join {
            leg_buttons,
            vfr_buttons,
            ..
        } = panel.traffic_pattern.unwrap().body
        else {
            panic!("expected join body");
        };
        let panel_enabled_joins: Vec<AircraftAction> = leg_buttons
            .iter()
            .chain(vfr_buttons.iter())
            .filter(|b| b.enabled)
            .filter_map(|b| match &b.action {
                ControlPanelAction::Run(a) => Some(a.clone()),
                _ => None,
            })
            .collect();
        let menu_enabled_joins: Vec<AircraftAction> = menu
            .rows
            .iter()
            .filter_map(|r| match &r.action {
                Some(MenuAction::Run(a @ AircraftAction::JoinTrafficPattern { .. })) => {
                    Some(a.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(panel_enabled_joins, menu_enabled_joins);
        // D3: Crosswind included in both!
        assert!(menu_enabled_joins.iter().any(|a| matches!(
            a,
            AircraftAction::JoinTrafficPattern {
                join: PatternJoinMode::Direct {
                    leg: PatternLeg::Crosswind
                },
                ..
            }
        )));
        // D4: Via BRAVO uses selected Crosswind leg in both!
        assert!(menu_enabled_joins.iter().any(|a| matches!(
            a,
            AircraftAction::JoinTrafficPattern {
                join: PatternJoinMode::ViaVfrPoint {
                    point_name,
                    target_leg: PatternLeg::Crosswind
                },
                ..
            } if point_name == "BRAVO"
        )));
        // D5: Dead-side Base/Final is shown disabled (not hidden) with cue in menu too!
        assert!(menu.rows.iter().any(|r| {
            r.indented
                && r.action.is_none()
                && r.label.contains("Base/Final")
                && r.detail.as_ref().map(AsRef::as_ref) == Some("Dead side")
        }));

        // D2: Active pattern departures match identically between menu and panel
        let active = vfr_aircraft(
            GroundState::Flight,
            (50.33, 30.85),
            Some(TrafficPatternState {
                runway: "36L".into(),
                direction: PatternDirection::Left,
                leg: PatternLeg::Downwind,
                maneuver: PatternManeuver::Normal,
                joining_via: None,
                overhead_joining: false,
            }),
        );
        let active_ctx = OpsContext {
            published_patterns: &published,
            vfr_points: &vfr_points,
            active_runway: Some("36L"),
            ..OpsContext::new(&active, &anchors)
        };
        let active_panel = control_panel_props(
            &instructor_selecting(&active.aircraft_id, InteractionMode::Idle),
            Some(&active_ctx),
            map_bounds(),
        )
        .unwrap();
        let active_menu = context_menu_props(
            &InstructorInteraction {
                selected_aircraft: Some(active.aircraft_id.clone()),
                menu: Some(OpenMenu {
                    anchor: point(px(120.0), px(120.0)),
                    submenu: Some(InstructorSubmenu::Pattern),
                }),
                ..Default::default()
            },
            &active_ctx,
            map_bounds(),
        )
        .unwrap();
        let PatternControlBody::Active { depart_buttons, .. } =
            active_panel.traffic_pattern.unwrap().body
        else {
            panic!("expected active pattern body");
        };
        let panel_departs: Vec<AircraftAction> = depart_buttons
            .iter()
            .filter_map(|b| match &b.action {
                ControlPanelAction::Run(a) => Some(a.clone()),
                _ => None,
            })
            .collect();
        let menu_departs: Vec<AircraftAction> = active_menu
            .rows
            .iter()
            .filter_map(|r| match &r.action {
                Some(MenuAction::Run(a @ AircraftAction::DepartPattern(_))) => Some(a.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(panel_departs, menu_departs);
        assert!(
            menu_departs.contains(&AircraftAction::DepartPattern(PatternDeparture::Heading {
                heading_deg: 270.0
            }))
        );
    }

    #[test]
    fn vectoring_and_transfer_menu_and_panel_parity_including_d1() {
        let mut airborne = sample_aircraft(GroundState::Flight);
        airborne.physical.movement_mode = MovementMode::Airborne;
        airborne.physical.altitude_ft = 3_000.0;
        airborne.physical.ground_speed_kt = 180.0;
        let del = AtcCallsign::new("UKBB_DEL");
        let twr = AtcCallsign::new("UKBB_1_TWR");
        let neighbors = [del.clone(), twr.clone()];
        let atc_positions = vec![
            AtcPosition {
                callsign: del.clone(),
                frequency_mhz: "130.275".into(),
            },
            AtcPosition {
                callsign: twr.clone(),
                frequency_mhz: "119.300".into(),
            },
        ];

        let ctx = OpsContext {
            in_session: true,
            emulated_neighbors: &neighbors,
            atc_positions: &atc_positions,
            ..OpsContext::new(&airborne, &[])
        };
        let panel = control_panel_props(
            &instructor_selecting(&airborne.aircraft_id, InteractionMode::Idle),
            Some(&ctx),
            map_bounds(),
        )
        .unwrap();
        let menu = context_menu_props(
            &InstructorInteraction {
                selected_aircraft: Some(airborne.aircraft_id.clone()),
                menu: Some(OpenMenu {
                    anchor: point(px(120.0), px(120.0)),
                    submenu: Some(InstructorSubmenu::Transfer),
                }),
                ..Default::default()
            },
            &ctx,
            map_bounds(),
        )
        .unwrap();

        // D1 parity: both panel and menu offer Orbit Left and Orbit Right outside a pattern.
        let panel_orbits: Vec<AircraftAction> = panel
            .airborne
            .as_ref()
            .unwrap()
            .orbit_buttons
            .iter()
            .filter(|b| b.enabled)
            .filter_map(|b| match &b.action {
                ControlPanelAction::Run(a) => Some(a.clone()),
                _ => None,
            })
            .collect();
        let menu_orbits: Vec<AircraftAction> = menu
            .rows
            .iter()
            .filter_map(|r| match &r.action {
                Some(MenuAction::Run(a @ AircraftAction::OrbitPattern(_))) => Some(a.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(panel_orbits, menu_orbits);
        assert_eq!(panel_orbits.len(), 2);

        // Transfer parity: same InitiateInboundTransfer actions offered for each neighbor.
        let panel_transfers: Vec<AircraftAction> = panel
            .transfer_bar
            .as_ref()
            .unwrap()
            .buttons
            .iter()
            .filter_map(|b| match &b.action {
                ControlPanelAction::Run(a) => Some(a.clone()),
                _ => None,
            })
            .collect();
        let menu_transfers: Vec<AircraftAction> = menu
            .rows
            .iter()
            .filter_map(|r| match &r.action {
                Some(MenuAction::Run(a @ AircraftAction::InitiateInboundTransfer(_))) => {
                    Some(a.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(panel_transfers, menu_transfers);

        // Outbound pending transfer parity.
        airborne.student.label_control = LabelControlState::Assumed;
        airborne.student.pending_transfer = Some(PendingTransfer::Outbound {
            to_position: twr.clone(),
        });
        let out_ctx = OpsContext {
            in_session: true,
            emulated_neighbors: &neighbors,
            atc_positions: &atc_positions,
            ..OpsContext::new(&airborne, &[])
        };
        let out_panel = control_panel_props(
            &instructor_selecting(&airborne.aircraft_id, InteractionMode::Idle),
            Some(&out_ctx),
            map_bounds(),
        )
        .unwrap();
        let out_menu = context_menu_props(
            &InstructorInteraction {
                selected_aircraft: Some(airborne.aircraft_id.clone()),
                menu: Some(OpenMenu::new(point(px(120.0), px(120.0)))),
                ..Default::default()
            },
            &out_ctx,
            map_bounds(),
        )
        .unwrap();
        let panel_out_actions: Vec<AircraftAction> = out_panel
            .transfer_bar
            .unwrap()
            .buttons
            .into_iter()
            .filter_map(|b| match b.action {
                ControlPanelAction::Run(a) => Some(a),
                _ => None,
            })
            .collect();
        let menu_out_actions: Vec<AircraftAction> = out_menu
            .rows
            .into_iter()
            .filter_map(|r| match r.action {
                Some(MenuAction::Run(
                    a @ (AircraftAction::AcceptOutboundTransfer
                    | AircraftAction::RejectOutboundTransfer),
                )) => Some(a),
                _ => None,
            })
            .collect();
        assert_eq!(panel_out_actions, menu_out_actions);
    }

    #[test]
    fn workspace_dispatches_control_panel_actions_and_opens_airborne_editor() {
        let mut aircraft = sample_aircraft(GroundState::Flight);
        aircraft.physical.movement_mode = MovementMode::Airborne;
        aircraft.physical.altitude_ft = 2_500.0;
        aircraft.physical.ground_speed_kt = 180.0;
        let snapshot = atc_shared::session::SessionState {
            session_id: SessionId::new("sess_1"),
            name: "Vector".into(),
            session_hash: atc_shared::ids::SessionHash::new("join-V"),
            status: atc_shared::session::SessionStatus::Running,
            sector_id: SectorId::new("sec_1"),
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
            atc_positions: Vec::new(),
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
            emulated_neighbors: Vec::new(),
            student_position: None,
            trainers: Vec::new(),
            aircraft: vec![aircraft.clone()],
            active_runway: "36R".into(),
            metar: String::new(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            server_time: time::OffsetDateTime::now_utc(),
            revision: 1,
        };
        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot)),
        )));
        workspace.apply(UserIntent::SelectAircraft(Some(
            aircraft.aircraft_id.clone(),
        )));

        let open = workspace.apply(UserIntent::ControlPanelAction(
            ControlPanelAction::OpenAirborneEditor(AirborneEditField::Heading),
        ));
        assert!(matches!(
            open.effects.as_slice(),
            [WorkspaceEffect::OpenAirborneInput { .. }]
        ));

        let step = workspace.apply(UserIntent::ControlPanelAction(
            ControlPanelAction::Run(AircraftAction::AssignHeading {
                heading_deg: 100,
                turn_direction: TurnDirection::Right,
            }),
        ));
        assert!(step.effects.iter().any(|e| matches!(
            e,
            WorkspaceEffect::SendTrainerCommand(cmd)
                if matches!(
                    cmd.as_ref(),
                    TrainerCommand::AssignHeading {
                        heading_deg: 100,
                        turn_direction: TurnDirection::Right,
                        ..
                    }
                )
        )));

        workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::CommandRejected(CommandRejectedPayload {
                correlation_id: "c1".into(),
                code: "bad_request".into(),
                message: "nope".into(),
            }),
        )));
        let vm = WorkspaceViewModel::project(&workspace, map_bounds());
        assert!(matches!(vm.screen, ScreenViewModel::Workspace(_)));
        assert_eq!(
            vm.error.as_ref().map(AsRef::as_ref),
            Some("Command rejected: nope")
        );
    }
}
