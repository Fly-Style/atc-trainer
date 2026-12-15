use super::{
    control_panel::{ground_movement_eligibility, is_pushback_in_progress, TerminalGroundAction},
    pattern_ops::{
        available_pattern_runways, build_depart_pattern_command, build_extend_downwind_command,
        build_extend_upwind_command, build_join_pattern_command, build_orbit_pattern_command,
        build_pattern_land_command, build_resume_pattern_command,
        build_takeoff_into_pattern_command, is_on_dead_side, pattern_leg_compact_code,
        pattern_maneuver_badge, pattern_maneuver_eligibility, preferred_pattern_runway,
        published_direction_for, resume_action_label, PatternContext,
    },
    role::{InstructorInteraction, InteractionMode},
    runway_ops::{
        build_go_around_command, build_reject_takeoff_command, build_takeoff_command,
        landing_option_menu_label, landing_option_short_label, runway_eligibility, LANDING_OPTIONS,
    },
    vectoring::{
        altitude_presets_ft, build_assign_altitude_command, build_assign_speed_command,
        format_altitude_label, is_vectorable, speed_presets_kt, AirborneMenuSubmenu, VectorTrigger,
    },
};
use crate::sector::Anchor;
use atc_shared::{
    aircraft::{
        AircraftState, LabelControlState, LandingOption, MovementMode, PendingTransfer,
        PhysicalAircraftState, StudentAircraftState,
    },
    ids::AtcCallsign,
    pattern::{
        PatternDeparture, PatternDirection, PatternJoinMode, PatternLeg, DEFAULT_PATTERN_HEIGHT_FT,
    },
    protocol::TrainerCommand,
    session::AtcPosition,
    GroundState,
};
use gpui::{point, px, size, Bounds, Pixels, Point, SharedString, Size};

const MENU_WIDTH: Pixels = px(202.0);
const WIDE_MENU_WIDTH: Pixels = px(248.0);
pub(crate) const HEADER_HEIGHT: Pixels = px(28.0);
pub(crate) const ROW_HEIGHT: Pixels = px(28.0);
const CURSOR_GAP: Pixels = px(8.0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    ClearanceReceived,
    Pushback { with_startup: bool },
    ApproveStartup,
    PickRoute,
    Move,
    Stop,
    MarkDepReady,
    Shutdown,
    Takeoff,
    TakeoffIntoPattern { direction: Option<PatternDirection> },
    RejectTakeoff,
    PickLanding(LandingOption),
    PatternLand(LandingOption),
    GoAround,
    StartVectorHeading,
    ToggleAirborneSubmenu(AirborneMenuSubmenu),
    AssignAltitude(i32),
    AssignSpeed(Option<u16>),
    TogglePatternSubmenu,
    JoinTrafficPattern {
        runway: String,
        direction: Option<PatternDirection>,
        join: PatternJoinMode,
    },
    ExtendUpwind,
    ExtendDownwind,
    OrbitPattern(PatternDirection),
    ResumePattern,
    DepartPatternHeading(u16),
    DepartPatternVfr(String),
    ToggleTransferSubmenu,
    InitiateInboundTransfer(AtcCallsign),
    CancelInboundTransfer,
    AcceptOutboundTransfer,
    RejectOutboundTransfer,
    ViewFlightPlan,
}

#[derive(Debug, Clone)]
pub(crate) struct MenuRow {
    pub label: &'static str,
    pub action: Option<MenuAction>,
}

impl MenuRow {
    const fn status(label: &'static str) -> Self {
        Self {
            label,
            action: None,
        }
    }

    fn action(label: &'static str, action: MenuAction, enabled: bool) -> Self {
        Self {
            label,
            action: enabled.then_some(action),
        }
    }
}

/// Visual tone hint for a row in the instructor aircraft context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstructorMenuRowTone {
    Normal,
    AccentGreen,
    AccentAmber,
    AccentOrange,
    AccentCyan,
    Muted,
}

/// Read-only row in the instructor aircraft context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructorMenuRow {
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub action: Option<MenuAction>,
    pub tone: InstructorMenuRowTone,
    pub indented: bool,
    pub section_break: bool,
}

fn menu_rows(physical: &PhysicalAircraftState) -> [Option<MenuRow>; 4] {
    use GroundState::{
        Arrived, Cleared, DepReady, Flight, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
    };
    let action = |label, action| Some(MenuRow::action(label, action, true));
    let approve_startup = || action("Startup Approved", MenuAction::ApproveStartup);
    match physical.ground_state {
        New => [
            action("Clearance Received", MenuAction::ClearanceReceived),
            None,
            None,
            None,
        ],
        Cleared => [
            action(
                "Pushback…",
                MenuAction::Pushback {
                    with_startup: false,
                },
            ),
            action(
                "Pushback & Startup…",
                MenuAction::Pushback { with_startup: true },
            ),
            approve_startup(),
            None,
        ],
        Pushback if !is_pushback_in_progress(physical) => {
            [approve_startup(), None, None, None]
        }
        Pushback => [
            Some(MenuRow::status("Pushback in progress…")),
            None,
            None,
            None,
        ],
        Startup | Arrived | TaxiOut | TaxiIn => {
            let eligibility = ground_movement_eligibility(physical);
            let route_label = if eligibility.starting_taxi {
                "Select Taxi Route"
            } else {
                "Edit Taxi Route"
            };
            let terminal_action = if eligibility.can_finish_taxi {
                match eligibility.terminal_action {
                    Some(TerminalGroundAction::MarkDepReady) => {
                        action("Mark Dep Ready", MenuAction::MarkDepReady)
                    }
                    Some(TerminalGroundAction::Shutdown) => {
                        action("Shutdown", MenuAction::Shutdown)
                    }
                    None => None,
                }
            } else {
                None
            };
            [
                action(route_label, MenuAction::PickRoute),
                Some(MenuRow::action(
                    "Move",
                    MenuAction::Move,
                    eligibility.can_move,
                )),
                Some(MenuRow::action(
                    "Stop",
                    MenuAction::Stop,
                    eligibility.can_stop,
                )),
                terminal_action,
            ]
        }
        DepReady | Shutdown | Flight => [
            Some(MenuRow::status("No ground actions available")),
            None,
            None,
            None,
        ],
    }
}

#[must_use]
pub(crate) fn popover_offset(
    cursor: Point<Pixels>,
    map: Bounds<Pixels>,
    menu: Size<Pixels>,
) -> Point<Pixels> {
    fn axis(cursor: Pixels, space: Pixels, extent: Pixels) -> Pixels {
        let last = (space - extent).max(px(0.0));
        let preferred = cursor + CURSOR_GAP;
        let flipped = cursor - CURSOR_GAP - extent;
        if preferred > last && flipped >= px(0.0) {
            flipped.min(last)
        } else {
            preferred.clamp(px(0.0), last)
        }
    }

    let cursor = cursor - map.origin;
    point(
        axis(cursor.x, map.size.width, menu.width),
        axis(cursor.y, map.size.height, menu.height),
    )
}

pub(crate) const fn ground_state_label(state: GroundState) -> &'static str {
    match state {
        GroundState::New => "NEW",
        GroundState::Cleared => "CLEARED",
        GroundState::Pushback => "PUSHBACK",
        GroundState::Startup => "STARTUP",
        GroundState::TaxiOut => "TAXI OUT",
        GroundState::DepReady => "DEP READY",
        GroundState::Arrived => "ARRIVED",
        GroundState::TaxiIn => "TAXI IN",
        GroundState::Shutdown => "SHUTDOWN",
        GroundState::Flight => "FLIGHT",
    }
}

