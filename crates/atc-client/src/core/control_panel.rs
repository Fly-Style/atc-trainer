use std::fmt::Write as _;

use atc_shared::{
    aircraft::{
        AircraftState, FlightRuleType, LabelControlState, LandingOption, MovementMode,
        PendingTransfer, PhysicalAircraftState, StudentAircraftState, TurnDirection,
    },
    ids::AtcCallsign,
    pattern::{
        PatternDeparture, PatternDirection, PatternJoinMode, PatternLeg, DEFAULT_PATTERN_HEIGHT_FT,
        OVERHEAD_JOIN_HEIGHT_FT,
    },
    performance::AircraftPerformance,
    protocol::TrainerCommand,
    GroundState,
};
use gpui::{px, Bounds, Pixels, SharedString};

use crate::sector::Anchor;

use super::{
    context_menu::ground_state_label,
    lists::format_climb_altitude,
    pattern_ops::{
        available_pattern_runways, build_depart_pattern_command, build_extend_downwind_command,
        build_extend_upwind_command, build_join_pattern_command, build_orbit_pattern_command,
        build_pattern_land_command, build_resume_pattern_command,
        build_takeoff_into_pattern_command, is_on_dead_side, pattern_leg_compact_code,
        pattern_leg_short_label, pattern_maneuver_badge, pattern_maneuver_eligibility,
        pattern_state_summary, preferred_pattern_runway, published_direction_for,
        resume_action_label, PatternContext,
    },
    role::{ClientRole, InstructorInteraction, InteractionMode},
    route::{aircraft_ground_route, can_edit_ground_route, route_box_props, RouteBoxProps},
    runway_ops::{
        active_clearance_summary, build_go_around_command, build_reject_takeoff_command,
        build_takeoff_command, landing_option_short_label, runway_eligibility, LANDING_OPTIONS,
    },
    transfers::{control_visual_state, short_position_tag, ControlVisualState},
    vectoring::{
        build_assign_altitude_command, build_assign_heading_command, build_assign_speed_command,
        current_heading_u16, format_altitude_label, is_vectorable, step_aviation_heading,
        AirborneEditField,
    },
};

pub(crate) const CONTROL_PANEL_WIDTH: Pixels = px(280.0);
pub(crate) const CONTROL_PANEL_INSET: Pixels = px(12.0);

const ORBIT_LEFT_LABEL: &str = "Orbit L";
const ORBIT_RIGHT_LABEL: &str = "Orbit R";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlPanelAction {
    Move,
    Stop,
    MarkDepReady,
    Shutdown,
    Takeoff,
    TakeoffIntoPattern {
        direction: Option<PatternDirection>,
    },
    RejectTakeoff,
    PickLanding(LandingOption),
    PatternLand(LandingOption),
    GoAround,
    ToggleVectorHeading,
    SetVectorTurnDirection(TurnDirection),
    AssignHeading {
        heading_deg: u16,
        turn_direction: TurnDirection,
    },
    AssignAltitude(i32),
    AssignSpeed(Option<u16>),
    OpenAirborneEditor(AirborneEditField),
    DismissAirborneEditor,
    SelectPatternJoinRunway(String),
    SelectPatternJoinDirection(PatternDirection),
    SelectPatternViaLeg(PatternLeg),
    JoinTrafficPattern {
        runway: String,
        direction: PatternDirection,
        join: PatternJoinMode,
    },
    ExtendUpwind,
    ExtendDownwind,
    OrbitPattern(PatternDirection),
    ResumePattern,
    DepartPatternHeading(u16),
    DepartPatternVfr(String),
    AcceptOutboundTransfer,
    RejectOutboundTransfer,
    CancelInboundTransfer,
    InitiateInboundTransfer(AtcCallsign),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalGroundAction {
    MarkDepReady,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GroundMovementEligibility {
    pub terminal_action: Option<TerminalGroundAction>,
    pub starting_taxi: bool,
    pub can_move: bool,
    pub can_stop: bool,
    pub can_finish_taxi: bool,
}

#[must_use]
pub(crate) fn is_pushback_in_progress(physical: &PhysicalAircraftState) -> bool {
    physical.active_pushback.is_some() || physical.ground_speed_kt != 0.0
}

#[must_use]
pub(crate) fn ground_movement_eligibility(
    physical: &PhysicalAircraftState,
) -> GroundMovementEligibility {
    use GroundState::{Arrived, Startup, TaxiIn, TaxiOut};

    if !can_edit_ground_route(physical.ground_state) {
        return GroundMovementEligibility {
            terminal_action: None,
            starting_taxi: false,
            can_move: false,
            can_stop: false,
            can_finish_taxi: false,
        };
    }

    let starting_taxi = matches!(physical.ground_state, Startup | Arrived);
    let has_route = !aircraft_ground_route(physical).is_empty();
    let taxiing = physical.movement_mode == MovementMode::Taxiing;
    let on_runway_roll = matches!(
        physical.movement_mode,
        MovementMode::Lineup | MovementMode::TakeoffRoll | MovementMode::LandingRoll
    );
    let stationary = physical.ground_speed_kt == 0.0 && !taxiing && !on_runway_roll;
    let can_finish_taxi = stationary
        && matches!(
            physical.movement_mode,
            MovementMode::Parked | MovementMode::Holding
        );
    let terminal_action = match physical.ground_state {
        TaxiOut => Some(TerminalGroundAction::MarkDepReady),
        TaxiIn => Some(TerminalGroundAction::Shutdown),
        _ => None,
    };

    GroundMovementEligibility {
        terminal_action,
        starting_taxi,
        can_move: has_route && stationary,
        can_stop: !starting_taxi && taxiing,
        can_finish_taxi,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroundStateTone {
    Green,
    Amber,
    Cyan,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionStatus {
    AutoStoppedOccupancy,
    PushingBack,
    Lineup,
    TakeoffRoll,
    LandingRoll,
    Airborne,
    Moving,
    Holding,
}

impl MotionStatus {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AutoStoppedOccupancy => "Auto-stopped: anchor occupied",
            Self::PushingBack => "Pushing back",
            Self::Lineup => "Lining up",
            Self::TakeoffRoll => "Takeoff roll",
            Self::LandingRoll => "Landing roll",
            Self::Airborne => "Airborne",
            Self::Moving => "Moving",
            Self::Holding => "Holding",
        }
    }

    #[must_use]
    pub const fn is_amber(self) -> bool {
        matches!(
            self,
            Self::AutoStoppedOccupancy
                | Self::PushingBack
                | Self::Lineup
                | Self::TakeoffRoll
                | Self::LandingRoll
        )
    }
}

/// Visual tone hint for a Tower runway button inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunwayButtonTone {
    Normal,
    AcceptGreen,
    ActiveCyan,
    WarnAmber,
}

/// Single runway command button inside the `RUNWAY` section of `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunwayActionButton {
    pub label: SharedString,
    pub action: ControlPanelAction,
    pub tone: RunwayButtonTone,
    pub enabled: bool,
}

/// Compact contextual `RUNWAY` control section inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunwayControlProps {
    pub header: SharedString,
    pub clearance_summary: Option<SharedString>,
    pub buttons: Vec<RunwayActionButton>,
    pub go_around: Option<RunwayActionButton>,
    pub cue: Option<&'static str>,
}

/// Selectable pill inside the VFR pattern join section (runway or L/R direction).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternSelectorPill {
    pub label: SharedString,
    pub action: ControlPanelAction,
    pub active: bool,
}

/// Mode-specific body for the compact `TRAFFIC PATTERN` section inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternControlBody {
    Active {
        summary: SharedString,
        leg_label: &'static str,
        maneuver_badge: Option<&'static str>,
        maneuvers: Vec<RunwayActionButton>,
        depart_buttons: Vec<RunwayActionButton>,
    },
    Join {
        runways: Vec<PatternSelectorPill>,
        directions: [PatternSelectorPill; 2],
        leg_buttons: Vec<RunwayActionButton>,
        cue: Option<&'static str>,
        via_legs: Vec<PatternSelectorPill>,
        vfr_buttons: Vec<RunwayActionButton>,
    },
}

/// Compact VFR traffic pattern control section inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternControlProps {
    pub header: SharedString,
    pub body: PatternControlBody,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalActionProps {
    pub label: &'static str,
    pub disabled_reason: Option<&'static str>,
    pub action: ControlPanelAction,
    pub enabled: bool,
}

/// Compact 3-line read-only summary of student marks displayed inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudentMarksProps {
    pub line_one: SharedString,
    pub line_two: SharedString,
    pub control_label: SharedString,
    pub control_state: ControlVisualState,
}

/// Visual tone hint for a contextual transfer button inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferButtonTone {
    AcceptGreen,
    RejectCoral,
    CancelAmber,
    OfferCyan,
}

/// Single button inside the contextual `TRANSFER` bar of `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferActionButton {
    pub label: SharedString,
    pub action: ControlPanelAction,
    pub tone: TransferButtonTone,
}

/// Single-row contextual `TRANSFER` action bar inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferActionBarProps {
    pub header: SharedString,
    pub buttons: Vec<TransferActionButton>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RouteSlotProps {
    /// Active/editable slot mounting the shared Route Box view model (`#69`).
    Editable(RouteBoxProps),
    /// Disabled slot for pre-taxi, terminal, and airborne states with a concise cue.
    Disabled { cue: &'static str },
}

/// Compact IFR airborne vectoring section inside `AIRCRAFT CONTROL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AirborneControlProps {
    pub envelope_hint: SharedString,
    pub vectoring_active: bool,
    pub heading_label: SharedString,
    pub turn_pills: [PatternSelectorPill; 3],
    pub heading_steps: [RunwayActionButton; 2],
    pub altitude_label: SharedString,
    pub altitude_steps: [RunwayActionButton; 4],
    pub speed_label: SharedString,
    pub speed_steps: [RunwayActionButton; 2],
    pub can_resume_speed: bool,
    pub orbit_buttons: [RunwayActionButton; 2],
    pub active_editor: Option<AirborneEditField>,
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
    pub terminal: Option<TerminalActionProps>,
    pub student_marks: Option<StudentMarksProps>,
    pub transfer_bar: Option<TransferActionBarProps>,
    pub max_height: Option<Pixels>,
    pub state_tone: GroundStateTone,
    pub motion_status: MotionStatus,
    pub can_move: bool,
    pub can_stop: bool,
}

#[must_use]
pub const fn ground_state_tone(state: GroundState) -> GroundStateTone {
    match state {
        GroundState::Startup | GroundState::TaxiOut | GroundState::TaxiIn => GroundStateTone::Green,
        GroundState::Pushback => GroundStateTone::Amber,
        GroundState::Cleared | GroundState::Arrived => GroundStateTone::Cyan,
        GroundState::New | GroundState::DepReady | GroundState::Shutdown | GroundState::Flight => {
            GroundStateTone::Muted
        }
    }
}

#[must_use]
pub fn motion_status(physical: &PhysicalAircraftState) -> MotionStatus {
    if physical.auto_stopped_for_occupancy {
        return MotionStatus::AutoStoppedOccupancy;
    }
    if physical.active_pushback.is_some() {
        return MotionStatus::PushingBack;
    }
    match physical.movement_mode {
        MovementMode::Pushback => return MotionStatus::PushingBack,
        MovementMode::Lineup => return MotionStatus::Lineup,
        MovementMode::TakeoffRoll => return MotionStatus::TakeoffRoll,
        MovementMode::LandingRoll => return MotionStatus::LandingRoll,
        MovementMode::Airborne => return MotionStatus::Airborne,
        MovementMode::Taxiing | MovementMode::Vacating => return MotionStatus::Moving,
        MovementMode::Parked | MovementMode::Holding => {}
    }
    if physical.ground_speed_kt > 0.0 {
        return MotionStatus::Moving;
    }
    MotionStatus::Holding
}