/// Builds instructor transfer context-menu rows appended below Phase 3 ground actions in a live
/// session.
#[must_use]
pub fn instructor_transfer_rows(
    student: &StudentAircraftState,
    emulated_neighbors: &[AtcCallsign],
    atc_positions: &[AtcPosition],
    transfer_submenu_open: bool,
) -> Vec<InstructorMenuRow> {
    let freq_for = |callsign: &AtcCallsign| {
        atc_positions
            .iter()
            .find(|pos| pos.callsign.as_str().eq_ignore_ascii_case(callsign.as_str()))
            .map(|pos| SharedString::from(pos.frequency_mhz.clone()))
    };

    match &student.pending_transfer {
        Some(PendingTransfer::Outbound { to_position }) => vec![
            InstructorMenuRow {
                label: format!("Accept Transfer (→ {to_position})").into(),
                detail: None,
                indented: false,
                section_break: false,
                tone: InstructorMenuRowTone::AccentGreen,
                action: Some(MenuAction::AcceptOutboundTransfer),
            },
            InstructorMenuRow {
                label: SharedString::new_static("Reject Transfer"),
                detail: None,
                indented: false,
                section_break: false,
                tone: InstructorMenuRowTone::Normal,
                action: Some(MenuAction::RejectOutboundTransfer),
            },
        ],
        Some(PendingTransfer::Inbound { from_position }) => vec![InstructorMenuRow {
            label: format!("Cancel Inbound Transfer (← {from_position})").into(),
            detail: None,
            indented: false,
            section_break: false,
            tone: InstructorMenuRowTone::AccentAmber,
            action: Some(MenuAction::CancelInboundTransfer),
        }],
        None if student.label_control != LabelControlState::Assumed => match emulated_neighbors {
            [] => vec![InstructorMenuRow {
                label: SharedString::new_static("Transfer as ▸"),
                detail: Some(SharedString::new_static("No online neighbors")),
                indented: false,
                section_break: false,
                tone: InstructorMenuRowTone::Muted,
                action: None,
            }],
            [single] => vec![InstructorMenuRow {
                label: format!("Transfer as {single}").into(),
                detail: freq_for(single),
                indented: false,
                section_break: false,
                tone: InstructorMenuRowTone::AccentAmber,
                action: Some(MenuAction::InitiateInboundTransfer(single.clone())),
            }],
            neighbors => {
                let mut rows = Vec::with_capacity(
                    1 + usize::from(transfer_submenu_open) * neighbors.len(),
                );
                rows.push(InstructorMenuRow {
                    label: SharedString::new_static(if transfer_submenu_open {
                        "Transfer as ▾"
                    } else {
                        "Transfer as ▸"
                    }),
                    detail: None,
                    indented: false,
                    section_break: false,
                    tone: InstructorMenuRowTone::AccentAmber,
                    action: Some(MenuAction::ToggleTransferSubmenu),
                });
                if transfer_submenu_open {
                    for neighbor in neighbors {
                        rows.push(InstructorMenuRow {
                            label: format!("← {neighbor}").into(),
                            detail: freq_for(neighbor),
                            indented: true,
                            section_break: false,
                            tone: InstructorMenuRowTone::Normal,
                            action: Some(MenuAction::InitiateInboundTransfer(neighbor.clone())),
                        });
                    }
                }
                rows
            }
        },
        None => Vec::new(),
    }
}

#[derive(Debug)]
pub(crate) struct ContextMenuProps {
    pub bounds: Bounds<Pixels>,
    pub header: SharedString,
    pub rows: Vec<InstructorMenuRow>,
}

fn normalized_heading_deg(heading_deg: f32) -> u16 {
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

fn direction_detail(direction: PatternDirection) -> SharedString {
    format!(
        "{} · {DEFAULT_PATTERN_HEIGHT_FT:.0}ft",
        direction.short_label()
    )
    .into()
}

#[expect(
    clippy::too_many_lines,
    reason = "Legacy context menu builder; scheduled for split in post-Phase 5 cleanup (#147)."
)]
fn operational_rows(
    aircraft: &AircraftState,
    anchors: &[Anchor],
    pattern_ctx: PatternContext<'_>,
    pattern_submenu_open: bool,
    airborne_submenu: Option<AirborneMenuSubmenu>,
    transition_altitude_ft: i32,
) -> Vec<InstructorMenuRow> {
    let physical = &aircraft.physical;
    use GroundState::{
        Arrived, Cleared, DepReady, Flight, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
    };
    let eligibility = runway_eligibility(physical, anchors);
    let mut rows = Vec::with_capacity(8);
    let push_row = |rows: &mut Vec<InstructorMenuRow>,
                    label: SharedString,
                    detail: Option<SharedString>,
                    tone: InstructorMenuRowTone,
                    action: Option<MenuAction>| {
        rows.push(InstructorMenuRow {
            label,
            detail,
            action,
            tone,
            indented: false,
            section_break: false,
        });
    };

    match physical.ground_state {
        New | Cleared | Pushback | Startup | Arrived | TaxiOut | TaxiIn => {
            for row in menu_rows(physical).into_iter().flatten() {
                let tone = if row.action.is_some() {
                    InstructorMenuRowTone::Normal
                } else {
                    InstructorMenuRowTone::Muted
                };
                push_row(
                    &mut rows,
                    SharedString::new_static(row.label),
                    None,
                    tone,
                    row.action,
                );
            }
            if physical.ground_state == Arrived
                && physical.movement_mode == MovementMode::LandingRoll
            {
                push_row(
                    &mut rows,
                    SharedString::new_static("Landing roll…"),
                    None,
                    InstructorMenuRowTone::Muted,
                    None,
                );
            }
            if let Some(runway) = eligibility.takeoff_runway {
                push_row(
                    &mut rows,
                    format!("Takeoff (RWY {runway})").into(),
                    None,
                    InstructorMenuRowTone::AccentGreen,
                    Some(MenuAction::Takeoff),
                );
                if eligibility.can_takeoff_into_pattern && aircraft.can_fly_traffic_pattern() {
                    let dir = published_direction_for(pattern_ctx.published, &runway);
                    push_row(
                        &mut rows,
                        format!("Takeoff & TP ({runway})").into(),
                        Some(direction_detail(dir)),
                        InstructorMenuRowTone::AccentCyan,
                        Some(MenuAction::TakeoffIntoPattern { direction: None }),
                    );
                }
            }
        }
        DepReady => {
            if let Some(runway) = eligibility.takeoff_runway {
                let detail = eligibility
                    .post_stop_and_go
                    .then_some(SharedString::new_static("Stop & Go"));
                push_row(
                    &mut rows,
                    format!("Takeoff (RWY {runway})").into(),
                    detail,
                    InstructorMenuRowTone::AccentGreen,
                    Some(MenuAction::Takeoff),
                );
                if eligibility.can_takeoff_into_pattern && aircraft.can_fly_traffic_pattern() {
                    let dir = published_direction_for(pattern_ctx.published, &runway);
                    push_row(
                        &mut rows,
                        format!("Takeoff & TP ({runway})").into(),
                        Some(direction_detail(dir)),
                        InstructorMenuRowTone::AccentCyan,
                        Some(MenuAction::TakeoffIntoPattern { direction: None }),
                    );
                }
            } else if eligibility.can_reject_takeoff {
                push_row(
                    &mut rows,
                    SharedString::new_static("Reject Takeoff"),
                    None,
                    InstructorMenuRowTone::AccentAmber,
                    Some(MenuAction::RejectTakeoff),
                );
            } else if physical.movement_mode == MovementMode::LandingRoll {
                push_row(
                    &mut rows,
                    SharedString::new_static("Landing roll…"),
                    None,
                    InstructorMenuRowTone::Muted,
                    None,
                );
            } else {
                push_row(
                    &mut rows,
                    SharedString::new_static("Taxi to TORA for takeoff"),
                    None,
                    InstructorMenuRowTone::Muted,
                    None,
                );
            }
        }
        Flight => {
            if let Some(pattern) = physical.traffic_pattern.as_ref() {
                let pat_elig = pattern_maneuver_eligibility(physical, anchors);
                if let Some(resume_label) = resume_action_label(pattern.maneuver) {
                    push_row(
                        &mut rows,
                        SharedString::new_static(resume_label),
                        None,
                        InstructorMenuRowTone::AccentGreen,
                        Some(MenuAction::ResumePattern),
                    );
                }
                if pat_elig.can_extend_upwind {
                    push_row(
                        &mut rows,
                        SharedString::new_static("Ext Upwind"),
                        None,
                        InstructorMenuRowTone::AccentAmber,
                        Some(MenuAction::ExtendUpwind),
                    );
                }
                if pat_elig.can_extend_downwind {
                    push_row(
                        &mut rows,
                        SharedString::new_static("Ext Downwind"),
                        None,
                        InstructorMenuRowTone::AccentAmber,
                        Some(MenuAction::ExtendDownwind),
                    );
                }
                push_row(
                    &mut rows,
                    SharedString::new_static("Orbit L"),
                    (!pat_elig.can_orbit_left).then_some(SharedString::new_static("Active")),
                    if pat_elig.can_orbit_left {
                        InstructorMenuRowTone::Normal
                    } else {
                        InstructorMenuRowTone::Muted
                    },
                    pat_elig
                        .can_orbit_left
                        .then_some(MenuAction::OrbitPattern(PatternDirection::Left)),
                );
                push_row(
                    &mut rows,
                    SharedString::new_static("Orbit R"),
                    (!pat_elig.can_orbit_right).then_some(SharedString::new_static("Active")),
                    if pat_elig.can_orbit_right {
                        InstructorMenuRowTone::Normal
                    } else {
                        InstructorMenuRowTone::Muted
                    },
                    pat_elig
                        .can_orbit_right
                        .then_some(MenuAction::OrbitPattern(PatternDirection::Right)),
                );
                push_row(
                    &mut rows,
                    SharedString::new_static(if pattern_submenu_open {
                        "Depart ▾"
                    } else {
                        "Depart ▸"
                    }),
                    None,
                    InstructorMenuRowTone::Normal,
                    Some(MenuAction::TogglePatternSubmenu),
                );
                if pattern_submenu_open {
                    let hdg = normalized_heading_deg(physical.heading_deg);
                    rows.push(InstructorMenuRow {
                        label: format!("→ HDG {hdg:03}°").into(),
                        detail: None,
                        action: Some(MenuAction::DepartPatternHeading(hdg)),
                        tone: InstructorMenuRowTone::Normal,
                        indented: true,
                        section_break: false,
                    });
                    for vfr in pattern_ctx.vfr_points {
                        rows.push(InstructorMenuRow {
                            label: format!("→ {}", vfr.name).into(),
                            detail: Some(SharedString::new_static("VFR")),
                            action: Some(MenuAction::DepartPatternVfr(vfr.name.clone())),
                            tone: InstructorMenuRowTone::AccentCyan,
                            indented: true,
                            section_break: false,
                        });
                    }
                }

                let landing_break = !rows.is_empty();
                if pat_elig.can_land_in_pattern {
                    for (index, option) in LANDING_OPTIONS.into_iter().enumerate() {
                        let tone = if option == LandingOption::FullStop {
                            InstructorMenuRowTone::AccentCyan
                        } else {
                            InstructorMenuRowTone::Normal
                        };
                        rows.push(InstructorMenuRow {
                            label: format!(
                                "{} ({})",
                                landing_option_short_label(option),
                                pattern.runway
                            )
                            .into(),
                            detail: None,
                            action: Some(MenuAction::PatternLand(option)),
                            tone,
                            indented: false,
                            section_break: index == 0 && landing_break,
                        });
                    }
                } else {
                    rows.push(InstructorMenuRow {
                        label: SharedString::new_static("Land: BASE-TO-FINAL only"),
                        detail: None,
                        action: None,
                        tone: InstructorMenuRowTone::Muted,
                        indented: false,
                        section_break: landing_break,
                    });
                }
                if eligibility.can_go_around {
                    push_row(
                        &mut rows,
                        SharedString::new_static("Go Around"),
                        Some(SharedString::new_static("→ UPW")),
                        InstructorMenuRowTone::AccentAmber,
                        Some(MenuAction::GoAround),
                    );
                }
                } else {
                if is_vectorable(aircraft) {
                    push_row(
                        &mut rows,
                        SharedString::new_static("Vector Heading…"),
                        Some(SharedString::new_static("Ctrl")),
                        InstructorMenuRowTone::AccentOrange,
                        Some(MenuAction::StartVectorHeading),
                    );
                    let targets = physical.airborne_targets;
                    let alt_detail = targets
                        .and_then(|t| t.altitude_ft)
                        .map(|alt| format_altitude_label(alt, transition_altitude_ft));
                    let alt_open = airborne_submenu == Some(AirborneMenuSubmenu::Altitude);
                    push_row(
                        &mut rows,
                        SharedString::new_static(if alt_open {
                            "Altitude ▾"
                        } else {
                            "Altitude ▸"
                        }),
                        alt_detail,
                        InstructorMenuRowTone::Normal,
                        Some(MenuAction::ToggleAirborneSubmenu(
                            AirborneMenuSubmenu::Altitude,
                        )),
                    );
                    if alt_open {
                        for alt_ft in altitude_presets_ft(aircraft) {
                            rows.push(InstructorMenuRow {
                                label: format_altitude_label(alt_ft, transition_altitude_ft),
                                detail: None,
                                action: Some(MenuAction::AssignAltitude(alt_ft)),
                                tone: InstructorMenuRowTone::Normal,
                                indented: true,
                                section_break: false,
                            });
                        }
                    }

                    let spd_detail = Some(
                        targets
                            .and_then(|t| t.speed_kt)
                            .map_or_else(
                                || SharedString::new_static("Normal"),
                                |spd| format!("{spd} kt").into(),
                            ),
                    );
                    let spd_open = airborne_submenu == Some(AirborneMenuSubmenu::Speed);
                    push_row(
                        &mut rows,
                        SharedString::new_static(if spd_open { "Speed ▾" } else { "Speed ▸" }),
                        spd_detail,
                        InstructorMenuRowTone::Normal,
                        Some(MenuAction::ToggleAirborneSubmenu(
                            AirborneMenuSubmenu::Speed,
                        )),
                    );
                    if spd_open {
                        for spd_kt in speed_presets_kt(aircraft) {
                            rows.push(InstructorMenuRow {
                                label: format!("{spd_kt} kt").into(),
                                detail: None,
                                action: Some(MenuAction::AssignSpeed(Some(spd_kt))),
                                tone: InstructorMenuRowTone::Normal,
                                indented: true,
                                section_break: false,
                            });
                        }
                        rows.push(InstructorMenuRow {
                            label: SharedString::new_static("Resume Normal"),
                            detail: None,
                            action: Some(MenuAction::AssignSpeed(None)),
                            tone: InstructorMenuRowTone::AccentCyan,
                            indented: true,
                            section_break: false,
                        });
                    }
                }
                let landing_break = !rows.is_empty();
                if eligibility.can_land {
                    for (index, option) in LANDING_OPTIONS.into_iter().enumerate() {
                        let tone = if option == LandingOption::FullStop {
                            InstructorMenuRowTone::AccentCyan
                        } else {
                            InstructorMenuRowTone::Normal
                        };
                        rows.push(InstructorMenuRow {
                            label: SharedString::new_static(landing_option_menu_label(option)),
                            detail: None,
                            action: Some(MenuAction::PickLanding(option)),
                            tone,
                            indented: false,
                            section_break: index == 0 && landing_break,
                        });
                    }
                } else {
                    rows.push(InstructorMenuRow {
                        label: SharedString::new_static("No TDZ anchors available"),
                        detail: None,
                        action: None,
                        tone: InstructorMenuRowTone::Muted,
                        indented: false,
                        section_break: landing_break,
                    });
                }
                if eligibility.can_go_around {
                    push_row(
                        &mut rows,
                        SharedString::new_static("Go Around"),
                        None,
                        InstructorMenuRowTone::AccentAmber,
                        Some(MenuAction::GoAround),
                    );
                }
                let pattern_runways = available_pattern_runways(anchors, pattern_ctx.published);
                if let Some(default_choice) =
                    preferred_pattern_runway(&pattern_runways, pattern_ctx.active_runway)
                        .filter(|_| aircraft.can_fly_traffic_pattern())
                {
                    let runway = &default_choice.runway;
                    let dir = default_choice.default_direction;
                    rows.push(InstructorMenuRow {
                        label: SharedString::new_static(if pattern_submenu_open {
                            "Join Pattern ▾"
                        } else {
                            "Join Pattern ▸"
                        }),
                        detail: Some(format!("{runway} {}", dir.short_label()).into()),
                        action: Some(MenuAction::TogglePatternSubmenu),
                        tone: InstructorMenuRowTone::AccentCyan,
                        indented: false,
                        section_break: !rows.is_empty(),
                    });
                    if pattern_submenu_open {
                        for (label, join) in [
                            (
                                format!("→ Downwind ({runway} {})", dir.short_label()),
                                PatternJoinMode::Direct {
                                    leg: PatternLeg::Downwind,
                                },
                            ),
                            (
                                format!("→ Base-Final ({runway} {})", dir.short_label()),
                                PatternJoinMode::Direct {
                                    leg: PatternLeg::BaseToFinal,
                                },
                            ),
                            (
                                format!("→ Overhead ({runway} {})", dir.short_label()),
                                PatternJoinMode::Overhead,
                            ),
                            (
                                format!("→ Upwind ({runway} {})", dir.short_label()),
                                PatternJoinMode::Direct {
                                    leg: PatternLeg::Upwind,
                                },
                            ),
                        ] {
                            let base_from_dead_side = matches!(
                                join,
                                PatternJoinMode::Direct {
                                    leg: PatternLeg::BaseToFinal
                                }
                            ) && is_on_dead_side(
                                physical,
                                anchors,
                                pattern_ctx.published,
                                runway,
                                dir,
                            );
                            if base_from_dead_side {
                                continue;
                            }
                            rows.push(InstructorMenuRow {
                                label: label.into(),
                                detail: None,
                                action: Some(MenuAction::JoinTrafficPattern {
                                    runway: runway.clone(),
                                    direction: Some(dir),
                                    join,
                                }),
                                tone: InstructorMenuRowTone::Normal,
                                indented: true,
                                section_break: false,
                            });
                        }
                        for vfr in pattern_ctx.vfr_points {
                            rows.push(InstructorMenuRow {
                                label: format!("→ Via {} (DWD)", vfr.name).into(),
                                detail: Some(SharedString::new_static("VFR")),
                                action: Some(MenuAction::JoinTrafficPattern {
                                    runway: runway.clone(),
                                    direction: Some(dir),
                                    join: PatternJoinMode::ViaVfrPoint {
                                        point_name: vfr.name.clone(),
                                        target_leg: PatternLeg::Downwind,
                                    },
                                }),
                                tone: InstructorMenuRowTone::AccentCyan,
                                indented: true,
                                section_break: false,
                            });
                        }
                    }
                }
            }
        }
        Shutdown => {
            push_row(
                &mut rows,
                SharedString::new_static("No ground actions available"),
                None,
                InstructorMenuRowTone::Muted,
                None,
            );
        }
    }
    rows
}