fn runway_control_props(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    anchors: &[Anchor],
    pattern_ctx: PatternContext<'_>,
) -> Option<RunwayControlProps> {
    let physical = &aircraft.physical;
    let eligibility = runway_eligibility(physical, anchors);
    let clearance_summary = physical
        .runway_clearance
        .as_ref()
        .map(|clearance| SharedString::from(active_clearance_summary(clearance, physical.movement_mode)));

    if let Some(runway) = eligibility.takeoff_runway {
        let header = if eligibility.post_stop_and_go {
            format!("RUNWAY · STOP & GO (RWY {runway})").into()
        } else {
            format!("RUNWAY · RWY {runway} TORA").into()
        };
        let mut buttons = vec![RunwayActionButton {
            label: format!("Takeoff RWY {runway}").into(),
            action: ControlPanelAction::Takeoff,
            tone: RunwayButtonTone::AcceptGreen,
            enabled: true,
        }];
        if eligibility.can_takeoff_into_pattern && aircraft.can_fly_traffic_pattern() {
            let dir = published_direction_for(pattern_ctx.published, &runway);
            buttons.push(RunwayActionButton {
                label: format!("Takeoff & TP ({})", dir.short_label()).into(),
                action: ControlPanelAction::TakeoffIntoPattern { direction: None },
                tone: RunwayButtonTone::ActiveCyan,
                enabled: true,
            });
        }
        return Some(RunwayControlProps {
            header,
            clearance_summary,
            buttons,
            go_around: None,
            cue: None,
        });
    }

    if eligibility.can_reject_takeoff {
        return Some(RunwayControlProps {
            header: SharedString::new_static("RUNWAY · TAKEOFF"),
            clearance_summary,
            buttons: vec![RunwayActionButton {
                label: SharedString::new_static("Reject Takeoff"),
                action: ControlPanelAction::RejectTakeoff,
                tone: RunwayButtonTone::WarnAmber,
                enabled: true,
            }],
            go_around: None,
            cue: None,
        });
    }

    if physical.ground_state == GroundState::Flight {
        if let Some(pattern) = physical.traffic_pattern.as_ref() {
            let buttons = LANDING_OPTIONS
                .into_iter()
                .map(|option| {
                    let tone = if option == LandingOption::FullStop && eligibility.can_land {
                        RunwayButtonTone::ActiveCyan
                    } else {
                        RunwayButtonTone::Normal
                    };
                    RunwayActionButton {
                        label: SharedString::new_static(landing_option_short_label(option)),
                        action: ControlPanelAction::PatternLand(option),
                        tone,
                        enabled: eligibility.can_land,
                    }
                })
                .collect();
            let go_around = eligibility.can_go_around.then_some(RunwayActionButton {
                label: SharedString::new_static("Go Around"),
                action: ControlPanelAction::GoAround,
                tone: RunwayButtonTone::WarnAmber,
                enabled: true,
            });
            let cue = if physical.awaits_landing_clearance() {
                Some("NO LANDING CLEARANCE: will go around at TDZ")
            } else if eligibility.pattern_landing_blocked {
                Some("Land on BASE-TO-FINAL only")
            } else if !eligibility.can_land {
                Some("No TDZ anchor for pattern runway")
            } else {
                Some("Direct to pattern runway TDZ")
            };
            return Some(RunwayControlProps {
                header: format!("RWY {} · TDZ", pattern.runway).into(),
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
        let buttons = LANDING_OPTIONS
            .into_iter()
            .map(|option| {
                let active = picking_option == Some(option);
                let tone = if active {
                    RunwayButtonTone::ActiveCyan
                } else {
                    RunwayButtonTone::Normal
                };
                RunwayActionButton {
                    label: SharedString::new_static(landing_option_short_label(option)),
                    action: ControlPanelAction::PickLanding(option),
                    tone,
                    enabled: eligibility.can_land,
                }
            })
            .collect();
        let go_around = eligibility.can_go_around.then_some(RunwayActionButton {
            label: SharedString::new_static("Go Around"),
            action: ControlPanelAction::GoAround,
            tone: RunwayButtonTone::WarnAmber,
            enabled: true,
        });
        let cue = if !eligibility.can_land {
            Some("No TDZ anchors for this airport")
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

    if physical.movement_mode == MovementMode::LandingRoll {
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

fn normalized_heading_u16(heading_deg: f32) -> u16 {
    let norm = if heading_deg.is_finite() {
        heading_deg.rem_euclid(360.0)
    } else {
        0.0
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "rem_euclid(360.0).round() is guaranteed finite in 0.0..=360.0"
    )]
    let rounded = (norm.round() as u16) % 360;
    rounded
}

#[expect(
    clippy::too_many_lines,
    reason = "Legacy pattern panel projection; scheduled for split in post-Phase 5 cleanup (#147)."
)]
fn pattern_control_props(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    anchors: &[Anchor],
    pattern_ctx: PatternContext<'_>,
) -> Option<PatternControlProps> {
    let physical = &aircraft.physical;
    if physical.ground_state != GroundState::Flight {
        return None;
    }

    if let Some(pattern) = physical.traffic_pattern.as_ref() {
        let elig = pattern_maneuver_eligibility(physical, anchors);
        let mut maneuvers = Vec::with_capacity(4);
        if let Some(resume_label) = resume_action_label(pattern.maneuver) {
            maneuvers.push(RunwayActionButton {
                label: SharedString::new_static(resume_label),
                action: ControlPanelAction::ResumePattern,
                tone: RunwayButtonTone::AcceptGreen,
                enabled: elig.can_resume,
            });
        }
        if elig.can_extend_upwind {
            maneuvers.push(RunwayActionButton {
                label: SharedString::new_static("Ext Upwind"),
                action: ControlPanelAction::ExtendUpwind,
                tone: RunwayButtonTone::WarnAmber,
                enabled: true,
            });
        }
        if elig.can_extend_downwind {
            maneuvers.push(RunwayActionButton {
                label: SharedString::new_static("Ext Downwind"),
                action: ControlPanelAction::ExtendDownwind,
                tone: RunwayButtonTone::WarnAmber,
                enabled: true,
            });
        }
        maneuvers.push(RunwayActionButton {
            label: SharedString::new_static(ORBIT_LEFT_LABEL),
            action: ControlPanelAction::OrbitPattern(PatternDirection::Left),
            tone: if elig.can_orbit_left {
                RunwayButtonTone::Normal
            } else {
                RunwayButtonTone::WarnAmber
            },
            enabled: elig.can_orbit_left,
        });
        maneuvers.push(RunwayActionButton {
            label: SharedString::new_static(ORBIT_RIGHT_LABEL),
            action: ControlPanelAction::OrbitPattern(PatternDirection::Right),
            tone: if elig.can_orbit_right {
                RunwayButtonTone::Normal
            } else {
                RunwayButtonTone::WarnAmber
            },
            enabled: elig.can_orbit_right,
        });

        let hdg = normalized_heading_u16(physical.heading_deg);
        let mut depart_buttons = vec![RunwayActionButton {
            label: format!("HDG {hdg:03}°").into(),
            action: ControlPanelAction::DepartPatternHeading(hdg),
            tone: RunwayButtonTone::Normal,
            enabled: elig.can_depart,
        }];
        depart_buttons.extend(
            [360, 45, 90, 135, 180, 225, 270, 315]
                .into_iter()
                .map(|heading| RunwayActionButton {
                    label: format!("{heading:03}°").into(),
                    action: ControlPanelAction::DepartPatternHeading(heading),
                    tone: RunwayButtonTone::Normal,
                    enabled: elig.can_depart,
                }),
        );
        for vfr in pattern_ctx.vfr_points {
            depart_buttons.push(RunwayActionButton {
                label: format!("→ {}", vfr.name).into(),
                action: ControlPanelAction::DepartPatternVfr(vfr.name.clone()),
                tone: RunwayButtonTone::ActiveCyan,
                enabled: elig.can_depart,
            });
        }

        return Some(PatternControlProps {
            header: format!("PATTERN · {DEFAULT_PATTERN_HEIGHT_FT:.0} FT AGL").into(),
            body: PatternControlBody::Active {
                summary: pattern_state_summary(pattern).into(),
                leg_label: pattern.leg.label(),
                maneuver_badge: pattern_maneuver_badge(pattern.maneuver),
                maneuvers,
                depart_buttons,
            },
        });
    }

    if !aircraft.can_fly_traffic_pattern() {
        return None;
    }
    let choices = available_pattern_runways(anchors, pattern_ctx.published);
    let default_choice = preferred_pattern_runway(&choices, pattern_ctx.active_runway)?;
    let selected_choice = interaction
        .pattern_join_runway
        .as_deref()
        .and_then(|rwy| choices.iter().find(|c| c.runway.eq_ignore_ascii_case(rwy)))
        .unwrap_or(default_choice);
    let selected_dir = interaction
        .pattern_join_direction
        .unwrap_or(selected_choice.default_direction);
    let selected_runway = selected_choice.runway.clone();

    let runways = choices
        .iter()
        .map(|choice| PatternSelectorPill {
            label: choice.runway.clone().into(),
            action: ControlPanelAction::SelectPatternJoinRunway(choice.runway.clone()),
            active: choice.runway == selected_runway,
        })
        .collect();
    let directions = [
        PatternSelectorPill {
            label: SharedString::new_static("L"),
            action: ControlPanelAction::SelectPatternJoinDirection(PatternDirection::Left),
            active: selected_dir == PatternDirection::Left,
        },
        PatternSelectorPill {
            label: SharedString::new_static("R"),
            action: ControlPanelAction::SelectPatternJoinDirection(PatternDirection::Right),
            active: selected_dir == PatternDirection::Right,
        },
    ];

    let dead_side = is_on_dead_side(
        physical,
        anchors,
        pattern_ctx.published,
        &selected_runway,
        selected_dir,
    );
    let mut leg_buttons = Vec::with_capacity(5);
    for leg in [
        PatternLeg::Upwind,
        PatternLeg::Crosswind,
        PatternLeg::Downwind,
        PatternLeg::BaseToFinal,
    ] {
        leg_buttons.push(RunwayActionButton {
            label: SharedString::new_static(pattern_leg_short_label(leg)),
            action: ControlPanelAction::JoinTrafficPattern {
                runway: selected_runway.clone(),
                direction: selected_dir,
                join: PatternJoinMode::Direct { leg },
            },
            tone: if leg == PatternLeg::Downwind {
                RunwayButtonTone::ActiveCyan
            } else {
                RunwayButtonTone::Normal
            },
            enabled: !(dead_side && leg == PatternLeg::BaseToFinal),
        });
    }
    leg_buttons.push(RunwayActionButton {
        label: format!("Overhead {OVERHEAD_JOIN_HEIGHT_FT:.0} ft").into(),
        action: ControlPanelAction::JoinTrafficPattern {
            runway: selected_runway.clone(),
            direction: selected_dir,
            join: PatternJoinMode::Overhead,
        },
        tone: RunwayButtonTone::Normal,
        enabled: true,
    });

    let via_leg = interaction.pattern_via_leg.unwrap_or(PatternLeg::Downwind);
    let via_legs = [
        PatternLeg::Upwind,
        PatternLeg::Crosswind,
        PatternLeg::Downwind,
        PatternLeg::BaseToFinal,
    ]
    .map(|leg| PatternSelectorPill {
        label: SharedString::new_static(pattern_leg_compact_code(leg)),
        action: ControlPanelAction::SelectPatternViaLeg(leg),
        active: leg == via_leg,
    })
    .into();
    let vfr_buttons = pattern_ctx
        .vfr_points
        .iter()
        .map(|vfr| RunwayActionButton {
            label: format!("Via {}", vfr.name).into(),
            action: ControlPanelAction::JoinTrafficPattern {
                runway: selected_runway.clone(),
                direction: selected_dir,
                join: PatternJoinMode::ViaVfrPoint {
                    point_name: vfr.name.clone(),
                    target_leg: via_leg,
                },
            },
            tone: RunwayButtonTone::Normal,
            enabled: true,
        })
        .collect();

    Some(PatternControlProps {
        header: SharedString::new_static("PATTERN · JOIN"),
        body: PatternControlBody::Join {
            runways,
            directions,
            leg_buttons,
            cue: dead_side.then_some("Base/Final: aircraft is on the far side of the runway"),
            via_legs,
            vfr_buttons,
        },
    })
}

const fn terminal_action_props(eligibility: GroundMovementEligibility) -> Option<TerminalActionProps> {
    match eligibility.terminal_action {
        Some(TerminalGroundAction::MarkDepReady) => Some(TerminalActionProps {
            label: "Mark Dep Ready",
            disabled_reason: if eligibility.can_finish_taxi {
                None
            } else {
                Some("Stop aircraft to mark ready")
            },
            action: ControlPanelAction::MarkDepReady,
            enabled: eligibility.can_finish_taxi,
        }),
        Some(TerminalGroundAction::Shutdown) => Some(TerminalActionProps {
            label: "Shutdown",
            disabled_reason: if eligibility.can_finish_taxi {
                None
            } else {
                Some("Stop aircraft to shut down")
            },
            action: ControlPanelAction::Shutdown,
            enabled: eligibility.can_finish_taxi,
        }),
        None => None,
    }
}

fn route_slot(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    anchors: &[Anchor],
) -> RouteSlotProps {
    use GroundState::{
        Arrived, Cleared, DepReady, Flight, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
    };
    let physical = &aircraft.physical;
    match physical.ground_state {
        Startup | Arrived | TaxiOut | TaxiIn => {
            RouteSlotProps::Editable(route_box_props(interaction, aircraft, anchors))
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
fn format_type_and_wake(aircraft: &AircraftState) -> SharedString {
    let wake = aircraft.wake_turbulence.as_code();
    let mut text = String::with_capacity(aircraft.aircraft_type.len() + 1 + wake.len());
    text.push_str(&aircraft.aircraft_type);
    text.push('/');
    text.push_str(wake);
    SharedString::from(text)
}

#[must_use]
fn format_speed_heading(physical: &PhysicalAircraftState) -> SharedString {
    let speed = if physical.ground_speed_kt.is_finite() && physical.ground_speed_kt > 0.0 {
        physical.ground_speed_kt
    } else {
        0.0
    };
    let heading_norm = if physical.heading_deg.is_finite() {
        physical.heading_deg.rem_euclid(360.0)
    } else {
        0.0
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "rem_euclid(360.0).round() is guaranteed finite in 0.0..=360.0"
    )]
    let heading = (heading_norm.round() as u16) % 360;

    if physical.ground_state == GroundState::Flight {
        let altitude = if physical.altitude_ft.is_finite() && physical.altitude_ft > 0.0 {
            physical.altitude_ft
        } else {
            0.0
        };
        let mut text = String::with_capacity(38);
        let _ = write!(text, "ALT {altitude:.0} ft · GS {speed:.0} kt · HDG {heading:03}°");
        return SharedString::from(text);
    }

    // Max typical length: "GS 999 kt · HDG 359°" (22 bytes including UTF-8 punctuation).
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
    let climb = format_climb_altitude(
        student.assigned_altitude_ft,
        aircraft.flight_plan.flight_rules,
    );
    if climb != "---" {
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
pub fn transfer_action_bar_props(
    student: &StudentAircraftState,
    emulated_neighbors: &[AtcCallsign],
) -> Option<TransferActionBarProps> {
    match &student.pending_transfer {
        Some(PendingTransfer::Outbound { to_position }) => Some(TransferActionBarProps {
            header: format!("TRANSFER → {to_position}").into(),
            buttons: vec![
                TransferActionButton {
                    label: format!("Accept as {}", short_position_tag(to_position.as_str())).into(),
                    tone: TransferButtonTone::AcceptGreen,
                    action: ControlPanelAction::AcceptOutboundTransfer,
                },
                TransferActionButton {
                    label: SharedString::new_static("Reject"),
                    tone: TransferButtonTone::RejectCoral,
                    action: ControlPanelAction::RejectOutboundTransfer,
                },
            ],
        }),
        Some(PendingTransfer::Inbound { from_position }) => Some(TransferActionBarProps {
            header: format!("TRANSFER ← {from_position}").into(),
            buttons: vec![TransferActionButton {
                label: SharedString::new_static("Cancel Inbound"),
                tone: TransferButtonTone::CancelAmber,
                action: ControlPanelAction::CancelInboundTransfer,
            }],
        }),
        None if student.label_control != LabelControlState::Assumed
            && !emulated_neighbors.is_empty() =>
        {
            let buttons = match emulated_neighbors {
                [single] => vec![TransferActionButton {
                    label: format!("Transfer as {}", short_position_tag(single.as_str())).into(),
                    tone: TransferButtonTone::OfferCyan,
                    action: ControlPanelAction::InitiateInboundTransfer(single.clone()),
                }],
                neighbors => neighbors
                    .iter()
                    .map(|neighbor| TransferActionButton {
                        label: format!("← {}", short_position_tag(neighbor.as_str())).into(),
                        tone: TransferButtonTone::OfferCyan,
                        action: ControlPanelAction::InitiateInboundTransfer(neighbor.clone()),
                    })
                    .collect(),
            };
            Some(TransferActionBarProps {
                header: SharedString::new_static("TRANSFER TO STUDENT"),
                buttons,
            })
        }
        None => None,
    }
}

fn airborne_control_props(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    transition_altitude_ft: i32,
) -> Option<AirborneControlProps> {
    if !is_vectorable(aircraft) {
        return None;
    }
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

    #[expect(
        clippy::cast_possible_truncation,
        reason = "aircraft altitude_ft is bounded well within i32"
    )]
    let current_alt_ft = if aircraft.physical.altitude_ft.is_finite() {
        (aircraft.physical.altitude_ft.max(0.0) / 100.0).round() as i32 * 100
    } else {
        0
    };
    let base_alt_ft = targets
        .and_then(|t| t.altitude_ft)
        .unwrap_or(current_alt_ft);
    let altitude_label: SharedString = match targets.and_then(|t| t.altitude_ft) {
        Some(alt) => format!("TGT {}", format_altitude_label(alt, transition_altitude_ft)).into(),
        None => format_altitude_label(base_alt_ft, transition_altitude_ft),
    };

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "sanitized ground_speed_kt is bounded well within u16"
    )]
    let current_spd_kt = if aircraft.physical.ground_speed_kt.is_finite() {
        aircraft.physical.ground_speed_kt.max(0.0).round() as u16
    } else {
        min_kt
    };
    let base_spd_kt = targets
        .and_then(|t| t.speed_kt)
        .unwrap_or_else(|| current_spd_kt.clamp(min_kt, max_kt));
    let speed_label: SharedString = match targets.and_then(|t| t.speed_kt) {
        Some(spd) => format!("{spd} kt").into(),
        None => SharedString::new_static("Normal"),
    };

    let make_alt_step = |label: &'static str, delta: i32| {
        let next = (base_alt_ft + delta).clamp(0, max_alt);
        RunwayActionButton {
            label: SharedString::new_static(label),
            action: ControlPanelAction::AssignAltitude(next),
            tone: RunwayButtonTone::Normal,
            enabled: next != base_alt_ft,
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
        RunwayActionButton {
            label: SharedString::new_static(label),
            action: ControlPanelAction::AssignSpeed(Some(next)),
            tone: RunwayButtonTone::Normal,
            enabled: next != base_spd_kt || targets.and_then(|t| t.speed_kt).is_none(),
        }
    };

    Some(AirborneControlProps {
        envelope_hint: format!("{min_kt}–{max_kt} kt").into(),
        vectoring_active: interaction.vector_trigger().is_some(),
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
            RunwayActionButton {
                label: SharedString::new_static("-10°"),
                action: ControlPanelAction::AssignHeading {
                    heading_deg: step_aviation_heading(base_hdg, -10),
                    turn_direction: TurnDirection::Left,
                },
                tone: RunwayButtonTone::Normal,
                enabled: true,
            },
            RunwayActionButton {
                label: SharedString::new_static("+10°"),
                action: ControlPanelAction::AssignHeading {
                    heading_deg: step_aviation_heading(base_hdg, 10),
                    turn_direction: TurnDirection::Right,
                },
                tone: RunwayButtonTone::Normal,
                enabled: true,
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
        can_resume_speed: targets.and_then(|t| t.speed_kt).is_some(),
        orbit_buttons: [
            (ORBIT_LEFT_LABEL, PatternDirection::Left),
            (ORBIT_RIGHT_LABEL, PatternDirection::Right),
        ]
        .map(|(label, direction)| RunwayActionButton {
            label: SharedString::new_static(label),
            action: ControlPanelAction::OrbitPattern(direction),
            tone: RunwayButtonTone::Normal,
            enabled: true,
        }),
        active_editor: interaction.airborne_editor,
        edit_hint: interaction.airborne_edit_hint.clone(),
    })
}

#[cfg(test)]
#[must_use]
pub(crate) fn control_panel_props(
    role: &ClientRole,
    aircraft: Option<&AircraftState>,
    anchors: &[Anchor],
    map: Bounds<Pixels>,
) -> Option<ControlPanelProps> {
    control_panel_props_with_patterns(
        role,
        aircraft,
        anchors,
        PatternContext::default(),
        map,
        false,
        &[],
        atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
    )
}

#[cfg(test)]
#[must_use]
pub(crate) fn control_panel_props_for_session(
    role: &ClientRole,
    aircraft: Option<&AircraftState>,
    anchors: &[Anchor],
    map: Bounds<Pixels>,
    in_session: bool,
    emulated_neighbors: &[AtcCallsign],
) -> Option<ControlPanelProps> {
    control_panel_props_with_patterns(
        role,
        aircraft,
        anchors,
        PatternContext::default(),
        map,
        in_session,
        emulated_neighbors,
        atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Pure projection takes explicit read-only session slices without coupling to WorkspaceState."
)]
#[must_use]
pub(crate) fn control_panel_props_with_patterns(
    role: &ClientRole,
    aircraft: Option<&AircraftState>,
    anchors: &[Anchor],
    pattern_ctx: PatternContext<'_>,
    map: Bounds<Pixels>,
    in_session: bool,
    emulated_neighbors: &[AtcCallsign],
    transition_altitude_ft: i32,
) -> Option<ControlPanelProps> {
    let instructor = role.instructor()?;
    let selected_id = instructor.interaction.selected_aircraft.as_ref()?;
    let aircraft = aircraft.filter(|aircraft| &aircraft.aircraft_id == selected_id)?;
    let physical = &aircraft.physical;
    let eligibility = ground_movement_eligibility(physical);
    let vertical_margin = CONTROL_PANEL_INSET * 2.0;
    let max_height = (map.size.height > vertical_margin).then(|| map.size.height - vertical_margin);

    Some(ControlPanelProps {
        callsign: SharedString::new(aircraft.callsign.as_str()),
        type_and_wake: format_type_and_wake(aircraft),
        speed_heading: format_speed_heading(physical),
        state_label: ground_state_label(physical.ground_state),
        route_slot: route_slot(&instructor.interaction, aircraft, anchors),
        airborne: airborne_control_props(&instructor.interaction, aircraft, transition_altitude_ft),
        runway: runway_control_props(&instructor.interaction, aircraft, anchors, pattern_ctx),
        traffic_pattern: pattern_control_props(
            &instructor.interaction,
            aircraft,
            anchors,
            pattern_ctx,
        ),
        terminal: terminal_action_props(eligibility),
        student_marks: in_session.then(|| student_marks_props(aircraft)),
        transfer_bar: in_session
            .then(|| transfer_action_bar_props(&aircraft.student, emulated_neighbors))
            .flatten(),
        max_height,
        state_tone: ground_state_tone(physical.ground_state),
        motion_status: motion_status(physical),
        can_move: eligibility.can_move,
        can_stop: eligibility.can_stop,
    })
}

#[cfg(test)]
#[must_use]
pub(crate) fn command_for_action(
    aircraft: &AircraftState,
    action: ControlPanelAction,
) -> Option<TrainerCommand> {
    command_for_action_in_session(aircraft, action, &[], &[])
}

#[must_use]
pub(crate) fn command_for_action_in_session(
    aircraft: &AircraftState,
    action: ControlPanelAction,
    anchors: &[Anchor],
    emulated_neighbors: &[AtcCallsign],
) -> Option<TrainerCommand> {
    let eligibility = ground_movement_eligibility(&aircraft.physical);
    let aircraft_id = aircraft.aircraft_id.clone();
    match action {
        ControlPanelAction::Move if eligibility.can_move => {
            Some(TrainerCommand::MoveGroundAircraft { aircraft_id })
        }
        ControlPanelAction::Stop if eligibility.can_stop => {
            Some(TrainerCommand::StopGroundAircraft { aircraft_id })
        }
        ControlPanelAction::MarkDepReady
            if eligibility.can_finish_taxi
                && eligibility.terminal_action == Some(TerminalGroundAction::MarkDepReady) =>
        {
            Some(TrainerCommand::MarkDepReady { aircraft_id })
        }
        ControlPanelAction::Shutdown
            if eligibility.can_finish_taxi
                && eligibility.terminal_action == Some(TerminalGroundAction::Shutdown) =>
        {
            Some(TrainerCommand::MarkShutdown { aircraft_id })
        }
        ControlPanelAction::Takeoff => build_takeoff_command(aircraft, anchors),
        ControlPanelAction::TakeoffIntoPattern { direction } => {
            build_takeoff_into_pattern_command(aircraft, anchors, direction)
        }
        ControlPanelAction::RejectTakeoff => build_reject_takeoff_command(aircraft),
        ControlPanelAction::PatternLand(option) => {
            build_pattern_land_command(aircraft, anchors, option)
        }
        ControlPanelAction::GoAround => build_go_around_command(aircraft),
        ControlPanelAction::AssignHeading {
            heading_deg,
            turn_direction,
        } => build_assign_heading_command(aircraft, heading_deg, turn_direction),
        ControlPanelAction::AssignAltitude(altitude_ft) => {
            build_assign_altitude_command(aircraft, altitude_ft)
        }
        ControlPanelAction::AssignSpeed(speed_kt) => {
            build_assign_speed_command(aircraft, speed_kt)
        }
        ControlPanelAction::JoinTrafficPattern {
            runway,
            direction,
            join,
        } => build_join_pattern_command(aircraft, anchors, &runway, Some(direction), join),
        ControlPanelAction::ExtendUpwind => build_extend_upwind_command(aircraft),
        ControlPanelAction::ExtendDownwind => build_extend_downwind_command(aircraft),
        ControlPanelAction::OrbitPattern(direction) => {
            build_orbit_pattern_command(aircraft, direction)
        }
        ControlPanelAction::ResumePattern => build_resume_pattern_command(aircraft),
        ControlPanelAction::DepartPatternHeading(heading_deg) => build_depart_pattern_command(
            aircraft,
            PatternDeparture::Heading {
                heading_deg: f32::from(heading_deg),
            },
        ),
        ControlPanelAction::DepartPatternVfr(point_name) => build_depart_pattern_command(
            aircraft,
            PatternDeparture::ViaVfrPoint { point_name },
        ),
        ControlPanelAction::AcceptOutboundTransfer
            if matches!(
                aircraft.student.pending_transfer,
                Some(PendingTransfer::Outbound { .. })
            ) =>
        {
            Some(TrainerCommand::AcceptOutboundTransfer { aircraft_id })
        }
        ControlPanelAction::RejectOutboundTransfer
            if matches!(
                aircraft.student.pending_transfer,
                Some(PendingTransfer::Outbound { .. })
            ) =>
        {
            Some(TrainerCommand::RejectOutboundTransfer { aircraft_id })
        }
        ControlPanelAction::CancelInboundTransfer
            if matches!(
                aircraft.student.pending_transfer,
                Some(PendingTransfer::Inbound { .. })
            ) =>
        {
            Some(TrainerCommand::CancelInboundTransfer { aircraft_id })
        }
        ControlPanelAction::InitiateInboundTransfer(from_position)
            if aircraft.student.label_control != LabelControlState::Assumed
                && aircraft.student.pending_transfer.is_none() =>
        {
            let canonical = emulated_neighbors.iter().find(|neighbor| {
                neighbor
                    .as_str()
                    .eq_ignore_ascii_case(from_position.as_str())
            })?;
            Some(TrainerCommand::InitiateInboundTransfer {
                aircraft_id,
                from_position: canonical.clone(),
            })
        }
        ControlPanelAction::Move
        | ControlPanelAction::Stop
        | ControlPanelAction::MarkDepReady
        | ControlPanelAction::Shutdown
        | ControlPanelAction::PickLanding(_)
        | ControlPanelAction::ToggleVectorHeading
        | ControlPanelAction::SetVectorTurnDirection(_)
        | ControlPanelAction::OpenAirborneEditor(_)
        | ControlPanelAction::DismissAirborneEditor
        | ControlPanelAction::SelectPatternJoinRunway(_)
        | ControlPanelAction::SelectPatternJoinDirection(_)
        | ControlPanelAction::SelectPatternViaLeg(_)
        | ControlPanelAction::AcceptOutboundTransfer
        | ControlPanelAction::RejectOutboundTransfer
        | ControlPanelAction::CancelInboundTransfer
        | ControlPanelAction::InitiateInboundTransfer(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, MovementMode,
            PhysicalAircraftState, SquawkMode, StudentAircraftState, WakeTurbulenceCategory,
        },
        ids::{AircraftId, PositionId, SectorId, SessionId, StudentToken},
        protocol::{CommandRejectedPayload, JoinStudentResponse, ServerEvent, TrainerCommand},
        role::StudentPositionType,
        GroundAnchorId, GroundState, PushbackPlan,
    };
    use gpui::{point, px, size, Bounds};

    use super::{
        command_for_action, control_panel_props, ground_state_tone, motion_status,
        ControlPanelAction, GroundStateTone, MotionStatus, RouteSlotProps, TerminalActionProps,
    };
    use crate::{
        core::{
            context_menu::{context_menu_props, MenuAction},
            role::{
                ClientRole, InstructorInteraction, InstructorRoleState, InteractionMode,
                StudentRoleState,
            },
            route::{RouteAnchorRow, RouteLegSpeed},
            view_model::{ScreenViewModel, WorkspaceViewModel},
            workspace::{WorkspaceConfig, WorkspaceEffect, WorkspaceIntent, WorkspaceState},
        },
        sector::Anchor,
    };
    use atc_shared::{AnchorCapability, AnchorSpeedClass};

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
                lat_deg: 50.335,
                lon_deg: 30.887,
                heading_deg: 90.0,
                altitude_ft: 0.0,
                ground_speed_kt: 0.0,
                air_speed_kt: None,
                vertical_speed_fpm: 0.0,
                movement_mode: MovementMode::Holding,
                squawk_mode: SquawkMode::Standby,
                squawk_code: None,
                stand_label: Some("101".into()),
                ground_state,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
                runway_clearance: None,
                traffic_pattern: None,
                airborne_targets: None,
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        }
    }

    fn instructor_selecting(aircraft_id: &AircraftId, mode: InteractionMode) -> ClientRole {
        ClientRole::Instructor(Box::new(InstructorRoleState {
            interaction: InstructorInteraction {
                selected_aircraft: Some(aircraft_id.clone()),
                mode,
                menu_anchor: None,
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
        Bounds::new(point(px(140.0), px(64.0)), size(px(1000.0), px(700.0)))
    }

    fn sample_session_state(aircraft: Vec<AircraftState>) -> atc_shared::session::SessionState {
        atc_shared::session::SessionState {
            session_id: SessionId::new("sess_1"),
            name: "Test".into(),
            session_hash: atc_shared::ids::SessionHash::new("join-TEST"),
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
            aircraft,
            active_runway: "36R".into(),
            metar: String::new(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            server_time: time::OffsetDateTime::UNIX_EPOCH,
            revision: 1,
        }
    }

    #[test]
    fn hides_panel_when_no_aircraft_selected_or_in_student_mode() {
        let aircraft = sample_aircraft(GroundState::TaxiOut);
        let unselected = ClientRole::Instructor(Box::default());
        assert!(control_panel_props(&unselected, Some(&aircraft), &[], map_bounds()).is_none());

        let wrong_selection = instructor_selecting(&AircraftId::new("ac_other"), InteractionMode::Idle);
        assert!(control_panel_props(&wrong_selection, Some(&aircraft), &[], map_bounds()).is_none());

        let selected = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
        assert!(control_panel_props(&selected, None, &[], map_bounds()).is_none());
        assert!(control_panel_props(&selected, Some(&aircraft), &[], map_bounds()).is_some());

        assert!(control_panel_props(&student_role(), Some(&aircraft), &[], map_bounds()).is_none());
        assert!(control_panel_props(
            &ClientRole::Student(StudentRoleState::JoinForm),
            Some(&aircraft),
            &[],
            map_bounds(),
        )
        .is_none());
    }

    #[test]
    fn classifies_pill_tone_for_all_ten_ground_states() {
        use GroundState::{
            Arrived, Cleared, DepReady, Flight, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
        };
        use GroundStateTone::{Amber, Cyan, Green, Muted};

        let cases = [
            (New, Muted, "NEW"),
            (Cleared, Cyan, "CLEARED"),
            (Pushback, Amber, "PUSHBACK"),
            (Startup, Green, "STARTUP"),
            (TaxiOut, Green, "TAXI OUT"),
            (DepReady, Muted, "DEP READY"),
            (Arrived, Cyan, "ARRIVED"),
            (TaxiIn, Green, "TAXI IN"),
            (Shutdown, Muted, "SHUTDOWN"),
            (Flight, Muted, "FLIGHT"),
        ];
        for (state, expected_tone, expected_label) in cases {
            assert_eq!(ground_state_tone(state), expected_tone, "{state:?}");
            let aircraft = sample_aircraft(state);
            let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
            let props = control_panel_props(&role, Some(&aircraft), &[], map_bounds())
                .expect("selected aircraft projects control panel");
            assert_eq!(props.state_tone, expected_tone, "{state:?}");
            assert_eq!(props.state_label, expected_label, "{state:?}");
            assert_eq!(props.callsign.as_ref(), "AUI101");
            assert_eq!(props.type_and_wake.as_ref(), "B738/M");
        }
    }

    #[test]
    fn formats_live_telemetry_and_motion_status_including_occupancy_autostop() {
        let mut aircraft = sample_aircraft(GroundState::TaxiOut);
        aircraft.physical.ground_speed_kt = 14.6;
        aircraft.physical.heading_deg = 359.7;
        aircraft.physical.movement_mode = MovementMode::Taxiing;
        let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);

        let moving = control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
        assert_eq!(moving.speed_heading.as_ref(), "GS 15 kt · HDG 000°");
        assert_eq!(moving.motion_status, MotionStatus::Moving);
        assert_eq!(moving.motion_status.label(), "Moving");

        // Zero speed right after Move command while Taxiing is still Moving.
        aircraft.physical.ground_speed_kt = 0.0;
        aircraft.physical.heading_deg = 90.0;
        assert_eq!(motion_status(&aircraft.physical), MotionStatus::Moving);

        // Stationary holding.
        aircraft.physical.movement_mode = MovementMode::Holding;
        let holding = control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
        assert_eq!(holding.speed_heading.as_ref(), "GS 0 kt · HDG 090°");
        assert_eq!(holding.motion_status, MotionStatus::Holding);
        assert_eq!(holding.motion_status.label(), "Holding");

        // Auto-stopped for anchor occupancy takes precedence.
        aircraft.physical.auto_stopped_for_occupancy = true;
        let auto_stopped = control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
        assert_eq!(
            auto_stopped.motion_status,
            MotionStatus::AutoStoppedOccupancy
        );
        assert_eq!(
            auto_stopped.motion_status.label(),
            "Auto-stopped: anchor occupied"
        );
        assert!(auto_stopped.motion_status.is_amber());

        // Active pushback.
        aircraft.physical.auto_stopped_for_occupancy = false;
        aircraft.physical.ground_state = GroundState::Pushback;
        aircraft.physical.movement_mode = MovementMode::Pushback;
        aircraft.physical.ground_speed_kt = 4.0;
        aircraft.physical.active_pushback = Some(PushbackPlan {
            anchor_id: GroundAnchorId::new("PB-101"),
            facing_deg: 270,
            with_startup: false,
        });
        assert_eq!(motion_status(&aircraft.physical), MotionStatus::PushingBack);
        assert_eq!(MotionStatus::PushingBack.label(), "Pushing back");

        // Finished pushback awaiting startup is Holding.
        aircraft.physical.active_pushback = None;
        aircraft.physical.movement_mode = MovementMode::Holding;
        aircraft.physical.ground_speed_kt = 0.0;
        assert_eq!(motion_status(&aircraft.physical), MotionStatus::Holding);

        // Non-finite and negative telemetry values clamp/wrap cleanly.
        aircraft.physical.ground_speed_kt = f32::NAN;
        aircraft.physical.heading_deg = -90.0;
        let wrapped = control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
        assert_eq!(wrapped.speed_heading.as_ref(), "GS 0 kt · HDG 270°");

        aircraft.physical.ground_speed_kt = -5.0;
        aircraft.physical.heading_deg = f32::INFINITY;
        let sanitized = control_panel_props(&role, Some(&aircraft), &[], Bounds::default()).unwrap();
        assert_eq!(sanitized.speed_heading.as_ref(), "GS 0 kt · HDG 000°");
        assert!(sanitized.max_height.is_none());
    }

    #[test]
    fn projects_route_slot_editable_or_disabled_with_cues_across_all_ten_states() {
        use GroundState::{
            Arrived, Cleared, DepReady, Flight, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
        };

        let catalog = [
            Anchor {
                id: "HOLD-C".into(),
                lat_deg: 50.335,
                lon_deg: 30.887,
                position: [0.0, 0.0],
                speed_class: AnchorSpeedClass::Standard,
                capabilities: vec![AnchorCapability::Taxi],
            },
            Anchor {
                id: "TWY-B1".into(),
                lat_deg: 50.336,
                lon_deg: 30.888,
                position: [100.0, 100.0],
                speed_class: AnchorSpeedClass::Main,
                capabilities: vec![AnchorCapability::Taxi],
            },
            Anchor {
                id: "TWY-B2".into(),
                lat_deg: 50.337,
                lon_deg: 30.888,
                position: [100.0, 200.0],
                speed_class: AnchorSpeedClass::Main,
                capabilities: vec![AnchorCapability::Taxi],
            },
        ];
        let a1 = GroundAnchorId::new("HOLD-C");
        let a2 = GroundAnchorId::new("TWY-B1");
        let a3 = GroundAnchorId::new("TWY-B2");

        // Taxi-editable draft states: Startup, Arrived project shared RouteBoxProps with leg speeds.
        for state in [Startup, Arrived] {
            let mut aircraft = sample_aircraft(state);
            aircraft.physical.draft_ground_route = vec![a1.clone(), a2.clone(), a3.clone()];
            aircraft.physical.active_ground_route = vec![GroundAnchorId::new("IGNORED")];
            let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::PickRoute);
            let props = control_panel_props(&role, Some(&aircraft), &catalog, map_bounds()).unwrap();
            let RouteSlotProps::Editable(route_box) = props.route_slot else {
                panic!("expected editable route box for {state:?}");
            };
            assert_eq!(route_box.header.as_ref(), "TAXI ROUTE (3 ANCHORS)");
            assert!(route_box.can_edit);
            assert!(route_box.picking);
            assert!(route_box.can_undo);
            assert!(route_box.can_clear);
            assert_eq!(
                route_box.rows,
                vec![
                    RouteAnchorRow {
                        anchor_id: "HOLD-C".into(),
                        index: 1,
                        leg_speed: Some(RouteLegSpeed::Standard15Kt),
                        is_current_target: true,
                    },
                    RouteAnchorRow {
                        anchor_id: "TWY-B1".into(),
                        index: 2,
                        leg_speed: Some(RouteLegSpeed::Standard15Kt),
                        is_current_target: false,
                    },
                    RouteAnchorRow {
                        anchor_id: "TWY-B2".into(),
                        index: 3,
                        leg_speed: Some(RouteLegSpeed::Main30Kt),
                        is_current_target: false,
                    },
                ],
                "{state:?}"
            );
        }

        // Taxi-editable active states: TaxiOut, TaxiIn project active route through shared RouteBoxProps.
        for state in [TaxiOut, TaxiIn] {
            let mut aircraft = sample_aircraft(state);
            aircraft.physical.active_ground_route = vec![a1.clone()];
            aircraft.physical.draft_ground_route = vec![GroundAnchorId::new("IGNORED")];
            let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
            let props = control_panel_props(&role, Some(&aircraft), &catalog, map_bounds()).unwrap();
            let RouteSlotProps::Editable(route_box) = props.route_slot else {
                panic!("expected editable route box for {state:?}");
            };
            assert_eq!(route_box.header.as_ref(), "TAXI ROUTE (1 ANCHOR)");
            assert!(route_box.can_edit);
            assert!(!route_box.picking);
            assert_eq!(route_box.rows.len(), 1);
            assert_eq!(route_box.rows[0].anchor_id.as_ref(), "HOLD-C");
            assert!(route_box.rows[0].is_current_target);
        }

        // Pre-taxi, terminal, and airborne states disable route editing with concise cues.
        for (state, active_pb, expected_cue) in [
            (New, false, "Right-click label for clearance/pushback"),
            (Cleared, false, "Right-click label for clearance/pushback"),
            (
                Pushback,
                true,
                "Pushback in progress — right-click label once stopped",
            ),
            (Pushback, false, "Right-click label for startup approval"),
            (DepReady, false, "Ready for departure — taxi route locked"),
            (Shutdown, false, "Aircraft shut down — no ground actions"),
            (Flight, false, "Airborne — ground controls unavailable"),
        ] {
            let mut aircraft = sample_aircraft(state);
            if active_pb {
                aircraft.physical.movement_mode = MovementMode::Pushback;
                aircraft.physical.active_pushback = Some(PushbackPlan {
                    anchor_id: GroundAnchorId::new("PB-101"),
                    facing_deg: 90,
                    with_startup: false,
                });
            }
            let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
            let props = control_panel_props(&role, Some(&aircraft), &catalog, map_bounds()).unwrap();
            assert_eq!(
                props.route_slot,
                RouteSlotProps::Disabled { cue: expected_cue },
                "{state:?} active_pb={active_pb}"
            );
            assert!(!props.can_move, "{state:?}");
            assert!(!props.can_stop, "{state:?}");
            assert!(props.terminal.is_none(), "{state:?}");
        }

        // Pushback cue parity with context menu: non-zero speed without active_pushback still counts as in progress.
        let mut coasting_pushback = sample_aircraft(Pushback);
        coasting_pushback.physical.ground_speed_kt = 3.0;
        let role = instructor_selecting(&coasting_pushback.aircraft_id, InteractionMode::Idle);
        let props =
            control_panel_props(&role, Some(&coasting_pushback), &catalog, map_bounds()).unwrap();
        assert_eq!(
            props.route_slot,
            RouteSlotProps::Disabled {
                cue: "Pushback in progress — right-click label once stopped",
            }
        );
        let menu_interaction = InstructorInteraction {
            selected_aircraft: Some(coasting_pushback.aircraft_id.clone()),
            mode: InteractionMode::Idle,
            menu_anchor: Some(point(px(200.0), px(200.0))),
            ..Default::default()
        };
        let menu = context_menu_props(&menu_interaction, &coasting_pushback, map_bounds()).unwrap();
        assert!(!menu
            .rows
            .iter()
            .any(|row| row.action == Some(MenuAction::ApproveStartup)));
    }

    #[test]
    fn enforces_movement_and_terminal_button_legality_and_matches_context_menu() {
        // Startup / Arrived: Move enabled only with draft route while stationary; no Stop, no terminal.
        for state in [GroundState::Startup, GroundState::Arrived] {
            let mut aircraft = sample_aircraft(state);
            let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
            let no_route = control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
            assert!(!no_route.can_move);
            assert!(!no_route.can_stop);
            assert!(no_route.terminal.is_none());

            aircraft
                .physical
                .draft_ground_route
                .push(GroundAnchorId::new("HOLD-C"));
            let ready = control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
            assert!(ready.can_move);
            assert!(!ready.can_stop);
            assert!(ready.terminal.is_none());

            // Verify shared eligibility produces identical Move/Stop/terminal availability in context menu.
            let menu_interaction = InstructorInteraction {
                selected_aircraft: Some(aircraft.aircraft_id.clone()),
                mode: InteractionMode::Idle,
                menu_anchor: Some(point(px(200.0), px(200.0))),
                ..Default::default()
            };
            let menu = context_menu_props(&menu_interaction, &aircraft, map_bounds()).unwrap();
            let has_enabled = |target: MenuAction| {
                menu.rows
                    .iter()
                    .any(|row| row.action.as_ref() == Some(&target))
            };
            assert_eq!(has_enabled(MenuAction::Move), ready.can_move);
            assert_eq!(has_enabled(MenuAction::Stop), ready.can_stop);
            assert!(!has_enabled(MenuAction::MarkDepReady));
            assert!(!has_enabled(MenuAction::Shutdown));
        }

        // TaxiOut / TaxiIn: Move/Stop and terminal button with disabled helper text while moving.
        for (state, terminal_action, menu_terminal, label, reason) in [
            (
                GroundState::TaxiOut,
                ControlPanelAction::MarkDepReady,
                MenuAction::MarkDepReady,
                "Mark Dep Ready",
                "Stop aircraft to mark ready",
            ),
            (
                GroundState::TaxiIn,
                ControlPanelAction::Shutdown,
                MenuAction::Shutdown,
                "Shutdown",
                "Stop aircraft to shut down",
            ),
        ] {
            let mut aircraft = sample_aircraft(state);
            aircraft
                .physical
                .active_ground_route
                .push(GroundAnchorId::new("HOLD-C"));
            let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
            let menu_interaction = InstructorInteraction {
                selected_aircraft: Some(aircraft.aircraft_id.clone()),
                mode: InteractionMode::Idle,
                menu_anchor: Some(point(px(200.0), px(200.0))),
                ..Default::default()
            };

            // Stationary with route: Move enabled, Stop disabled, terminal enabled without helper text.
            let stopped = control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
            assert!(stopped.can_move);
            assert!(!stopped.can_stop);
            assert_eq!(
                stopped.terminal,
                Some(TerminalActionProps {
                    label,
                    disabled_reason: None,
                    action: terminal_action.clone(),
                    enabled: true,
                })
            );
            let stopped_menu = context_menu_props(&menu_interaction, &aircraft, map_bounds()).unwrap();
            assert!(stopped_menu.rows.iter().any(|r| r.action == Some(MenuAction::Move)));
            assert!(!stopped_menu.rows.iter().any(|r| r.action == Some(MenuAction::Stop)));
            assert!(stopped_menu
                .rows
                .iter()
                .any(|r| r.action.as_ref() == Some(&menu_terminal)));

            // Auto-stopped for occupancy: still stationary, so Move and terminal are enabled.
            aircraft.physical.auto_stopped_for_occupancy = true;
            let auto_stopped =
                control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
            assert!(auto_stopped.can_move);
            assert!(!auto_stopped.can_stop);
            assert!(auto_stopped.terminal.unwrap().enabled);

            // Moving (taxiing) even at 0 kt before the first tick: Move disabled, Stop enabled, terminal disabled.
            aircraft.physical.auto_stopped_for_occupancy = false;
            aircraft.physical.movement_mode = MovementMode::Taxiing;
            aircraft.physical.ground_speed_kt = 0.0;
            let launching = control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
            assert!(!launching.can_move);
            assert!(launching.can_stop);
            assert_eq!(
                launching.terminal,
                Some(TerminalActionProps {
                    label,
                    disabled_reason: Some(reason),
                    action: terminal_action.clone(),
                    enabled: false,
                })
            );

            // Moving (taxiing) at cruise taxi speed: Move disabled, Stop enabled, terminal disabled with helper text.
            aircraft.physical.ground_speed_kt = 15.0;
            let moving = control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
            assert!(!moving.can_move);
            assert!(moving.can_stop);
            assert_eq!(
                moving.terminal,
                Some(TerminalActionProps {
                    label,
                    disabled_reason: Some(reason),
                    action: terminal_action,
                    enabled: false,
                })
            );
            let moving_menu = context_menu_props(&menu_interaction, &aircraft, map_bounds()).unwrap();
            assert!(!moving_menu.rows.iter().any(|r| r.action == Some(MenuAction::Move)));
            assert!(moving_menu.rows.iter().any(|r| r.action == Some(MenuAction::Stop)));
            assert!(!moving_menu
                .rows
                .iter()
                .any(|r| r.action.as_ref() == Some(&menu_terminal)));

            // Stationary with empty remaining route: Move disabled, Stop disabled, terminal enabled.
            aircraft.physical.movement_mode = MovementMode::Holding;
            aircraft.physical.ground_speed_kt = 0.0;
            aircraft.physical.active_ground_route.clear();
            let arrived_end =
                control_panel_props(&role, Some(&aircraft), &[], map_bounds()).unwrap();
            assert!(!arrived_end.can_move);
            assert!(!arrived_end.can_stop);
            assert!(arrived_end.terminal.unwrap().enabled);
        }
    }

    #[test]
    fn illegal_control_panel_actions_never_emit_trainer_commands() {
        use ControlPanelAction::{MarkDepReady, Move, Shutdown, Stop};
        use GroundState::{
            Arrived, Cleared, DepReady, Flight, New, Pushback, Shutdown as ShutdownState, Startup,
            TaxiIn, TaxiOut,
        };

        let all_actions = [Move, Stop, MarkDepReady, Shutdown];

        // Non-taxi states never emit any command.
        for state in [New, Cleared, Pushback, DepReady, ShutdownState, Flight] {
            let mut aircraft = sample_aircraft(state);
            aircraft
                .physical
                .draft_ground_route
                .push(GroundAnchorId::new("A1"));
            aircraft
                .physical
                .active_ground_route
                .push(GroundAnchorId::new("A1"));
            for action in &all_actions {
                assert!(
                    command_for_action(&aircraft, action.clone()).is_none(),
                    "{state:?} must reject {action:?}"
                );
            }
        }

        // Startup without draft route rejects everything; with draft route accepts only Move.
        let mut startup = sample_aircraft(Startup);
        for action in &all_actions {
            assert!(command_for_action(&startup, action.clone()).is_none());
        }
        startup
            .physical
            .draft_ground_route
            .push(GroundAnchorId::new("A1"));
        assert!(matches!(
            command_for_action(&startup, Move),
            Some(TrainerCommand::MoveGroundAircraft { .. })
        ));
        for illegal in [Stop, MarkDepReady, Shutdown] {
            assert!(command_for_action(&startup, illegal).is_none());
        }

        // Arrived with draft route accepts only Move.
        let mut arrived = sample_aircraft(Arrived);
        arrived
            .physical
            .draft_ground_route
            .push(GroundAnchorId::new("A1"));
        assert!(matches!(
            command_for_action(&arrived, Move),
            Some(TrainerCommand::MoveGroundAircraft { .. })
        ));
        for illegal in [Stop, MarkDepReady, Shutdown] {
            assert!(command_for_action(&arrived, illegal).is_none());
        }

        // TaxiOut moving accepts only Stop.
        let mut taxi_out = sample_aircraft(TaxiOut);
        taxi_out
            .physical
            .active_ground_route
            .push(GroundAnchorId::new("A1"));
        taxi_out.physical.movement_mode = MovementMode::Taxiing;
        taxi_out.physical.ground_speed_kt = 12.0;
        assert!(matches!(
            command_for_action(&taxi_out, Stop),
            Some(TrainerCommand::StopGroundAircraft { .. })
        ));
        for illegal in [Move, MarkDepReady, Shutdown] {
            assert!(command_for_action(&taxi_out, illegal).is_none());
        }

        // TaxiOut stationary accepts Move and MarkDepReady, never Stop or Shutdown.
        taxi_out.physical.movement_mode = MovementMode::Holding;
        taxi_out.physical.ground_speed_kt = 0.0;
        assert!(matches!(
            command_for_action(&taxi_out, Move),
            Some(TrainerCommand::MoveGroundAircraft { .. })
        ));
        assert!(matches!(
            command_for_action(&taxi_out, MarkDepReady),
            Some(TrainerCommand::MarkDepReady { .. })
        ));
        for illegal in [Stop, Shutdown] {
            assert!(command_for_action(&taxi_out, illegal).is_none());
        }

        // TaxiIn stationary accepts Move and Shutdown, never Stop or MarkDepReady.
        let mut taxi_in = sample_aircraft(TaxiIn);
        taxi_in
            .physical
            .active_ground_route
            .push(GroundAnchorId::new("S1"));
        assert!(matches!(
            command_for_action(&taxi_in, Move),
            Some(TrainerCommand::MoveGroundAircraft { .. })
        ));
        assert!(matches!(
            command_for_action(&taxi_in, Shutdown),
            Some(TrainerCommand::MarkShutdown { .. })
        ));
        for illegal in [Stop, MarkDepReady] {
            assert!(command_for_action(&taxi_in, illegal).is_none());
        }
    }

    #[test]
    fn workspace_dispatches_legal_control_panel_actions_and_surfaces_command_rejected_banner() {
        use crate::core::workspace::KeyCommand;

        let mut aircraft = sample_aircraft(GroundState::TaxiOut);
        aircraft
            .physical
            .active_ground_route
            .push(GroundAnchorId::new("HOLD-C"));
        aircraft.physical.movement_mode = MovementMode::Taxiing;
        aircraft.physical.ground_speed_kt = 15.0;
        let id = aircraft.aircraft_id.clone();

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(sample_session_state(vec![aircraft]))),
        )));

        // Unselected: no panel projected, action emits nothing.
        let view = WorkspaceViewModel::project(&workspace, map_bounds());
        let ScreenViewModel::Workspace(props) = view.screen else {
            panic!("expected workspace screen");
        };
        assert!(props.control_panel.is_none());
        assert!(workspace
            .apply(WorkspaceIntent::ControlPanelAction(
                ControlPanelAction::Stop
            ))
            .effects
            .is_empty());

        // Select aircraft: panel projects, Stop emits StopGroundAircraft, MarkDepReady emits nothing.
        workspace.apply(WorkspaceIntent::SelectAircraft(Some(id.clone())));
        let view = WorkspaceViewModel::project(&workspace, map_bounds());
        let ScreenViewModel::Workspace(props) = view.screen else {
            panic!("expected workspace screen");
        };
        assert!(props.control_panel.is_some());

        assert!(workspace
            .apply(WorkspaceIntent::ControlPanelAction(
                ControlPanelAction::MarkDepReady
            ))
            .effects
            .is_empty());

        let stop_transition = workspace.apply(WorkspaceIntent::ControlPanelAction(
            ControlPanelAction::Stop,
        ));
        assert!(stop_transition.effects.iter().any(|effect| matches!(
            effect,
            WorkspaceEffect::SendTrainerCommand(cmd)
                if matches!(**cmd, TrainerCommand::StopGroundAircraft { ref aircraft_id } if *aircraft_id == id)
        )));

        // Server CommandRejected surfaces a non-blocking error banner while keeping selection active.
        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::CommandRejected(CommandRejectedPayload {
                correlation_id: "cli_1".into(),
                code: "bad_request".into(),
                message: "Occupied anchor within 35 m on the ground route".into(),
            }),
        )));
        let view = WorkspaceViewModel::project(&workspace, map_bounds());
        assert_eq!(
            view.error.as_ref().map(AsRef::as_ref),
            Some("Command rejected: Occupied anchor within 35 m on the ground route")
        );
        let ScreenViewModel::Workspace(props) = view.screen else {
            panic!("expected workspace screen");
        };
        assert!(props.control_panel.is_some());

        // Esc dismisses selection and hides the panel.
        workspace.apply(WorkspaceIntent::Key(KeyCommand::Escape, map_bounds()));
        let view = WorkspaceViewModel::project(&workspace, map_bounds());
        let ScreenViewModel::Workspace(props) = view.screen else {
            panic!("expected workspace screen");
        };
        assert!(props.control_panel.is_none());

        // Re-select then close via SelectAircraft(None) (close button path).
        workspace.apply(WorkspaceIntent::SelectAircraft(Some(id)));
        workspace.apply(WorkspaceIntent::SelectAircraft(None));
        let view = WorkspaceViewModel::project(&workspace, map_bounds());
        let ScreenViewModel::Workspace(props) = view.screen else {
            panic!("expected workspace screen");
        };
        assert!(props.control_panel.is_none());
    }

    #[test]
    fn student_workspace_ignores_selection_and_control_panel_actions() {
        let mut aircraft = sample_aircraft(GroundState::TaxiOut);
        aircraft
            .physical
            .active_ground_route
            .push(GroundAnchorId::new("HOLD-C"));
        let id = aircraft.aircraft_id.clone();

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(WorkspaceIntent::ShowJoinForm);
        workspace.apply(WorkspaceIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-123".into(),
        });
        workspace.apply(WorkspaceIntent::JoinCompleted {
            address: "http://127.0.0.1:8080".into(),
            result: Ok(Box::new(JoinStudentResponse {
                student_token: StudentToken::new("stu_1"),
                session_id: SessionId::new("sess_1"),
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                sector_id: SectorId::new("sec_1"),
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
            })),
        });
        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(sample_session_state(vec![aircraft]))),
        )));

        assert!(!workspace.apply(WorkspaceIntent::SelectAircraft(Some(id))).changed);
        for action in [
            ControlPanelAction::Move,
            ControlPanelAction::Stop,
            ControlPanelAction::MarkDepReady,
            ControlPanelAction::Shutdown,
            ControlPanelAction::AcceptOutboundTransfer,
            ControlPanelAction::RejectOutboundTransfer,
            ControlPanelAction::CancelInboundTransfer,
        ] {
            let transition =
                workspace.apply(WorkspaceIntent::ControlPanelAction(action.clone()));
            assert!(
                transition.effects.is_empty(),
                "student must never emit {action:?}"
            );
        }
    }

    #[test]
    fn control_panel_projects_student_marks_and_contextual_transfer_bar_with_legal_commands() {
        use super::{
            command_for_action_in_session, control_panel_props_for_session, TransferButtonTone,
        };
        use crate::core::transfers::ControlVisualState;
        use atc_shared::{
            aircraft::{LabelControlState, PendingTransfer, StudentStatus},
            ids::AtcCallsign,
        };

        let mut aircraft = sample_aircraft(GroundState::TaxiOut);
        aircraft.student.label_control = LabelControlState::Assumed;
        aircraft.student.status = StudentStatus::TaxiOut;
        aircraft.student.assigned_runway = Some("36R".into());
        aircraft.student.assigned_sid = Some("GOTA2R".into());
        aircraft.student.assigned_altitude_ft = Some(5_000);
        aircraft.student.assigned_squawk = Some("2042".into());
        aircraft.student.scratchpad = Some("A4".into());
        aircraft.student.pending_transfer = Some(PendingTransfer::Outbound {
            to_position: AtcCallsign::new("UKBB_1_TWR"),
        });

        let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
        let online = vec![AtcCallsign::new("UKBB_DEL"), AtcCallsign::new("UKBB_1_TWR")];

        let props = control_panel_props_for_session(
            &role,
            Some(&aircraft),
            &[],
            map_bounds(),
            true,
            &online,
        )
        .unwrap();
        let marks = props.student_marks.unwrap();
        assert_eq!(marks.line_one.as_ref(), "TXO · 36R · GOTA2R · A50");
        assert_eq!(marks.line_two.as_ref(), "2042 · A4 · IFR UKBB→EGLL");
        assert_eq!(marks.control_label.as_ref(), "ASSUMED → UKBB_1_TWR");
        assert_eq!(marks.control_state, ControlVisualState::PendingOutbound);

        let bar = props.transfer_bar.unwrap();
        assert_eq!(bar.header.as_ref(), "TRANSFER → UKBB_1_TWR");
        assert_eq!(bar.buttons.len(), 2);
        assert_eq!(bar.buttons[0].label.as_ref(), "Accept as TWR1");
        assert_eq!(bar.buttons[0].tone, TransferButtonTone::AcceptGreen);
        assert_eq!(bar.buttons[1].label.as_ref(), "Reject");
        assert_eq!(bar.buttons[1].tone, TransferButtonTone::RejectCoral);
        assert!(matches!(
            command_for_action_in_session(
                &aircraft,
                ControlPanelAction::AcceptOutboundTransfer,
                &[],
                &online,
            ),
            Some(TrainerCommand::AcceptOutboundTransfer { .. })
        ));
        assert!(matches!(
            command_for_action_in_session(
                &aircraft,
                ControlPanelAction::RejectOutboundTransfer,
                &[],
                &online,
            ),
            Some(TrainerCommand::RejectOutboundTransfer { .. })
        ));
        assert!(command_for_action_in_session(
            &aircraft,
            ControlPanelAction::CancelInboundTransfer,
            &[],
            &online,
        )
        .is_none());

        // PendingInbound -> Cancel Inbound button.
        aircraft.student.label_control = LabelControlState::Free;
        aircraft.student.pending_transfer = Some(PendingTransfer::Inbound {
            from_position: AtcCallsign::new("UKBB_DEL"),
        });
        let inbound_props = control_panel_props_for_session(
            &role,
            Some(&aircraft),
            &[],
            map_bounds(),
            true,
            &online,
        )
        .unwrap();
        let inbound_bar = inbound_props.transfer_bar.unwrap();
        assert_eq!(inbound_bar.header.as_ref(), "TRANSFER ← UKBB_DEL");
        assert_eq!(inbound_bar.buttons.len(), 1);
        assert_eq!(inbound_bar.buttons[0].label.as_ref(), "Cancel Inbound");
        assert!(matches!(
            command_for_action_in_session(
                &aircraft,
                ControlPanelAction::CancelInboundTransfer,
                &[],
                &online,
            ),
            Some(TrainerCommand::CancelInboundTransfer { .. })
        ));

        // Free with online neighbors -> offer buttons, rejecting offline positions.
        aircraft.student.pending_transfer = None;
        let offer_props = control_panel_props_for_session(
            &role,
            Some(&aircraft),
            &[],
            map_bounds(),
            true,
            &online,
        )
        .unwrap();
        let offer_bar = offer_props.transfer_bar.unwrap();
        assert_eq!(offer_bar.header.as_ref(), "TRANSFER TO STUDENT");
        assert_eq!(
            offer_bar
                .buttons
                .iter()
                .map(|b| b.label.as_ref())
                .collect::<Vec<_>>(),
            vec!["← DEL", "← TWR1"]
        );
        assert!(matches!(
            command_for_action_in_session(
                &aircraft,
                ControlPanelAction::InitiateInboundTransfer(AtcCallsign::new("ukbb_del")),
                &[],
                &online,
            ),
            Some(TrainerCommand::InitiateInboundTransfer { from_position, .. })
                if from_position == AtcCallsign::new("UKBB_DEL")
        ));
        assert!(command_for_action_in_session(
            &aircraft,
            ControlPanelAction::InitiateInboundTransfer(AtcCallsign::new("UKBV_CTR")),
            &[],
            &online,
        )
        .is_none());

        // Assumed with no pending transfer hides the transfer bar.
        aircraft.student.label_control = LabelControlState::Assumed;
        let assumed_props = control_panel_props_for_session(
            &role,
            Some(&aircraft),
            &[],
            map_bounds(),
            true,
            &online,
        )
        .unwrap();
        assert!(assumed_props.transfer_bar.is_none());
    }

    #[test]
    fn student_marks_panel_formats_vfr_unset_fields_and_transferred_states() {
        use super::{control_panel_props_for_session, student_marks_props};
        use crate::core::transfers::ControlVisualState;
        use atc_shared::{
            aircraft::{LabelControlState, StudentStatus},
            ids::AtcCallsign,
        };

        // Local scenario preview (not in session) omits the read-only student marks section.
        let mut aircraft = sample_aircraft(GroundState::New);
        let role = instructor_selecting(&aircraft.aircraft_id, InteractionMode::Idle);
        let local_props =
            control_panel_props_for_session(&role, Some(&aircraft), &[], map_bounds(), false, &[])
                .unwrap();
        assert!(local_props.student_marks.is_none());

        // IFR aircraft with all student marks unset falls back to "No student marks".
        let unset_ifr = student_marks_props(&aircraft);
        assert_eq!(unset_ifr.line_one.as_ref(), "No student marks");
        assert_eq!(unset_ifr.line_two.as_ref(), "IFR UKBB→EGLL");
        assert_eq!(unset_ifr.control_label.as_ref(), "FREE");
        assert_eq!(unset_ifr.control_state, ControlVisualState::Free);

        // Blank ADEP/ADES falls back to flight rules only on line two.
        aircraft.flight_plan.departure_airfield.clear();
        aircraft.flight_plan.destination_airfield.clear();
        let blank_airfields = student_marks_props(&aircraft);
        assert_eq!(blank_airfields.line_one.as_ref(), "No student marks");
        assert_eq!(blank_airfields.line_two.as_ref(), "IFR");

        // VFR aircraft with unset marks shows VFR on line one and suppresses stale SID/climb.
        aircraft.flight_plan.flight_rules = FlightRuleType::Vfr;
        aircraft.flight_plan.departure_airfield = "UKBB".into();
        aircraft.flight_plan.destination_airfield = "UKKK".into();
        aircraft.student.assigned_sid = Some("IGNORED1R".into());
        aircraft.student.assigned_altitude_ft = Some(5_000);
        let unset_vfr = student_marks_props(&aircraft);
        assert_eq!(unset_vfr.line_one.as_ref(), "VFR");
        assert_eq!(unset_vfr.line_two.as_ref(), "VFR UKBB→UKKK");

        // VFR aircraft with DepReady, runway, squawk, and scratchpad formats cleanly.
        aircraft.student.label_control = LabelControlState::Assumed;
        aircraft.student.status = StudentStatus::DepReady;
        aircraft.student.assigned_runway = Some("36R".into());
        aircraft.student.assigned_squawk = Some("7000".into());
        aircraft.student.scratchpad = Some("N DEP".into());
        let populated_vfr = student_marks_props(&aircraft);
        assert_eq!(populated_vfr.line_one.as_ref(), "RDY · 36R · VFR");
        assert_eq!(
            populated_vfr.line_two.as_ref(),
            "7000 · N DEP · VFR UKBB→UKKK"
        );
        assert_eq!(populated_vfr.control_label.as_ref(), "ASSUMED");
        assert_eq!(populated_vfr.control_state, ControlVisualState::Assumed);

        // Parked + Transferred with and without transferred_to.
        aircraft.student.status = StudentStatus::Parked;
        aircraft.student.label_control = LabelControlState::Transferred;
        aircraft.student.transferred_to = Some(AtcCallsign::new("UKBB_1_TWR"));
        let transferred_named = student_marks_props(&aircraft);
        assert_eq!(transferred_named.line_one.as_ref(), "PRKD · 36R · VFR");
        assert_eq!(
            transferred_named.control_label.as_ref(),
            "TRANSFERRED → UKBB_1_TWR"
        );
        assert_eq!(
            transferred_named.control_state,
            ControlVisualState::Transferred
        );

        aircraft.student.transferred_to = None;
        let transferred_anon = student_marks_props(&aircraft);
        assert_eq!(transferred_anon.control_label.as_ref(), "TRANSFERRED");
    }

    #[test]
    fn tower_runway_controls_and_tdz_picking_preserve_student_marks_and_block_students() {
        use super::{
            command_for_action_in_session, control_panel_props_for_session, RunwayButtonTone,
        };
        use crate::core::anchors::AnchorPaintMode;
        use crate::core::workspace::KeyCommand;
        use atc_shared::aircraft::{LandingOption, RunwayClearance, StudentStatus};

        const TORA_36R: (f64, f64) = (50.326_466_111_1, 30.903_933_333_3);
        const TDZ_36R: (f64, f64) = (50.328_552_152_8, 30.904_116_805_6);

        let directory = tempfile::tempdir().unwrap();
        let manifest = directory.path().join("UKBU.isc");
        let include = directory.path().join("Include");
        let anchors_dir = directory.path().join("anchors");
        std::fs::create_dir(&include).unwrap();
        std::fs::create_dir(&anchors_dir).unwrap();
        std::fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.32;30.90;50.36;30.91;RUNWAY;\n",
        )
        .unwrap();
        std::fs::write(
            anchors_dir.join("UKBB.toml"),
            format!(
                concat!(
                    "[[anchors]]\nid = 'HOLD-A1'\nlat = 50.3260\nlon = 30.9020\n",
                    "speed_class = 'standard'\ncapabilities = ['TAXI']\n",
                    "[[anchors]]\nid = 'RWY-36R-TORA'\nlat = {}\nlon = {}\n",
                    "speed_class = 'main'\ncapabilities = ['TAXI', 'TORA']\n",
                    "[[anchors]]\nid = 'RWY-36R-TDZ'\nlat = {}\nlon = {}\n",
                    "speed_class = 'main'\ncapabilities = ['TDZ']\n",
                ),
                TORA_36R.0, TORA_36R.1, TDZ_36R.0, TDZ_36R.1
            ),
        )
        .unwrap();
        let sector = crate::sector::load(&manifest).unwrap();
        let anchors = sector.airports[0].anchors.as_deref().unwrap();

        // 1. Control panel projects Takeoff at TORA and dispatches Takeoff command.
        let mut dep = sample_aircraft(GroundState::DepReady);
        (dep.physical.lat_deg, dep.physical.lon_deg) = TORA_36R;
        dep.student.assigned_runway = Some("36R".into());
        dep.student.status = StudentStatus::Lineup;
        let role = instructor_selecting(&dep.aircraft_id, InteractionMode::Idle);
        let dep_props =
            control_panel_props_for_session(&role, Some(&dep), anchors, map_bounds(), true, &[])
                .unwrap();
        let runway = dep_props.runway.expect("TORA runway section");
        assert_eq!(runway.header.as_ref(), "RUNWAY · RWY 36R TORA");
        assert_eq!(runway.buttons[0].label.as_ref(), "Takeoff RWY 36R");
        assert_eq!(runway.buttons[0].tone, RunwayButtonTone::AcceptGreen);
        assert!(matches!(
            command_for_action_in_session(&dep, ControlPanelAction::Takeoff, anchors, &[]),
            Some(TrainerCommand::Takeoff { .. })
        ));

        // 2. Airborne aircraft projects altitude telemetry, 4 TDZ options, and Go Around when on approach.
        let mut arr = sample_aircraft(GroundState::Flight);
        arr.aircraft_id = AircraftId::new("ac_arr");
        arr.callsign = "WZZ915".into();
        arr.physical.altitude_ft = 2_500.0;
        arr.physical.ground_speed_kt = 160.0;
        arr.physical.heading_deg = 360.0;
        arr.physical.movement_mode = MovementMode::Airborne;
        arr.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36R".into(),
            option: LandingOption::FullStop,
        });
        arr.student.assigned_runway = Some("36R".into());
        arr.student.scratchpad = Some("ILS36R".into());
        let expected_student_marks = arr.student.clone();

        let arr_role = instructor_selecting(
            &arr.aircraft_id,
            InteractionMode::PickLanding {
                option: LandingOption::TouchAndGo,
            },
        );
        let arr_props = control_panel_props_for_session(
            &arr_role,
            Some(&arr),
            anchors,
            map_bounds(),
            true,
            &[],
        )
        .unwrap();
        assert_eq!(
            arr_props.speed_heading.as_ref(),
            "ALT 2500 ft · GS 160 kt · HDG 000°"
        );
        assert_eq!(arr_props.motion_status, MotionStatus::Airborne);
        let arr_runway = arr_props.runway.expect("airborne runway section");
        assert_eq!(arr_runway.buttons.len(), 4);
        assert_eq!(arr_runway.buttons[1].tone, RunwayButtonTone::ActiveCyan);
        assert!(arr_runway.go_around.is_some());
        assert!(matches!(
            command_for_action_in_session(&arr, ControlPanelAction::GoAround, anchors, &[]),
            Some(TrainerCommand::TriggerGoAround { .. })
        ));

        // 3. Full instructor WorkspaceState TDZ picking workflow emits Land without mutating student marks.
        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(WorkspaceIntent::StartSectorLoad(manifest.clone()));
        workspace.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });
        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(sample_session_state(vec![
                dep.clone(),
                arr.clone(),
            ]))),
        )));
        workspace.apply(WorkspaceIntent::SelectAircraft(Some(arr.aircraft_id.clone())));
        let enter_pick = workspace.apply(WorkspaceIntent::ControlPanelAction(
            ControlPanelAction::PickLanding(LandingOption::StopAndGo),
        ));
        assert!(enter_pick.changed && enter_pick.effects.is_empty());

        let view = WorkspaceViewModel::project(&workspace, map_bounds());
        let ScreenViewModel::Workspace(screen) = view.screen else {
            panic!("expected workspace screen");
        };
        assert_eq!(screen.anchor_paint, Some(AnchorPaintMode::PickingLanding));
        assert!(screen.chrome.picking_landing);
        assert_eq!(
            screen.status.unwrap().prompt,
            Some("Click a TDZ anchor for Stop & Go · Esc to cancel")
        );

        // Clicking a TORA anchor cancels without emitting a Land command.
        let wrong_anchor = workspace.apply(WorkspaceIntent::ClickLandingMap {
            hit_tdz_anchor: Some(1),
        });
        assert!(wrong_anchor.effects.is_empty());
        assert!(matches!(
            workspace.role().instructor().unwrap().interaction.mode,
            InteractionMode::Idle
        ));

        // Re-enter PickLanding and click TDZ anchor -> dispatches TrainerCommand::Land.
        workspace.apply(WorkspaceIntent::ControlPanelAction(
            ControlPanelAction::PickLanding(LandingOption::StopAndGo),
        ));
        let landed_cmd = workspace.apply(WorkspaceIntent::ClickLandingMap {
            hit_tdz_anchor: Some(2),
        });
        assert!(matches!(
            landed_cmd.effects.as_slice(),
            [WorkspaceEffect::SendTrainerCommand(cmd)]
                if matches!(
                    cmd.as_ref(),
                    TrainerCommand::Land {
                        aircraft_id,
                        anchor_id,
                        option: LandingOption::StopAndGo,
                    } if aircraft_id == &arr.aircraft_id
                        && anchor_id == &GroundAnchorId::new("RWY-36R-TDZ")
                )
        ));
        // §5 independence: runway actions never mutate student marks.
        assert_eq!(workspace.aircraft()[1].student, expected_student_marks);

        // Escape cancels active PickLanding cleanly.
        workspace.apply(WorkspaceIntent::ControlPanelAction(
            ControlPanelAction::PickLanding(LandingOption::LowPass),
        ));
        assert!(workspace.role().instructor().unwrap().interaction.picking_landing());
        let esc = workspace.apply(WorkspaceIntent::Key(KeyCommand::Escape, map_bounds()));
        assert!(esc.changed);
        assert!(!workspace.role().instructor().unwrap().interaction.picking_landing());

        // 4. Tower student cannot trigger ANY runway movement command or see anchor cues.
        let student_sector = crate::sector::load(&manifest).unwrap();
        let admission = JoinStudentResponse {
            student_token: StudentToken::new("stu_twr"),
            session_id: SessionId::new("sess_1"),
            position_id: PositionId::new("pos_twr"),
            position_type: StudentPositionType::Twr,
            sector_id: student_sector.identity.sector_id.clone(),
            sector_name: student_sector.identity.name.clone(),
            airport_icao: Some("UKBB".into()),
        };
        let mut student_ws = WorkspaceState::new(WorkspaceConfig::default());
        student_ws.apply(WorkspaceIntent::ShowJoinForm);
        student_ws.apply(WorkspaceIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-TWR".into(),
        });
        student_ws.apply(WorkspaceIntent::JoinCompleted {
            address: "http://127.0.0.1:8080".into(),
            result: Ok(Box::new(admission)),
        });
        student_ws.apply(WorkspaceIntent::StartSectorLoad(manifest));
        student_ws.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(student_sector)),
        });
        student_ws.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(sample_session_state(vec![dep, arr.clone()]))),
        )));
        student_ws.apply(WorkspaceIntent::SelectAircraft(Some(arr.aircraft_id.clone())));

        for intent in [
            WorkspaceIntent::ControlPanelAction(ControlPanelAction::Takeoff),
            WorkspaceIntent::ControlPanelAction(ControlPanelAction::RejectTakeoff),
            WorkspaceIntent::ControlPanelAction(ControlPanelAction::PickLanding(
                LandingOption::FullStop,
            )),
            WorkspaceIntent::ControlPanelAction(ControlPanelAction::GoAround),
            WorkspaceIntent::ChooseAircraftMenuAction(MenuAction::Takeoff),
            WorkspaceIntent::ChooseAircraftMenuAction(MenuAction::PickLanding(
                LandingOption::TouchAndGo,
            )),
            WorkspaceIntent::ChooseAircraftMenuAction(MenuAction::GoAround),
            WorkspaceIntent::ClickLandingMap {
                hit_tdz_anchor: Some(2),
            },
        ] {
            let outcome = student_ws.apply(intent);
            assert!(
                outcome.effects.is_empty(),
                "student must never emit runway movement commands"
            );
        }
        let student_view = WorkspaceViewModel::project(&student_ws, map_bounds());
        let ScreenViewModel::Workspace(student_screen) = student_view.screen else {
            panic!("expected student workspace");
        };
        assert!(student_screen.anchor_paint.is_none());
        assert!(student_screen.control_panel.is_none());
        assert!(student_screen
            .traffic_lists
            .as_ref()
            .and_then(|lists| lists.arrivals.as_ref())
            .is_some_and(|arr_list| arr_list.show_altitude));
    }

    #[test]
    fn ctrl_hold_and_manual_vectoring_round_to_5_deg_for_ifr_and_vfr() {
        use crate::core::{
            vectoring::{AirborneEditField, VectorTrigger},
            view_model::{ScreenViewModel, WorkspaceViewModel},
            workspace::{KeyCommand, WorkspaceConfig, WorkspaceEffect, WorkspaceIntent, WorkspaceState},
        };
        use atc_shared::{aircraft::TurnDirection, protocol::ServerEvent};
        use gpui::point;

        let dir = tempfile::tempdir().unwrap();
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        let manifest = dir.path().join("UKBU.isc");
        std::fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.320;30.870;50.370;30.920;RUNWAY;\n",
        )
        .unwrap();
        let sector = crate::sector::load(&manifest).unwrap();

        let mut ifr = sample_aircraft(GroundState::Flight);
        ifr.aircraft_id = AircraftId::new("ac_ifr");
        ifr.callsign = "AUI101".into();
        ifr.aircraft_type = "B738".into();
        ifr.flight_plan.flight_rules = FlightRuleType::Ifr;
        ifr.physical.lat_deg = 50.345;
        ifr.physical.lon_deg = 30.895;
        ifr.physical.heading_deg = 360.0;
        ifr.physical.altitude_ft = 2_000.0;
        ifr.physical.ground_speed_kt = 180.0;
        ifr.physical.air_speed_kt = Some(180.0);
        ifr.physical.movement_mode = MovementMode::Airborne;

        let mut vfr = ifr.clone();
        vfr.aircraft_id = AircraftId::new("ac_vfr");
        vfr.callsign = "URVFR1".into();
        vfr.aircraft_type = "C172".into();
        vfr.flight_plan.flight_rules = FlightRuleType::Vfr;

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(WorkspaceIntent::StartSectorLoad(manifest));
        workspace.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });
        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(sample_session_state(vec![
                ifr.clone(),
                vfr.clone(),
            ]))),
        )));

        // 1. A VFR aircraft outside a pattern has the AIRBORNE panel, orbits and Ctrl vectoring.
        workspace.apply(WorkspaceIntent::SelectAircraft(Some(vfr.aircraft_id.clone())));
        let ctrl_vfr = workspace.apply(WorkspaceIntent::ControlKeyChanged {
            pressed: true,
            cursor: Some(point(px(200.0), px(350.0))),
        });
        assert!(ctrl_vfr.changed);
        assert!(workspace.is_vectoring());
        let ScreenViewModel::Workspace(vfr_view) =
            WorkspaceViewModel::project(&workspace, map_bounds()).screen
        else {
            panic!("expected workspace");
        };
        let orbit = &vfr_view
            .control_panel
            .unwrap()
            .airborne
            .unwrap()
            .orbit_buttons[0];
        assert!(matches!(
            command_for_action(&vfr, orbit.action.clone()),
            Some(TrainerCommand::OrbitPattern { .. })
        ));
        workspace.apply(WorkspaceIntent::ControlKeyChanged {
            pressed: false,
            cursor: None,
        });
        assert!(!workspace.is_vectoring());

        // 2. Selecting IFR aircraft shows AIRBORNE panel, and Ctrl hold enables live vectoring.
        workspace.apply(WorkspaceIntent::SelectAircraft(Some(ifr.aircraft_id.clone())));
        workspace.apply(WorkspaceIntent::UpdateVectorCursor {
            cursor: Some(point(px(200.0), px(350.0))),
        });
        let ctrl_on = workspace.apply(WorkspaceIntent::ControlKeyChanged {
            pressed: true,
            cursor: Some(point(px(200.0), px(350.0))),
        });
        assert!(ctrl_on.changed);
        assert_eq!(
            workspace.role().instructor().unwrap().interaction.vector_trigger(),
            Some(VectorTrigger::ControlHold)
        );
        let ScreenViewModel::Workspace(vec_view) =
            WorkspaceViewModel::project(&workspace, map_bounds()).screen
        else {
            panic!("expected workspace");
        };
        let overlay = vec_view.vector_overlay.expect("vector overlay visible on Ctrl");
        assert_eq!(overlay.target_heading_deg % 5, 0);
        assert!(vec_view.control_panel.unwrap().airborne.unwrap().vectoring_active);

        // Releasing Ctrl cancels ControlHold vectoring cleanly.
        let ctrl_off = workspace.apply(WorkspaceIntent::ControlKeyChanged {
            pressed: false,
            cursor: None,
        });
        assert!(ctrl_off.changed);
        assert!(!workspace.is_vectoring());

        // 3. Re-hold Ctrl, force Left turn via key 'L', and click map to commit AssignHeading.
        workspace.apply(WorkspaceIntent::ControlKeyChanged {
            pressed: true,
            cursor: Some(point(px(200.0), px(350.0))),
        });
        workspace.apply(WorkspaceIntent::Key(
            KeyCommand::VectorTurn(TurnDirection::Left),
            map_bounds(),
        ));
        let click = workspace.apply(WorkspaceIntent::ClickVectorMap {
            cursor: point(px(200.0), px(350.0)),
            map_bounds: map_bounds(),
        });
        assert!(click.stop_propagation);
        assert!(!workspace.is_vectoring());
        assert!(matches!(
            click.effects.as_slice(),
            [WorkspaceEffect::SendTrainerCommand(cmd)]
                if matches!(
                    cmd.as_ref(),
                    TrainerCommand::AssignHeading {
                        aircraft_id,
                        heading_deg,
                        turn_direction: TurnDirection::Left,
                    } if aircraft_id == &ifr.aircraft_id && *heading_deg % 5 == 0
                )
        ));

        // 4. Inline speed editor validates B738 operating envelope (130–475 kt) and dispatches.
        let open_spd = workspace.apply(WorkspaceIntent::ControlPanelAction(
            ControlPanelAction::OpenAirborneEditor(AirborneEditField::Speed),
        ));
        assert!(matches!(
            open_spd.effects.as_slice(),
            [WorkspaceEffect::OpenAirborneInput { .. }]
        ));
        let bad_spd = workspace.apply(WorkspaceIntent::SubmitAirborneInput("90".into()));
        assert!(bad_spd.effects.is_empty());
        assert!(workspace
            .role()
            .instructor()
            .unwrap()
            .interaction
            .airborne_edit_hint
            .as_deref()
            .is_some_and(|hint| hint.contains("130")));

        let ok_spd = workspace.apply(WorkspaceIntent::SubmitAirborneInput("195".into()));
        assert!(ok_spd.effects.iter().any(|eff| matches!(
            eff,
            WorkspaceEffect::SendTrainerCommand(cmd)
                if matches!(
                    cmd.as_ref(),
                    TrainerCommand::AssignSpeed {
                        aircraft_id,
                        speed_kt: Some(195),
                    } if aircraft_id == &ifr.aircraft_id
                )
        )));

        // 5. Right-clicking IFR aircraft and choosing Vector Heading… enters manual vectoring
        //    and focuses the workspace cleanly even when previously unselected.
        workspace.apply(WorkspaceIntent::SelectAircraft(None));
        workspace.apply(WorkspaceIntent::OpenAircraftMenu {
            aircraft_id: Some(ifr.aircraft_id.clone()),
            anchor: point(px(300.0), px(300.0)),
        });
        workspace.apply(WorkspaceIntent::UpdateVectorCursor {
            cursor: Some(point(px(220.0), px(320.0))),
        });
        let menu_vec = workspace.apply(WorkspaceIntent::ChooseAircraftMenuAction(
            MenuAction::StartVectorHeading,
        ));
        assert!(menu_vec.changed);
        assert_eq!(
            workspace.role().instructor().unwrap().interaction.vector_trigger(),
            Some(VectorTrigger::Manual)
        );
        let ScreenViewModel::Workspace(menu_view) =
            WorkspaceViewModel::project(&workspace, map_bounds()).screen
        else {
            panic!("expected workspace");
        };
        assert!(menu_view.vector_overlay.is_some());
        assert!(menu_view.chrome.vectoring_heading);
    }
}