#[cfg(test)]
pub(crate) fn context_menu_props(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    map: Bounds<Pixels>,
) -> Option<ContextMenuProps> {
    context_menu_props_with_patterns(
        interaction,
        aircraft,
        &[],
        PatternContext::default(),
        false,
        &[],
        &[],
        atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        map,
    )
}

#[cfg(test)]
pub(crate) fn context_menu_props_for_session(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    anchors: &[Anchor],
    in_session: bool,
    emulated_neighbors: &[AtcCallsign],
    atc_positions: &[AtcPosition],
    map: Bounds<Pixels>,
) -> Option<ContextMenuProps> {
    context_menu_props_with_patterns(
        interaction,
        aircraft,
        anchors,
        PatternContext::default(),
        in_session,
        emulated_neighbors,
        atc_positions,
        atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        map,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Pure projection takes explicit read-only session slices without coupling to WorkspaceState."
)]
pub(crate) fn context_menu_props_with_patterns(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    anchors: &[Anchor],
    pattern_ctx: PatternContext<'_>,
    in_session: bool,
    emulated_neighbors: &[AtcCallsign],
    atc_positions: &[AtcPosition],
    transition_altitude_ft: i32,
    map: Bounds<Pixels>,
) -> Option<ContextMenuProps> {
    let cursor = interaction.menu_anchor?;
    if interaction.selected_aircraft.as_ref() != Some(&aircraft.aircraft_id) {
        return None;
    }
    let mut rows = operational_rows(
        aircraft,
        anchors,
        pattern_ctx,
        interaction.pattern_submenu_open,
        interaction.airborne_submenu,
        transition_altitude_ft,
    );
    let transfer_rows = if in_session {
        instructor_transfer_rows(
            &aircraft.student,
            emulated_neighbors,
            atc_positions,
            interaction.transfer_submenu_open,
        )
    } else {
        Vec::new()
    };
    let has_wide_rows = !transfer_rows.is_empty()
        || aircraft.physical.traffic_pattern.is_some()
        || rows.iter().any(|row| row.detail.is_some() || row.indented);
    for (index, mut row) in transfer_rows.into_iter().enumerate() {
        if index == 0 && !rows.is_empty() {
            row.section_break = true;
        }
        rows.push(row);
    }
    let has_flight_plan_break = !rows.is_empty();
    rows.push(InstructorMenuRow {
        label: SharedString::new_static("View Flight Plan"),
        detail: None,
        indented: false,
        section_break: has_flight_plan_break,
        tone: InstructorMenuRowTone::Normal,
        action: Some(MenuAction::ViewFlightPlan),
    });

    let count = f32::from(u16::try_from(rows.len()).unwrap_or(u16::MAX));
    let width = if has_wide_rows {
        WIDE_MENU_WIDTH
    } else {
        MENU_WIDTH
    };
    let extra = if has_wide_rows { px(4.0) } else { px(3.0) };
    let dimensions = size(
        width.min(map.size.width),
        (HEADER_HEIGHT + ROW_HEIGHT * count + extra).min(map.size.height),
    );
    let header: SharedString = if let Some(pattern) = aircraft.physical.traffic_pattern.as_ref() {
        let leg = pattern_leg_compact_code(pattern.leg);
        if let Some(badge) = pattern_maneuver_badge(pattern.maneuver) {
            format!("{} · {leg} · {badge}", aircraft.callsign).into()
        } else {
            format!(
                "{} · {} {} · {leg}",
                aircraft.callsign,
                pattern.runway,
                pattern.direction.short_label()
            )
            .into()
        }
    } else {
        format!(
            "{} · {}",
            aircraft.callsign,
            ground_state_label(aircraft.physical.ground_state)
        )
        .into()
    };
    Some(ContextMenuProps {
        bounds: Bounds::new(popover_offset(cursor, map, dimensions), dimensions),
        header,
        rows,
    })
}

#[derive(Debug)]
pub enum ContextMenuOutcome {
    Ignored,
    Dismissed,
    SubmenuToggled,
    ModeChanged,
    OpenFlightPlan,
    DispatchCommand(TrainerCommand),
}

impl InstructorInteraction {
    #[expect(
        clippy::too_many_lines,
        reason = "Legacy context menu dispatcher; scheduled for split in post-Phase 5 cleanup (#147)."
    )]
    pub(crate) fn choose_menu_action(
        &mut self,
        action: MenuAction,
        aircraft: Option<&AircraftState>,
        anchors: &[Anchor],
        in_session: bool,
        emulated_neighbors: &[AtcCallsign],
    ) -> ContextMenuOutcome {
        if self.menu_anchor.is_none() {
            return ContextMenuOutcome::Ignored;
        }
        let Some(aircraft) = aircraft
            .filter(|aircraft| self.selected_aircraft.as_ref() == Some(&aircraft.aircraft_id))
        else {
            self.dismiss_menu();
            return ContextMenuOutcome::Dismissed;
        };

        if matches!(action, MenuAction::ToggleTransferSubmenu) {
            let can_toggle = in_session
                && aircraft.student.label_control != LabelControlState::Assumed
                && aircraft.student.pending_transfer.is_none()
                && emulated_neighbors.len() >= 2;
            if can_toggle {
                self.transfer_submenu_open = !self.transfer_submenu_open;
                if self.transfer_submenu_open {
                    self.pattern_submenu_open = false;
                    self.airborne_submenu = None;
                }
                return ContextMenuOutcome::SubmenuToggled;
            }
            self.transfer_submenu_open = false;
            return ContextMenuOutcome::Dismissed;
        }

        if matches!(action, MenuAction::TogglePatternSubmenu) {
            let can_toggle = aircraft.physical.ground_state == GroundState::Flight
                && (aircraft.physical.traffic_pattern.is_some()
                    || !available_pattern_runways(anchors, &[]).is_empty());
            if can_toggle {
                self.pattern_submenu_open = !self.pattern_submenu_open;
                if self.pattern_submenu_open {
                    self.transfer_submenu_open = false;
                    self.airborne_submenu = None;
                }
                return ContextMenuOutcome::SubmenuToggled;
            }
            self.pattern_submenu_open = false;
            return ContextMenuOutcome::Dismissed;
        }

        if let MenuAction::ToggleAirborneSubmenu(submenu) = action {
            if is_vectorable(aircraft) {
                self.airborne_submenu = if self.airborne_submenu == Some(submenu) {
                    None
                } else {
                    Some(submenu)
                };
                if self.airborne_submenu.is_some() {
                    self.transfer_submenu_open = false;
                    self.pattern_submenu_open = false;
                }
                return ContextMenuOutcome::SubmenuToggled;
            }
            self.airborne_submenu = None;
            return ContextMenuOutcome::Dismissed;
        }

        self.dismiss_menu();
        let aircraft_id = aircraft.aircraft_id.clone();

        match action {
            MenuAction::InitiateInboundTransfer(from_position) => {
                if !in_session
                    || aircraft.student.label_control == LabelControlState::Assumed
                    || aircraft.student.pending_transfer.is_some()
                {
                    return ContextMenuOutcome::Dismissed;
                }
                let Some(canonical) = emulated_neighbors.iter().find(|neighbor| {
                    neighbor
                        .as_str()
                        .eq_ignore_ascii_case(from_position.as_str())
                }) else {
                    return ContextMenuOutcome::Dismissed;
                };
                self.mode = InteractionMode::Idle;
                return ContextMenuOutcome::DispatchCommand(
                    TrainerCommand::InitiateInboundTransfer {
                        aircraft_id,
                        from_position: canonical.clone(),
                    },
                );
            }
            MenuAction::CancelInboundTransfer => {
                if !in_session
                    || !matches!(
                        aircraft.student.pending_transfer,
                        Some(PendingTransfer::Inbound { .. })
                    )
                {
                    return ContextMenuOutcome::Dismissed;
                }
                self.mode = InteractionMode::Idle;
                return ContextMenuOutcome::DispatchCommand(
                    TrainerCommand::CancelInboundTransfer { aircraft_id },
                );
            }
            MenuAction::AcceptOutboundTransfer => {
                if !in_session
                    || !matches!(
                        aircraft.student.pending_transfer,
                        Some(PendingTransfer::Outbound { .. })
                    )
                {
                    return ContextMenuOutcome::Dismissed;
                }
                self.mode = InteractionMode::Idle;
                return ContextMenuOutcome::DispatchCommand(
                    TrainerCommand::AcceptOutboundTransfer { aircraft_id },
                );
            }
            MenuAction::RejectOutboundTransfer => {
                if !in_session
                    || !matches!(
                        aircraft.student.pending_transfer,
                        Some(PendingTransfer::Outbound { .. })
                    )
                {
                    return ContextMenuOutcome::Dismissed;
                }
                self.mode = InteractionMode::Idle;
                return ContextMenuOutcome::DispatchCommand(
                    TrainerCommand::RejectOutboundTransfer { aircraft_id },
                );
            }
            MenuAction::Takeoff => {
                if let Some(command) = build_takeoff_command(aircraft, anchors) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::TakeoffIntoPattern { direction } => {
                if let Some(command) =
                    build_takeoff_into_pattern_command(aircraft, anchors, direction)
                {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::RejectTakeoff => {
                if let Some(command) = build_reject_takeoff_command(aircraft) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::PickLanding(option) => {
                if runway_eligibility(&aircraft.physical, anchors).can_land
                    && aircraft.physical.traffic_pattern.is_none()
                {
                    self.mode = InteractionMode::PickLanding { option };
                    return ContextMenuOutcome::ModeChanged;
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::PatternLand(option) => {
                if let Some(command) = build_pattern_land_command(aircraft, anchors, option) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::GoAround => {
                if let Some(command) = build_go_around_command(aircraft) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::StartVectorHeading => {
                if is_vectorable(aircraft) {
                    self.mode = InteractionMode::VectorHeading {
                        trigger: VectorTrigger::Manual,
                    };
                    return ContextMenuOutcome::ModeChanged;
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::AssignAltitude(altitude_ft) => {
                if let Some(command) = build_assign_altitude_command(aircraft, altitude_ft) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::AssignSpeed(speed_kt) => {
                if let Some(command) = build_assign_speed_command(aircraft, speed_kt) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::ToggleAirborneSubmenu(_) => return ContextMenuOutcome::Dismissed,
            MenuAction::JoinTrafficPattern {
                runway,
                direction,
                join,
            } => {
                if let Some(command) =
                    build_join_pattern_command(aircraft, anchors, &runway, direction, join)
                {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::ExtendUpwind => {
                if let Some(command) = build_extend_upwind_command(aircraft) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::ExtendDownwind => {
                if let Some(command) = build_extend_downwind_command(aircraft) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::OrbitPattern(direction) => {
                if let Some(command) = build_orbit_pattern_command(aircraft, direction) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::ResumePattern => {
                if let Some(command) = build_resume_pattern_command(aircraft) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::DepartPatternHeading(heading_deg) => {
                if let Some(command) = build_depart_pattern_command(
                    aircraft,
                    PatternDeparture::Heading {
                        heading_deg: f32::from(heading_deg),
                    },
                ) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::DepartPatternVfr(point_name) => {
                if let Some(command) = build_depart_pattern_command(
                    aircraft,
                    PatternDeparture::ViaVfrPoint { point_name },
                ) {
                    self.mode = InteractionMode::Idle;
                    return ContextMenuOutcome::DispatchCommand(command);
                }
                return ContextMenuOutcome::Dismissed;
            }
            MenuAction::ViewFlightPlan => return ContextMenuOutcome::OpenFlightPlan,
            MenuAction::ToggleTransferSubmenu | MenuAction::TogglePatternSubmenu => {
                return ContextMenuOutcome::Dismissed;
            }
            _ => {}
        }

        if !menu_rows(&aircraft.physical)
            .into_iter()
            .flatten()
            .any(|row| row.action.as_ref() == Some(&action))
        {
            return ContextMenuOutcome::Dismissed;
        }
        let command = match action {
            MenuAction::Pushback { with_startup } => {
                self.mode = InteractionMode::pick_pushback(with_startup);
                return ContextMenuOutcome::ModeChanged;
            }
            MenuAction::PickRoute => {
                self.mode = InteractionMode::PickRoute;
                return ContextMenuOutcome::ModeChanged;
            }
            MenuAction::ClearanceReceived => TrainerCommand::MarkClearanceReceived { aircraft_id },
            MenuAction::ApproveStartup => TrainerCommand::ApproveStartup { aircraft_id },
            MenuAction::Move => TrainerCommand::MoveGroundAircraft { aircraft_id },
            MenuAction::Stop => TrainerCommand::StopGroundAircraft { aircraft_id },
            MenuAction::MarkDepReady => TrainerCommand::MarkDepReady { aircraft_id },
            MenuAction::Shutdown => TrainerCommand::MarkShutdown { aircraft_id },
            MenuAction::Takeoff
            | MenuAction::TakeoffIntoPattern { .. }
            | MenuAction::RejectTakeoff
            | MenuAction::PickLanding(_)
            | MenuAction::PatternLand(_)
            | MenuAction::GoAround
            | MenuAction::StartVectorHeading
            | MenuAction::ToggleAirborneSubmenu(_)
            | MenuAction::AssignAltitude(_)
            | MenuAction::AssignSpeed(_)
            | MenuAction::TogglePatternSubmenu
            | MenuAction::JoinTrafficPattern { .. }
            | MenuAction::ExtendUpwind
            | MenuAction::ExtendDownwind
            | MenuAction::OrbitPattern(_)
            | MenuAction::ResumePattern
            | MenuAction::DepartPatternHeading(_)
            | MenuAction::DepartPatternVfr(_)
            | MenuAction::ToggleTransferSubmenu
            | MenuAction::InitiateInboundTransfer(_)
            | MenuAction::CancelInboundTransfer
            | MenuAction::AcceptOutboundTransfer
            | MenuAction::RejectOutboundTransfer
            | MenuAction::ViewFlightPlan => return ContextMenuOutcome::Dismissed,
        };
        self.mode = InteractionMode::Idle;
        ContextMenuOutcome::DispatchCommand(command)
    }
}
#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{MovementMode, PhysicalAircraftState, SquawkMode},
        GroundAnchorId, GroundState, PushbackPlan,
    };
    use gpui::{point, px, size, Bounds};

    use super::{menu_rows, popover_offset};

    fn physical(ground_state: GroundState) -> PhysicalAircraftState {
        PhysicalAircraftState {
            lat_deg: 0.0,
            lon_deg: 0.0,
            heading_deg: 0.0,
            altitude_ft: 0.0,
            ground_speed_kt: 0.0,
            air_speed_kt: None,
            vertical_speed_fpm: 0.0,
            movement_mode: MovementMode::Holding,
            squawk_mode: SquawkMode::Standby,
            squawk_code: None,
            stand_label: None,
            ground_state,
            active_ground_route: Vec::new(),
            draft_ground_route: Vec::new(),
            active_pushback: None,
            active_ground_leg_speed_kt: None,
            auto_stopped_for_occupancy: false,
            runway_clearance: None,
            traffic_pattern: None,
            airborne_targets: None,
        }
    }

    fn assert_rows(physical: &PhysicalAircraftState, expected: &[(&str, bool)]) {
        let actual: Vec<_> = menu_rows(physical)
            .into_iter()
            .flatten()
            .map(|row| (row.label, row.action.is_some()))
            .collect();
        assert_eq!(actual, expected, "{:?}", physical.ground_state);
    }

    #[test]
    fn pre_taxi_actions_follow_clearance_and_atomic_pushback() {
        use GroundState::{Cleared, New, Pushback};

        assert_rows(&physical(New), &[("Clearance Received", true)]);
        assert_rows(
            &physical(Cleared),
            &[
                ("Pushback…", true),
                ("Pushback & Startup…", true),
                ("Startup Approved", true),
            ],
        );
        let mut pushing = physical(Pushback);
        assert_rows(&pushing, &[("Startup Approved", true)]);

        pushing.movement_mode = MovementMode::Pushback;
        pushing.ground_speed_kt = 3.0;
        assert_rows(&pushing, &[("Pushback in progress…", false)]);
        pushing.ground_speed_kt = 0.0;
        pushing.active_pushback = Some(PushbackPlan {
            anchor_id: GroundAnchorId::new("PB-1"),
            facing_deg: 90,
            with_startup: false,
        });
        assert_rows(&pushing, &[("Pushback in progress…", false)]);
    }

    #[test]
    fn startup_and_arrival_use_the_draft_route_for_move() {
        for state in [GroundState::Startup, GroundState::Arrived] {
            let mut aircraft = physical(state);
            aircraft.active_ground_route.push(GroundAnchorId::new("A1"));
            assert_rows(
                &aircraft,
                &[
                    ("Select Taxi Route", true),
                    ("Move", false),
                    ("Stop", false),
                ],
            );
            aircraft.draft_ground_route.push(GroundAnchorId::new("A2"));
            assert_rows(
                &aircraft,
                &[("Select Taxi Route", true), ("Move", true), ("Stop", false)],
            );
            if state == GroundState::Arrived {
                aircraft.movement_mode = MovementMode::Vacating;
                assert_rows(
                    &aircraft,
                    &[("Select Taxi Route", true), ("Move", true), ("Stop", false)],
                );
            }
        }
    }

    #[test]
    fn taxi_actions_follow_motion_and_remaining_route() {
        for (state, terminal_action) in [
            (GroundState::TaxiOut, "Mark Dep Ready"),
            (GroundState::TaxiIn, "Shutdown"),
        ] {
            let mut aircraft = physical(state);
            aircraft.draft_ground_route.push(GroundAnchorId::new("A0"));
            assert_rows(
                &aircraft,
                &[
                    ("Edit Taxi Route", true),
                    ("Move", false),
                    ("Stop", false),
                    (terminal_action, true),
                ],
            );
            aircraft.active_ground_route.push(GroundAnchorId::new("A1"));
            let stopped = [
                ("Edit Taxi Route", true),
                ("Move", true),
                ("Stop", false),
                (terminal_action, true),
            ];
            assert_rows(&aircraft, &stopped);

            aircraft.movement_mode = MovementMode::Taxiing;
            // Taxiing can start with zero speed before the next simulation tick.
            assert_rows(
                &aircraft,
                &[("Edit Taxi Route", true), ("Move", false), ("Stop", true)],
            );

            aircraft.movement_mode = MovementMode::Holding;
            aircraft.auto_stopped_for_occupancy = true;
            assert_rows(&aircraft, &stopped);
        }
    }

    #[test]
    fn terminal_and_airborne_states_only_show_status() {
        for state in [
            GroundState::DepReady,
            GroundState::Shutdown,
            GroundState::Flight,
        ] {
            assert_rows(&physical(state), &[("No ground actions available", false)]);
        }
    }

    #[test]
    fn menu_fits_near_all_four_map_edges() {
        let map = Bounds::new(point(px(130.), px(64.)), size(px(500.), px(300.)));
        let menu = size(px(200.), px(130.));
        for (cursor, offset) in [
            ((131., 200.), (9., 144.)),
            ((629., 200.), (291., 144.)),
            ((350., 65.), (228., 9.)),
            ((350., 363.), (228., 161.)),
        ] {
            let actual = popover_offset(point(px(cursor.0), px(cursor.1)), map, menu);
            assert_eq!(actual, point(px(offset.0), px(offset.1)));
        }
    }

    #[test]
    fn instructor_transfer_menu_handles_single_vs_multi_neighbors_and_pending_states() {
        use super::{
            context_menu_props_for_session, instructor_transfer_rows, ContextMenuOutcome, MenuAction,
        };
        use crate::core::role::InstructorInteraction;
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
                PendingTransfer, StudentAircraftState, WakeTurbulenceCategory,
            },
            ids::{AircraftId, AtcCallsign},
            protocol::TrainerCommand,
            session::AtcPosition,
        };

        let sample_ac = |student: StudentAircraftState| AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI208".into(),
            aircraft_type: "B77W".into(),
            wake_turbulence: WakeTurbulenceCategory::Heavy,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "EDDF".into(),
                destination_airfield: "UKBB".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: String::new(),
                remarks: String::new(),
            },
            physical: physical(GroundState::Arrived),
            student,
            draft_path: None,
            active_path: None,
            revision: 1,
        };
        let catalog = vec![
            AtcPosition {
                callsign: AtcCallsign::new("UKBB_DEL"),
                frequency_mhz: "130.275".into(),
            },
            AtcPosition {
                callsign: AtcCallsign::new("UKBB_1_TWR"),
                frequency_mhz: "119.300".into(),
            },
        ];
        let map = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));

        // 0 online neighbors -> disabled cue.
        let free = sample_ac(StudentAircraftState::default());
        let empty = instructor_transfer_rows(&free.student, &[], &catalog, false);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].label.as_ref(), "Transfer as ▸");
        assert_eq!(
            empty[0].detail.as_ref().map(AsRef::as_ref),
            Some("No online neighbors")
        );
        assert!(empty[0].action.is_none());

        // 1 online neighbor -> direct 1-click InitiateInboundTransfer.
        let one_neighbor = vec![AtcCallsign::new("UKBB_1_TWR")];
        let single = instructor_transfer_rows(&free.student, &one_neighbor, &catalog, false);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].label.as_ref(), "Transfer as UKBB_1_TWR");
        assert_eq!(
            single[0].action,
            Some(MenuAction::InitiateInboundTransfer(AtcCallsign::new(
                "UKBB_1_TWR"
            )))
        );

        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(free.aircraft_id.clone()),
            menu_anchor: Some(point(px(120.), px(120.))),
            ..Default::default()
        };
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::InitiateInboundTransfer(AtcCallsign::new("UKBB_1_TWR")),
                Some(&free),
                &[],
                true,
                &one_neighbor,
            ),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::InitiateInboundTransfer {
                aircraft_id,
                from_position,
            }) if aircraft_id == free.aircraft_id && from_position == AtcCallsign::new("UKBB_1_TWR")
        ));

        // >=2 online neighbors -> expandable submenu keeping menu open, then dispatches on click.
        let two_neighbors = vec![
            AtcCallsign::new("UKBB_1_TWR"),
            AtcCallsign::new("UKBB_DEL"),
        ];
        interaction.menu_anchor = Some(point(px(120.), px(120.)));
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::ToggleTransferSubmenu,
                Some(&free),
                &[],
                true,
                &two_neighbors,
            ),
            ContextMenuOutcome::SubmenuToggled
        ));
        assert!(interaction.transfer_submenu_open);
        assert!(interaction.menu_anchor.is_some());

        let props = context_menu_props_for_session(
            &interaction,
            &free,
            &[],
            true,
            &two_neighbors,
            &catalog,
            map,
        )
        .unwrap();
        let indented: Vec<_> = props
            .rows
            .iter()
            .filter(|row| row.indented)
            .map(|row| (row.label.as_ref(), row.detail.as_ref().map(AsRef::as_ref)))
            .collect();
        assert_eq!(
            indented,
            vec![
                ("← UKBB_1_TWR", Some("119.300")),
                ("← UKBB_DEL", Some("130.275")),
            ]
        );
        assert!(props.rows.iter().any(|row| row.section_break));

        // Offline neighbor rejected cleanly.
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::InitiateInboundTransfer(AtcCallsign::new("UKBV_CTR")),
                Some(&free),
                &[],
                true,
                &two_neighbors,
            ),
            ContextMenuOutcome::Dismissed
        ));

        // PendingOutbound offers Accept / Reject.
        let outbound = sample_ac(StudentAircraftState {
            label_control: LabelControlState::Assumed,
            pending_transfer: Some(PendingTransfer::Outbound {
                to_position: AtcCallsign::new("UKBB_1_TWR"),
            }),
            ..Default::default()
        });
        let out_rows = instructor_transfer_rows(&outbound.student, &two_neighbors, &catalog, false);
        assert_eq!(out_rows[0].label.as_ref(), "Accept Transfer (→ UKBB_1_TWR)");
        assert_eq!(out_rows[0].action, Some(MenuAction::AcceptOutboundTransfer));
        assert_eq!(out_rows[1].label.as_ref(), "Reject Transfer");
        assert_eq!(out_rows[1].action, Some(MenuAction::RejectOutboundTransfer));
        interaction.menu_anchor = Some(point(px(120.), px(120.)));
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::AcceptOutboundTransfer,
                Some(&outbound),
                &[],
                true,
                &two_neighbors,
            ),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::AcceptOutboundTransfer { .. })
        ));

        // PendingInbound offers Cancel Inbound Transfer.
        let inbound = sample_ac(StudentAircraftState {
            label_control: LabelControlState::Free,
            pending_transfer: Some(PendingTransfer::Inbound {
                from_position: AtcCallsign::new("UKBB_DEL"),
            }),
            ..Default::default()
        });
        let in_rows = instructor_transfer_rows(&inbound.student, &two_neighbors, &catalog, false);
        assert_eq!(
            in_rows[0].label.as_ref(),
            "Cancel Inbound Transfer (← UKBB_DEL)"
        );
        interaction.menu_anchor = Some(point(px(120.), px(120.)));
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::CancelInboundTransfer,
                Some(&inbound),
                &[],
                true,
                &two_neighbors,
            ),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::CancelInboundTransfer { .. })
        ));

        // Assumed with no pending transfer appends no transfer rows.
        let assumed = sample_ac(StudentAircraftState {
            label_control: LabelControlState::Assumed,
            ..Default::default()
        });
        assert!(instructor_transfer_rows(&assumed.student, &two_neighbors, &catalog, false).is_empty());

        // View Flight Plan row appears at the bottom of the instructor menu and opens the strip.
        interaction.menu_anchor = Some(point(px(120.), px(120.)));
        let fpl_props = context_menu_props_for_session(
            &interaction,
            &assumed,
            &[],
            true,
            &two_neighbors,
            &catalog,
            map,
        )
        .unwrap();
        let last = fpl_props.rows.last().expect("view flight plan row");
        assert_eq!(last.label.as_ref(), "View Flight Plan");
        assert_eq!(last.action, Some(MenuAction::ViewFlightPlan));
        assert!(last.section_break);
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::ViewFlightPlan,
                Some(&assumed),
                &[],
                true,
                &two_neighbors,
            ),
            ContextMenuOutcome::OpenFlightPlan
        ));
        assert!(interaction.menu_anchor.is_none());
    }

    #[test]
    fn tower_context_menu_gates_takeoff_to_tora_or_stop_and_go_and_landing_to_tdz() {
        use super::{context_menu_props_for_session, ContextMenuOutcome, MenuAction};
        use crate::{
            core::role::{InstructorInteraction, InteractionMode},
            sector::Anchor,
        };
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LandingOption,
                RunwayClearance, StudentAircraftState, WakeTurbulenceCategory,
            },
            ids::AircraftId,
            protocol::TrainerCommand,
            AnchorCapability, AnchorSpeedClass,
        };

        const TORA: (f64, f64) = (50.326_466_111_1, 30.903_933_333_3);
        const TDZ: (f64, f64) = (50.328_552_152_8, 30.904_116_805_6);
        let anchors = vec![
            Anchor {
                id: "HOLD-A1".into(),
                lat_deg: 50.326_0,
                lon_deg: 30.902_0,
                position: [0.0, 0.0],
                speed_class: AnchorSpeedClass::Standard,
                capabilities: vec![AnchorCapability::Taxi],
            },
            Anchor {
                id: "RWY-36R-TORA".into(),
                lat_deg: TORA.0,
                lon_deg: TORA.1,
                position: [10.0, 10.0],
                speed_class: AnchorSpeedClass::Main,
                capabilities: vec![AnchorCapability::Taxi, AnchorCapability::Tora],
            },
            Anchor {
                id: "RWY-36R-TDZ".into(),
                lat_deg: TDZ.0,
                lon_deg: TDZ.1,
                position: [20.0, 20.0],
                speed_class: AnchorSpeedClass::Main,
                capabilities: vec![AnchorCapability::Tdz],
            },
        ];
        let map = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let make_ac = |state, pos: (f64, f64)| {
            let mut p = physical(state);
            (p.lat_deg, p.lon_deg) = pos;
            AircraftState {
                aircraft_id: AircraftId::new("ac_twr"),
                origin: AircraftOrigin::Scenario,
                callsign: "AUI101".into(),
                aircraft_type: "A320".into(),
                wake_turbulence: WakeTurbulenceCategory::Medium,
                flight_plan: FlightPlan {
                    flight_rules: FlightRuleType::Ifr,
                    departure_airfield: "UKBB".into(),
                    destination_airfield: "EPWA".into(),
                    alternate_airfield: None,
                    cruise_altitude_ft: Some(34_000),
                    route: String::new(),
                    remarks: String::new(),
                },
                physical: p,
                student: StudentAircraftState::default(),
                draft_path: None,
                active_path: None,
                revision: 1,
            }
        };

        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(AircraftId::new("ac_twr")),
            menu_anchor: Some(point(px(120.), px(120.))),
            ..Default::default()
        };

        // Holding off TORA: no Takeoff row, and attempting Takeoff dismisses cleanly.
        let off_tora = make_ac(GroundState::DepReady, (50.326_0, 30.902_0));
        let off_props =
            context_menu_props_for_session(&interaction, &off_tora, &anchors, true, &[], &[], map)
                .unwrap();
        assert!(!off_props
            .rows
            .iter()
            .any(|row| row.action == Some(MenuAction::Takeoff)));
        assert!(matches!(
            interaction.choose_menu_action(MenuAction::Takeoff, Some(&off_tora), &anchors, true, &[]),
            ContextMenuOutcome::Dismissed
        ));

        // Stationary at TORA: Takeoff row enabled and dispatches TrainerCommand::Takeoff.
        let at_tora = make_ac(GroundState::DepReady, TORA);
        interaction.menu_anchor = Some(point(px(120.), px(120.)));
        let tora_props =
            context_menu_props_for_session(&interaction, &at_tora, &anchors, true, &[], &[], map)
                .unwrap();
        assert!(tora_props
            .rows
            .iter()
            .any(|row| row.label.as_ref() == "Takeoff (RWY 36R)"
                && row.action == Some(MenuAction::Takeoff)));
        assert!(matches!(
            interaction.choose_menu_action(MenuAction::Takeoff, Some(&at_tora), &anchors, true, &[]),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::Takeoff { aircraft_id })
                if aircraft_id == at_tora.aircraft_id
        ));

        // During TakeoffRoll: Reject Takeoff offered and dispatches TriggerRejectedTakeoff.
        let mut rolling = make_ac(GroundState::DepReady, TORA);
        rolling.physical.movement_mode = MovementMode::TakeoffRoll;
        rolling.physical.ground_speed_kt = 65.0;
        interaction.menu_anchor = Some(point(px(120.), px(120.)));
        let roll_props =
            context_menu_props_for_session(&interaction, &rolling, &anchors, true, &[], &[], map)
                .unwrap();
        assert!(roll_props
            .rows
            .iter()
            .any(|row| row.action == Some(MenuAction::RejectTakeoff)));
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::RejectTakeoff,
                Some(&rolling),
                &anchors,
                true,
                &[],
            ),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::TriggerRejectedTakeoff { .. })
        ));

        // Airborne with TDZ anchors: all four TDZ landing options shown; Go Around only on active approach.
        let mut airborne = make_ac(GroundState::Flight, (50.25, 30.91));
        airborne.physical.movement_mode = MovementMode::Airborne;
        airborne.physical.ground_speed_kt = 160.0;
        interaction.menu_anchor = Some(point(px(120.), px(120.)));
        let flight_props =
            context_menu_props_for_session(&interaction, &airborne, &anchors, true, &[], &[], map)
                .unwrap();
        for option in [
            LandingOption::FullStop,
            LandingOption::TouchAndGo,
            LandingOption::LowPass,
            LandingOption::StopAndGo,
        ] {
            assert!(flight_props
                .rows
                .iter()
                .any(|row| row.action == Some(MenuAction::PickLanding(option))));
        }
        assert!(!flight_props
            .rows
            .iter()
            .any(|row| row.action == Some(MenuAction::GoAround)));

        // Choosing Touch & Go enters PickLanding mode.
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::PickLanding(LandingOption::TouchAndGo),
                Some(&airborne),
                &anchors,
                true,
                &[],
            ),
            ContextMenuOutcome::ModeChanged
        ));
        assert_eq!(
            interaction.mode,
            InteractionMode::PickLanding {
                option: LandingOption::TouchAndGo
            }
        );

        // Without TDZ anchors, landing options are omitted.
        interaction.menu_anchor = Some(point(px(120.), px(120.)));
        let no_tdz = context_menu_props_for_session(
            &interaction,
            &airborne,
            &anchors[..2],
            true,
            &[],
            &[],
            map,
        )
        .unwrap();
        assert!(!no_tdz
            .rows
            .iter()
            .any(|row| matches!(row.action, Some(MenuAction::PickLanding(_)))));

        // Active landing clearance enables Go Around.
        airborne.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36R".into(),
            option: LandingOption::FullStop,
        });
        let approach_props =
            context_menu_props_for_session(&interaction, &airborne, &anchors, true, &[], &[], map)
                .unwrap();
        assert!(approach_props
            .rows
            .iter()
            .any(|row| row.action == Some(MenuAction::GoAround)));
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::GoAround,
                Some(&airborne),
                &anchors,
                true,
                &[],
            ),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::TriggerGoAround { .. })
        ));

        // Full-stop LandingRoll disables Move until stopped, then enables manual taxi vacate.
        let mut landed = make_ac(GroundState::Arrived, TDZ);
        landed.physical.draft_ground_route.push(GroundAnchorId::new("HOLD-A1"));
        landed.physical.movement_mode = MovementMode::LandingRoll;
        landed.physical.ground_speed_kt = 45.0;
        interaction.menu_anchor = Some(point(px(120.), px(120.)));
        let roll_menu =
            context_menu_props_for_session(&interaction, &landed, &anchors, true, &[], &[], map)
                .unwrap();
        assert!(!roll_menu.rows.iter().any(|row| row.action == Some(MenuAction::Move)));
        assert!(roll_menu.rows.iter().any(|row| row.label.as_ref() == "Landing roll…"));

        landed.physical.movement_mode = MovementMode::Holding;
        landed.physical.ground_speed_kt = 0.0;
        let vacate_menu =
            context_menu_props_for_session(&interaction, &landed, &anchors, true, &[], &[], map)
                .unwrap();
        assert!(vacate_menu.rows.iter().any(|row| row.action == Some(MenuAction::Move)));
    }

    #[test]
    fn airborne_context_menu_starts_with_vector_heading_for_ifr_and_vfr() {
        use super::{
            context_menu_props, ContextMenuOutcome, InstructorInteraction, InstructorMenuRowTone,
            InteractionMode, MenuAction,
        };
        use crate::core::vectoring::{AirborneMenuSubmenu, VectorTrigger};
        use atc_shared::aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, StudentAircraftState,
            WakeTurbulenceCategory,
        };
        use atc_shared::ids::AircraftId;

        let map = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(700.)));
        let mut phys = physical(GroundState::Flight);
        phys.movement_mode = MovementMode::Airborne;
        phys.altitude_ft = 2_500.0;
        phys.ground_speed_kt = 180.0;
        let ifr = AircraftState {
            aircraft_id: AircraftId::new("ac_ifr"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "UKLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(12_000),
                route: String::new(),
                remarks: String::new(),
            },
            physical: phys,
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        };

        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(ifr.aircraft_id.clone()),
            menu_anchor: Some(point(px(140.), px(140.))),
            ..Default::default()
        };
        let props = context_menu_props(&interaction, &ifr, map).unwrap();
        // Upper (first) menu row must be Vector Heading… with Ctrl hint and orange accent.
        assert_eq!(props.rows[0].label.as_ref(), "Vector Heading…");
        assert_eq!(props.rows[0].detail.as_ref().map(AsRef::as_ref), Some("Ctrl"));
        assert_eq!(props.rows[0].tone, InstructorMenuRowTone::AccentOrange);
        assert_eq!(props.rows[0].action, Some(MenuAction::StartVectorHeading));
        assert!(props.rows.iter().any(|r| {
            r.action == Some(MenuAction::ToggleAirborneSubmenu(AirborneMenuSubmenu::Altitude))
        }));
        assert!(props.rows.iter().any(|r| {
            r.action == Some(MenuAction::ToggleAirborneSubmenu(AirborneMenuSubmenu::Speed))
        }));

        // Expanding Altitude submenu reveals preset rows and dispatches AssignAltitude.
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::ToggleAirborneSubmenu(AirborneMenuSubmenu::Altitude),
                Some(&ifr),
                &[],
                true,
                &[],
            ),
            ContextMenuOutcome::SubmenuToggled
        ));
        let expanded = context_menu_props(&interaction, &ifr, map).unwrap();
        assert!(expanded
            .rows
            .iter()
            .any(|r| r.indented && r.action == Some(MenuAction::AssignAltitude(3_000))));

        // Clicking Vector Heading… enters Manual vectoring mode.
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::StartVectorHeading,
                Some(&ifr),
                &[],
                true,
                &[],
            ),
            ContextMenuOutcome::ModeChanged
        ));
        assert_eq!(
            interaction.mode,
            InteractionMode::VectorHeading {
                trigger: VectorTrigger::Manual
            }
        );

        // VFR airborne aircraft outside a pattern are vectorable too.
        let mut vfr = ifr.clone();
        vfr.flight_plan.flight_rules = FlightRuleType::Vfr;
        interaction.mode = InteractionMode::Idle;
        interaction.menu_anchor = Some(point(px(140.), px(140.)));
        let vfr_props = context_menu_props(&interaction, &vfr, map).unwrap();
        assert_eq!(
            vfr_props.rows[0].action,
            Some(MenuAction::StartVectorHeading)
        );
    }
}
