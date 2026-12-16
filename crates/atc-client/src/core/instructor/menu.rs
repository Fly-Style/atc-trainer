use atc_shared::{
    aircraft::LandingOption,
    pattern::{PatternDirection, DEFAULT_PATTERN_HEIGHT_FT},
    protocol::TrainerCommand,
    rules, GroundState,
};
use gpui::{px, Bounds, Pixels, SharedString};

use crate::core::{
    menu::{menu_bounds, neighbor_frequency, MenuRow, MenuTone},
    role::{InstructorInteraction, InstructorSubmenu, InteractionMode},
};

use super::{
    action::{ActionOffer, AircraftAction},
    context::OpsContext,
    ground::{self, ground_state_label},
    pattern::{
        self, pattern_leg_compact_code, pattern_leg_short_label, pattern_maneuver_badge,
        PatternActiveOffers, PatternDepartKind, PatternJoinOffers,
    },
    runway::{
        self, landing_option_menu_label, landing_option_short_label, LandingOffers, TakeoffOffers,
    },
    transfer::{self, TransferOffers},
    vectoring::{self, format_altitude_label, AirborneMenuSubmenu, VectorTrigger, VectoringOffers},
};

const MENU_WIDTH: Pixels = px(202.0);
const WIDE_MENU_WIDTH: Pixels = px(248.0);

#[derive(Debug, Clone, PartialEq)]
pub enum MenuAction {
    Run(AircraftAction),
    Pushback { with_startup: bool },
    PickRoute,
    PickLanding(LandingOption),
    StartVectorHeading,
    ToggleSubmenu(InstructorSubmenu),
    ViewFlightPlan,
}

#[derive(Debug)]
pub(crate) struct ContextMenuProps {
    pub bounds: Bounds<Pixels>,
    pub header: SharedString,
    pub rows: Vec<MenuRow<MenuAction>>,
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

fn direction_detail(direction: PatternDirection) -> SharedString {
    format!(
        "{} · {DEFAULT_PATTERN_HEIGHT_FT:.0}ft",
        direction.short_label()
    )
    .into()
}

fn offer_row(
    label: impl Into<SharedString>,
    tone: MenuTone,
    offer: ActionOffer,
) -> MenuRow<MenuAction> {
    let row_tone = if offer.enabled { tone } else { MenuTone::Muted };
    MenuRow::item(
        label,
        row_tone,
        offer.enabled.then_some(MenuAction::Run(offer.action)),
    )
    .with_detail(
        (!offer.enabled)
            .then_some(offer.reason)
            .flatten()
            .map(SharedString::new_static),
    )
}

fn push_takeoff_rows(
    rows: &mut Vec<MenuRow<MenuAction>>,
    takeoff: TakeoffOffers,
    show_stop_and_go: bool,
) {
    let detail = (show_stop_and_go && takeoff.post_stop_and_go)
        .then_some(SharedString::new_static("Stop & Go"));
    rows.push(
        offer_row(
            format!("Takeoff (RWY {})", takeoff.runway),
            MenuTone::AccentGreen,
            takeoff.takeoff,
        )
        .with_detail(detail),
    );
    if let Some((dir, tp_offer)) = takeoff.takeoff_into_pattern {
        rows.push(
            offer_row(
                format!("Takeoff & TP ({})", takeoff.runway),
                MenuTone::AccentCyan,
                tp_offer,
            )
            .with_detail(Some(direction_detail(dir))),
        );
    }
}

fn push_landing_rows(rows: &mut Vec<MenuRow<MenuAction>>, landing: LandingOffers) {
    let section_break = !rows.is_empty();
    if landing.can_land {
        for (index, option) in landing.options.into_iter().enumerate() {
            let tone = if option == LandingOption::FullStop {
                MenuTone::AccentCyan
            } else {
                MenuTone::Normal
            };
            let (label, action) = match landing.in_pattern_runway.as_deref() {
                Some(runway) => (
                    SharedString::from(format!(
                        "{} ({runway})",
                        landing_option_short_label(option)
                    )),
                    MenuAction::Run(AircraftAction::PatternLand(option)),
                ),
                None => (
                    SharedString::new_static(landing_option_menu_label(option)),
                    MenuAction::PickLanding(option),
                ),
            };
            rows.push(
                MenuRow::item(label, tone, Some(action))
                    .with_section_break(index == 0 && section_break),
            );
        }
    } else if let Some(reason) = landing.reason {
        rows.push(
            MenuRow::item(SharedString::new_static(reason), MenuTone::Muted, None)
                .with_section_break(section_break),
        );
    }
}

fn push_ground_rows(
    rows: &mut Vec<MenuRow<MenuAction>>,
    ground: ground::GroundOffers,
    takeoff: Option<TakeoffOffers>,
) {
    if let Some(offer) = ground.clearance {
        rows.push(offer_row("Clearance Received", MenuTone::Normal, offer));
    }
    if ground.can_start_pushback {
        rows.push(MenuRow::item(
            "Pushback…",
            MenuTone::Normal,
            Some(MenuAction::Pushback {
                with_startup: false,
            }),
        ));
        rows.push(MenuRow::item(
            "Pushback & Startup…",
            MenuTone::Normal,
            Some(MenuAction::Pushback { with_startup: true }),
        ));
    }
    if ground.pushback_in_progress {
        rows.push(MenuRow::item(
            "Pushback in progress…",
            MenuTone::Muted,
            None,
        ));
    }
    if let Some(offer) = ground.approve_startup {
        rows.push(offer_row("Startup Approved", MenuTone::Normal, offer));
    }
    if ground.can_pick_route {
        let route_label = if ground.starting_taxi {
            "Select Taxi Route"
        } else {
            "Edit Taxi Route"
        };
        rows.push(MenuRow::item(
            route_label,
            MenuTone::Normal,
            Some(MenuAction::PickRoute),
        ));
    }
    if let Some(offer) = ground.move_ground {
        rows.push(offer_row("Move", MenuTone::Normal, offer));
    }
    if let Some(offer) = ground.stop_ground {
        rows.push(offer_row("Stop", MenuTone::Normal, offer));
    }
    if let Some(offer) = ground.terminal.filter(|offer| offer.enabled) {
        let label = match offer.action {
            AircraftAction::MarkDepReady => "Mark Dep Ready",
            AircraftAction::Shutdown => "Shutdown",
            _ => "",
        };
        rows.push(offer_row(label, MenuTone::Normal, offer));
    }
    if ground.landing_roll {
        rows.push(MenuRow::item("Landing roll…", MenuTone::Muted, None));
    }
    if let Some(takeoff) = takeoff {
        push_takeoff_rows(rows, takeoff, false);
    }
}

fn push_active_pattern_rows(
    rows: &mut Vec<MenuRow<MenuAction>>,
    active: PatternActiveOffers,
    landing: Option<LandingOffers>,
    go_around: Option<ActionOffer>,
    depart_open: bool,
) {
    if let Some((label, offer)) = active.resume {
        rows.push(offer_row(label, MenuTone::AccentGreen, offer));
    }
    if let Some(offer) = active.extend_upwind {
        rows.push(offer_row("Ext Upwind", MenuTone::AccentAmber, offer));
    }
    if let Some(offer) = active.extend_downwind {
        rows.push(offer_row("Ext Downwind", MenuTone::AccentAmber, offer));
    }
    rows.push(offer_row("Orbit L", MenuTone::Normal, active.orbit_left));
    rows.push(offer_row("Orbit R", MenuTone::Normal, active.orbit_right));
    rows.push(MenuRow::item(
        if depart_open {
            "Depart ▾"
        } else {
            "Depart ▸"
        },
        MenuTone::Normal,
        Some(MenuAction::ToggleSubmenu(InstructorSubmenu::Pattern)),
    ));
    if depart_open {
        for dep in active.departures {
            let (label, detail, tone) = match dep.kind {
                PatternDepartKind::CurrentHeading(hdg) => (
                    SharedString::from(format!("→ HDG {hdg:03}°")),
                    None,
                    MenuTone::Normal,
                ),
                PatternDepartKind::CompassHeading(hdg) => (
                    SharedString::from(format!("→ {hdg:03}°")),
                    None,
                    MenuTone::Normal,
                ),
                PatternDepartKind::VfrPoint(name) => (
                    SharedString::from(format!("→ {name}")),
                    Some(SharedString::new_static("VFR")),
                    MenuTone::AccentCyan,
                ),
            };
            rows.push(
                offer_row(label, tone, dep.offer)
                    .with_detail(detail)
                    .indented(),
            );
        }
    }
    if let Some(landing) = landing {
        push_landing_rows(rows, landing);
    }
    if let Some(offer) = go_around {
        rows.push(
            offer_row("Go Around", MenuTone::AccentAmber, offer)
                .with_detail(Some(SharedString::new_static("→ UPW"))),
        );
    }
}

fn push_vectoring_rows(
    rows: &mut Vec<MenuRow<MenuAction>>,
    ctx: &OpsContext<'_>,
    vec_offers: VectoringOffers,
    airborne_submenu: Option<AirborneMenuSubmenu>,
) {
    rows.push(
        MenuRow::item(
            "Vector Heading…",
            MenuTone::AccentOrange,
            Some(MenuAction::StartVectorHeading),
        )
        .with_detail(Some(SharedString::new_static("Ctrl"))),
    );

    let targets = ctx.aircraft.physical.airborne_targets;
    let alt_open = airborne_submenu == Some(AirborneMenuSubmenu::Altitude);
    let alt_detail = targets
        .and_then(|t| t.altitude_ft)
        .map(|alt| format_altitude_label(alt, ctx.transition_altitude_ft));
    rows.push(
        MenuRow::item(
            if alt_open {
                "Altitude ▾"
            } else {
                "Altitude ▸"
            },
            MenuTone::Normal,
            Some(MenuAction::ToggleSubmenu(InstructorSubmenu::Airborne(
                AirborneMenuSubmenu::Altitude,
            ))),
        )
        .with_detail(alt_detail),
    );
    if alt_open {
        for offer in vec_offers.altitude_presets {
            let AircraftAction::AssignAltitude(alt_ft) = offer.action else {
                continue;
            };
            rows.push(
                offer_row(
                    format_altitude_label(alt_ft, ctx.transition_altitude_ft),
                    MenuTone::Normal,
                    offer,
                )
                .indented(),
            );
        }
    }

    let spd_open = airborne_submenu == Some(AirborneMenuSubmenu::Speed);
    let spd_detail = Some(targets.and_then(|t| t.speed_kt).map_or_else(
        || SharedString::new_static("Normal"),
        |spd| format!("{spd} kt").into(),
    ));
    rows.push(
        MenuRow::item(
            if spd_open { "Speed ▾" } else { "Speed ▸" },
            MenuTone::Normal,
            Some(MenuAction::ToggleSubmenu(InstructorSubmenu::Airborne(
                AirborneMenuSubmenu::Speed,
            ))),
        )
        .with_detail(spd_detail),
    );
    if spd_open {
        for offer in vec_offers.speed_presets {
            let AircraftAction::AssignSpeed(Some(spd_kt)) = offer.action else {
                continue;
            };
            rows.push(offer_row(format!("{spd_kt} kt"), MenuTone::Normal, offer).indented());
        }
        rows.push(
            offer_row(
                "Resume Normal",
                MenuTone::AccentCyan,
                vec_offers.resume_normal_speed,
            )
            .indented(),
        );
    }

    rows.push(offer_row(
        "Orbit L",
        MenuTone::Normal,
        vec_offers.orbit_left,
    ));
    rows.push(offer_row(
        "Orbit R",
        MenuTone::Normal,
        vec_offers.orbit_right,
    ));
}

fn push_pattern_join_rows(
    rows: &mut Vec<MenuRow<MenuAction>>,
    join: PatternJoinOffers,
    pattern_open: bool,
) {
    let runway = &join.selected_runway;
    let dir = join.selected_direction.short_label();
    rows.push(
        MenuRow::item(
            if pattern_open {
                "Join Pattern ▾"
            } else {
                "Join Pattern ▸"
            },
            MenuTone::AccentCyan,
            Some(MenuAction::ToggleSubmenu(InstructorSubmenu::Pattern)),
        )
        .with_detail(Some(format!("{runway} {dir}").into()))
        .with_section_break(!rows.is_empty()),
    );
    if !pattern_open {
        return;
    }
    for direct in join.direct_legs {
        let label = format!("→ {} ({runway} {dir})", pattern_leg_short_label(direct.leg));
        let mut row = offer_row(label, MenuTone::Normal, direct.offer).indented();
        if row.action.is_none() {
            row.detail = Some(SharedString::new_static("Dead side"));
        }
        rows.push(row);
    }
    rows.push(
        offer_row(
            format!("→ Overhead ({runway} {dir})"),
            MenuTone::Normal,
            join.overhead,
        )
        .indented(),
    );
    let via_code = pattern_leg_compact_code(join.via_leg);
    for (name, offer) in join.vfr_joins {
        rows.push(
            offer_row(
                format!("→ Via {name} ({via_code})"),
                MenuTone::AccentCyan,
                offer,
            )
            .with_detail(Some(SharedString::new_static("VFR")))
            .indented(),
        );
    }
}

fn operational_rows(
    interaction: &InstructorInteraction,
    ctx: &OpsContext<'_>,
    submenu: Option<InstructorSubmenu>,
) -> Vec<MenuRow<MenuAction>> {
    use GroundState::{
        Arrived, Cleared, DepReady, Flight, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
    };
    let physical = &ctx.aircraft.physical;
    let runway_offers = runway::offers(ctx);
    let mut rows = Vec::with_capacity(8);

    match physical.ground_state {
        New | Cleared | Pushback | Startup | Arrived | TaxiOut | TaxiIn => {
            push_ground_rows(&mut rows, ground::offers(physical), runway_offers.takeoff);
        }
        DepReady => {
            if let Some(takeoff) = runway_offers.takeoff {
                push_takeoff_rows(&mut rows, takeoff, true);
            } else if let Some(reject) = runway_offers.reject_takeoff {
                rows.push(offer_row("Reject Takeoff", MenuTone::AccentAmber, reject));
            } else if runway_offers.landing_roll {
                rows.push(MenuRow::item("Landing roll…", MenuTone::Muted, None));
            } else {
                rows.push(MenuRow::item(
                    "Taxi to TORA for takeoff",
                    MenuTone::Muted,
                    None,
                ));
            }
        }
        Flight => {
            let pattern_open = submenu == Some(InstructorSubmenu::Pattern);
            let airborne_submenu = match submenu {
                Some(InstructorSubmenu::Airborne(sub)) => Some(sub),
                _ => None,
            };
            if let Some(active) = pattern::active_offers(ctx) {
                push_active_pattern_rows(
                    &mut rows,
                    active,
                    runway_offers.landing,
                    runway_offers.go_around,
                    pattern_open,
                );
            } else {
                if let Some(vec_offers) = vectoring::offers(ctx.aircraft) {
                    push_vectoring_rows(&mut rows, ctx, vec_offers, airborne_submenu);
                }
                if let Some(landing) = runway_offers.landing {
                    push_landing_rows(&mut rows, landing);
                }
                if let Some(offer) = runway_offers.go_around {
                    rows.push(offer_row("Go Around", MenuTone::AccentAmber, offer));
                }
                if let Some(join) = pattern::join_offers(ctx, &interaction.pattern_join) {
                    push_pattern_join_rows(&mut rows, join, pattern_open);
                }
            }
        }
        Shutdown => {
            rows.push(MenuRow::item(
                "No ground actions available",
                MenuTone::Muted,
                None,
            ));
        }
    }
    rows
}

/// Builds instructor transfer context-menu rows appended below operational actions in a live
/// session.
#[must_use]
pub fn instructor_transfer_rows(
    ctx: &OpsContext<'_>,
    transfer_submenu_open: bool,
) -> Vec<MenuRow<MenuAction>> {
    let Some(offers) = transfer::offers(ctx) else {
        return Vec::new();
    };
    match offers {
        TransferOffers::Outbound {
            to_position,
            accept,
            reject,
        } => vec![
            offer_row(
                format!("Accept Transfer (→ {to_position})"),
                MenuTone::AccentGreen,
                accept,
            ),
            offer_row("Reject Transfer", MenuTone::Normal, reject),
        ],
        TransferOffers::Inbound {
            from_position,
            cancel,
        } => vec![offer_row(
            format!("Cancel Inbound Transfer (← {from_position})"),
            MenuTone::AccentAmber,
            cancel,
        )],
        TransferOffers::Initiate { neighbors } => match neighbors.as_slice() {
            [] => vec![MenuRow::item("Transfer as ▸", MenuTone::Muted, None)
                .with_detail(Some(SharedString::new_static("No online neighbors")))],
            [single] => vec![MenuRow::item(
                format!("Transfer as {single}"),
                MenuTone::AccentAmber,
                Some(MenuAction::Run(AircraftAction::InitiateInboundTransfer(
                    single.clone(),
                ))),
            )
            .with_detail(neighbor_frequency(ctx.atc_positions, single))],
            many => {
                let mut rows =
                    Vec::with_capacity(1 + usize::from(transfer_submenu_open) * many.len());
                rows.push(MenuRow::item(
                    if transfer_submenu_open {
                        "Transfer as ▾"
                    } else {
                        "Transfer as ▸"
                    },
                    MenuTone::AccentAmber,
                    Some(MenuAction::ToggleSubmenu(InstructorSubmenu::Transfer)),
                ));
                if transfer_submenu_open {
                    for neighbor in many {
                        rows.push(
                            MenuRow::item(
                                format!("← {neighbor}"),
                                MenuTone::Normal,
                                Some(MenuAction::Run(AircraftAction::InitiateInboundTransfer(
                                    neighbor.clone(),
                                ))),
                            )
                            .with_detail(neighbor_frequency(ctx.atc_positions, neighbor))
                            .indented(),
                        );
                    }
                }
                rows
            }
        },
    }
}

/// Projects the instructor right-click aircraft context menu from `interaction` and `ctx`.
#[must_use]
pub(crate) fn context_menu_props(
    interaction: &InstructorInteraction,
    ctx: &OpsContext<'_>,
    map: Bounds<Pixels>,
) -> Option<ContextMenuProps> {
    let menu = interaction.menu.as_ref()?;
    if interaction.selected_aircraft.as_ref() != Some(&ctx.aircraft.aircraft_id) {
        return None;
    }

    let mut rows = operational_rows(interaction, ctx, menu.submenu);
    let transfer_rows =
        instructor_transfer_rows(ctx, menu.submenu == Some(InstructorSubmenu::Transfer));
    let has_wide_rows = !transfer_rows.is_empty()
        || ctx.aircraft.physical.traffic_pattern.is_some()
        || rows.iter().any(|row| row.detail.is_some() || row.indented);
    for (index, row) in transfer_rows.into_iter().enumerate() {
        let needs_break = index == 0 && !rows.is_empty();
        rows.push(row.with_section_break(needs_break));
    }
    let has_flight_plan_break = !rows.is_empty();
    rows.push(
        MenuRow::item(
            "View Flight Plan",
            MenuTone::Normal,
            Some(MenuAction::ViewFlightPlan),
        )
        .with_section_break(has_flight_plan_break),
    );

    let width = if has_wide_rows {
        WIDE_MENU_WIDTH
    } else {
        MENU_WIDTH
    };
    let extra = if has_wide_rows { px(4.0) } else { px(3.0) };
    let header: SharedString = if let Some(pattern) = ctx.aircraft.physical.traffic_pattern.as_ref()
    {
        let leg = pattern_leg_compact_code(pattern.leg);
        if let Some(badge) = pattern_maneuver_badge(pattern.maneuver) {
            format!("{} · {leg} · {badge}", ctx.aircraft.callsign).into()
        } else {
            format!(
                "{} · {} {} · {leg}",
                ctx.aircraft.callsign,
                pattern.runway,
                pattern.direction.short_label()
            )
            .into()
        }
    } else {
        format!(
            "{} · {}",
            ctx.aircraft.callsign,
            ground_state_label(ctx.aircraft.physical.ground_state)
        )
        .into()
    };

    Some(ContextMenuProps {
        bounds: menu_bounds(menu.anchor, map, width, rows.len(), extra),
        header,
        rows,
    })
}

impl InstructorInteraction {
    fn can_toggle_submenu(&self, submenu: InstructorSubmenu, ctx: &OpsContext<'_>) -> bool {
        match submenu {
            InstructorSubmenu::Transfer => matches!(
                transfer::offers(ctx),
                Some(TransferOffers::Initiate { neighbors }) if neighbors.len() >= 2
            ),
            InstructorSubmenu::Pattern => {
                pattern::active_offers(ctx).is_some()
                    || pattern::join_offers(ctx, &self.pattern_join).is_some()
            }
            InstructorSubmenu::Airborne(_) => vectoring::is_vectorable(ctx.aircraft),
        }
    }

    pub(crate) fn choose_menu_action(
        &mut self,
        action: MenuAction,
        ctx: Option<&OpsContext<'_>>,
    ) -> ContextMenuOutcome {
        if self.menu.is_none() {
            return ContextMenuOutcome::Ignored;
        }
        let Some(ctx) =
            ctx.filter(|ctx| self.selected_aircraft.as_ref() == Some(&ctx.aircraft.aircraft_id))
        else {
            self.dismiss_menu();
            return ContextMenuOutcome::Dismissed;
        };

        if let MenuAction::ToggleSubmenu(submenu) = action {
            if self.can_toggle_submenu(submenu, ctx) {
                if let Some(menu) = self.menu.as_mut() {
                    menu.submenu = if menu.submenu == Some(submenu) {
                        None
                    } else {
                        Some(submenu)
                    };
                }
                return ContextMenuOutcome::SubmenuToggled;
            }
            if let Some(menu) = self.menu.as_mut() {
                menu.submenu = None;
            }
            return ContextMenuOutcome::Dismissed;
        }

        if matches!(action, MenuAction::StartVectorHeading) {
            return if self.start_vector(Some(ctx.aircraft), VectorTrigger::Manual) {
                ContextMenuOutcome::ModeChanged
            } else {
                self.dismiss_menu();
                ContextMenuOutcome::Dismissed
            };
        }

        self.dismiss_menu();

        match action {
            MenuAction::Run(aircraft_action) => {
                if let Some(command) = aircraft_action.command(ctx) {
                    self.mode = InteractionMode::Idle;
                    ContextMenuOutcome::DispatchCommand(command)
                } else {
                    ContextMenuOutcome::Dismissed
                }
            }
            MenuAction::Pushback { with_startup } => {
                if rules::start_pushback(&ctx.aircraft.physical).is_ok() {
                    self.mode = InteractionMode::pick_pushback(with_startup);
                    ContextMenuOutcome::ModeChanged
                } else {
                    ContextMenuOutcome::Dismissed
                }
            }
            MenuAction::PickRoute => {
                if rules::set_ground_route(&ctx.aircraft.physical).is_ok() {
                    self.mode = InteractionMode::PickRoute;
                    ContextMenuOutcome::ModeChanged
                } else {
                    ContextMenuOutcome::Dismissed
                }
            }
            MenuAction::PickLanding(option) => {
                if runway::can_pick_landing(&ctx.aircraft.physical, ctx.anchors) {
                    self.mode = InteractionMode::PickLanding { option };
                    ContextMenuOutcome::ModeChanged
                } else {
                    ContextMenuOutcome::Dismissed
                }
            }
            MenuAction::ViewFlightPlan => ContextMenuOutcome::OpenFlightPlan,
            MenuAction::ToggleSubmenu(_) | MenuAction::StartVectorHeading => {
                ContextMenuOutcome::Dismissed
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use atc_shared::{
        aircraft::{
            AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
            LandingOption, MovementMode, PendingTransfer, PhysicalAircraftState, RunwayClearance,
            StudentAircraftState, WakeTurbulenceCategory,
        },
        ids::{AircraftId, AtcCallsign},
        pattern::PatternDirection,
        protocol::TrainerCommand,
        session::AtcPosition,
        AnchorCapability, AnchorSpeedClass, GroundAnchorId, GroundState, PushbackPlan,
    };
    use gpui::{point, px, size, Bounds};

    use crate::{
        core::{
            instructor::{
                action::AircraftAction,
                context::OpsContext,
                menu::{
                    context_menu_props, instructor_transfer_rows, ContextMenuOutcome, MenuAction,
                },
                vectoring::{AirborneMenuSubmenu, VectorTrigger},
            },
            menu::{popover_offset, MenuTone},
            role::{InstructorInteraction, InstructorSubmenu, InteractionMode, OpenMenu},
        },
        sector::Anchor,
    };

    fn physical(ground_state: GroundState) -> PhysicalAircraftState {
        PhysicalAircraftState {
            movement_mode: MovementMode::Holding,
            ground_state,
            ..PhysicalAircraftState::parked_at(0.0, 0.0, 0.0)
        }
    }

    fn aircraft_with(phys: PhysicalAircraftState) -> AircraftState {
        AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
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
        }
    }

    fn assert_ground_rows(phys: &PhysicalAircraftState, expected: &[(&str, bool)]) {
        let aircraft = aircraft_with(phys.clone());
        let interaction = InstructorInteraction {
            selected_aircraft: Some(aircraft.aircraft_id.clone()),
            menu: Some(OpenMenu::new(point(px(100.), px(100.)))),
            ..Default::default()
        };
        let map = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let props =
            context_menu_props(&interaction, &OpsContext::new(&aircraft, &[]), map).unwrap();
        let actual: Vec<_> = props
            .rows
            .iter()
            .filter(|row| row.action != Some(MenuAction::ViewFlightPlan))
            .map(|row| (row.label.as_ref(), row.action.is_some()))
            .collect();
        assert_eq!(actual, expected, "{:?}", phys.ground_state);
    }

    #[test]
    fn pre_taxi_actions_follow_clearance_and_atomic_pushback() {
        use GroundState::{Cleared, New, Pushback};

        assert_ground_rows(&physical(New), &[("Clearance Received", true)]);
        assert_ground_rows(
            &physical(Cleared),
            &[
                ("Pushback…", true),
                ("Pushback & Startup…", true),
                ("Startup Approved", true),
            ],
        );
        let mut pushing = physical(Pushback);
        assert_ground_rows(&pushing, &[("Startup Approved", true)]);

        pushing.movement_mode = MovementMode::Pushback;
        pushing.ground_speed_kt = 3.0;
        assert_ground_rows(&pushing, &[("Pushback in progress…", false)]);
        pushing.ground_speed_kt = 0.0;
        pushing.active_pushback = Some(PushbackPlan {
            anchor_id: GroundAnchorId::new("PB-1"),
            facing_deg: 90,
            with_startup: false,
        });
        assert_ground_rows(&pushing, &[("Pushback in progress…", false)]);
    }

    #[test]
    fn startup_and_arrival_use_the_draft_route_for_move() {
        for state in [GroundState::Startup, GroundState::Arrived] {
            let mut phys = physical(state);
            phys.active_ground_route.push(GroundAnchorId::new("A1"));
            assert_ground_rows(
                &phys,
                &[
                    ("Select Taxi Route", true),
                    ("Move", false),
                    ("Stop", false),
                ],
            );
            phys.draft_ground_route.push(GroundAnchorId::new("A2"));
            assert_ground_rows(
                &phys,
                &[("Select Taxi Route", true), ("Move", true), ("Stop", false)],
            );
            if state == GroundState::Arrived {
                phys.movement_mode = MovementMode::Vacating;
                assert_ground_rows(
                    &phys,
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
            let mut phys = physical(state);
            phys.draft_ground_route.push(GroundAnchorId::new("A0"));
            assert_ground_rows(
                &phys,
                &[
                    ("Edit Taxi Route", true),
                    ("Move", false),
                    ("Stop", false),
                    (terminal_action, true),
                ],
            );
            phys.active_ground_route.push(GroundAnchorId::new("A1"));
            let stopped = [
                ("Edit Taxi Route", true),
                ("Move", true),
                ("Stop", false),
                (terminal_action, true),
            ];
            assert_ground_rows(&phys, &stopped);

            phys.movement_mode = MovementMode::Taxiing;
            assert_ground_rows(
                &phys,
                &[("Edit Taxi Route", true), ("Move", false), ("Stop", true)],
            );

            phys.movement_mode = MovementMode::Holding;
            phys.auto_stopped_for_occupancy = true;
            assert_ground_rows(&phys, &stopped);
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
        let del = AtcCallsign::new("UKBB_DEL");
        let twr = AtcCallsign::new("UKBB_1_TWR");
        let map = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(700.)));

        let free = aircraft_with(physical(GroundState::New));
        let empty_ctx = OpsContext {
            in_session: true,
            atc_positions: &catalog,
            ..OpsContext::new(&free, &[])
        };
        let empty = instructor_transfer_rows(&empty_ctx, false);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].action, None);
        assert_eq!(
            empty[0].detail.as_ref().map(AsRef::as_ref),
            Some("No online neighbors")
        );

        let single_neighbors = [del.clone()];
        let single_ctx = OpsContext {
            in_session: true,
            emulated_neighbors: &single_neighbors,
            atc_positions: &catalog,
            ..OpsContext::new(&free, &[])
        };
        let single = instructor_transfer_rows(&single_ctx, false);
        assert_eq!(single.len(), 1);
        assert_eq!(
            single[0].action,
            Some(MenuAction::Run(AircraftAction::InitiateInboundTransfer(
                del.clone()
            )))
        );

        let multi_neighbors = [del.clone(), twr.clone()];
        let multi_ctx = OpsContext {
            in_session: true,
            emulated_neighbors: &multi_neighbors,
            atc_positions: &catalog,
            ..OpsContext::new(&free, &[])
        };
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(free.aircraft_id.clone()),
            menu: Some(OpenMenu::new(point(px(120.), px(120.)))),
            ..Default::default()
        };
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::ToggleSubmenu(InstructorSubmenu::Transfer),
                Some(&multi_ctx),
            ),
            ContextMenuOutcome::SubmenuToggled
        ));
        let expanded = context_menu_props(&interaction, &multi_ctx, map).unwrap();
        assert!(expanded.rows.iter().any(|row| {
            row.indented
                && row.action
                    == Some(MenuAction::Run(AircraftAction::InitiateInboundTransfer(
                        twr.clone(),
                    )))
        }));
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::Run(AircraftAction::InitiateInboundTransfer(twr.clone())),
                Some(&multi_ctx),
            ),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::InitiateInboundTransfer {
                from_position,
                ..
            }) if from_position == twr
        ));

        let mut outbound = free;
        outbound.student.label_control = LabelControlState::Assumed;
        outbound.student.pending_transfer = Some(PendingTransfer::Outbound {
            to_position: twr.clone(),
        });
        let out_ctx = OpsContext {
            in_session: true,
            emulated_neighbors: &multi_neighbors,
            atc_positions: &catalog,
            ..OpsContext::new(&outbound, &[])
        };
        interaction.open_menu(point(px(120.), px(120.)));
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::Run(AircraftAction::AcceptOutboundTransfer),
                Some(&out_ctx),
            ),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::AcceptOutboundTransfer { .. })
        ));
    }

    #[test]
    fn tower_context_menu_gates_takeoff_to_tora_or_stop_and_go_and_landing_to_tdz() {
        const TORA: (f64, f64) = (50.326_466_111_1, 30.903_933_333_3);
        const TDZ: (f64, f64) = (50.328_552_152_8, 30.904_116_805_6);
        let anchors = vec![
            Anchor {
                ground: atc_shared::GroundAnchor {
                    id: "RWY-36R-TORA".into(),
                    lat_deg: TORA.0,
                    lon_deg: TORA.1,
                    speed_class: AnchorSpeedClass::Main,
                    capabilities: vec![AnchorCapability::Taxi, AnchorCapability::Tora],
                },
                position: [0.0, 0.0],
            },
            Anchor {
                ground: atc_shared::GroundAnchor {
                    id: "RWY-36R-TDZ".into(),
                    lat_deg: TDZ.0,
                    lon_deg: TDZ.1,
                    speed_class: AnchorSpeedClass::Main,
                    capabilities: vec![AnchorCapability::Tdz],
                },
                position: [0.0, 0.0],
            },
        ];
        let map = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(700.)));

        let mut at_tora = aircraft_with(PhysicalAircraftState {
            movement_mode: MovementMode::Holding,
            ground_state: GroundState::DepReady,
            ..PhysicalAircraftState::parked_at(TORA.0, TORA.1, 360.0)
        });
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(at_tora.aircraft_id.clone()),
            menu: Some(OpenMenu::new(point(px(120.), px(120.)))),
            ..Default::default()
        };
        let tora_ctx = OpsContext {
            in_session: true,
            ..OpsContext::new(&at_tora, &anchors)
        };
        let props = context_menu_props(&interaction, &tora_ctx, map).unwrap();
        assert!(props
            .rows
            .iter()
            .any(|row| row.action == Some(MenuAction::Run(AircraftAction::Takeoff))));
        assert!(matches!(
            interaction
                .choose_menu_action(MenuAction::Run(AircraftAction::Takeoff), Some(&tora_ctx)),
            ContextMenuOutcome::DispatchCommand(TrainerCommand::Takeoff { .. })
        ));

        at_tora.physical.ground_state = GroundState::Flight;
        at_tora.physical.movement_mode = MovementMode::Airborne;
        at_tora.physical.runway_clearance = Some(RunwayClearance::Landing {
            runway: "36R".into(),
            option: LandingOption::FullStop,
        });
        let air_ctx = OpsContext {
            in_session: true,
            ..OpsContext::new(&at_tora, &anchors)
        };
        interaction.open_menu(point(px(120.), px(120.)));
        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::PickLanding(LandingOption::TouchAndGo),
                Some(&air_ctx)
            ),
            ContextMenuOutcome::ModeChanged
        ));
        assert_eq!(
            interaction.mode,
            InteractionMode::PickLanding {
                option: LandingOption::TouchAndGo
            }
        );
    }

    #[test]
    fn airborne_context_menu_starts_with_vector_heading_and_offers_orbits() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(700.)));
        let mut phys = physical(GroundState::Flight);
        phys.movement_mode = MovementMode::Airborne;
        phys.altitude_ft = 2_500.0;
        phys.ground_speed_kt = 180.0;
        let ifr = aircraft_with(phys);

        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(ifr.aircraft_id.clone()),
            menu: Some(OpenMenu::new(point(px(140.), px(140.)))),
            ..Default::default()
        };
        let ctx = OpsContext::new(&ifr, &[]);
        let props = context_menu_props(&interaction, &ctx, map).unwrap();
        assert_eq!(props.rows[0].label.as_ref(), "Vector Heading…");
        assert_eq!(
            props.rows[0].detail.as_ref().map(AsRef::as_ref),
            Some("Ctrl")
        );
        assert_eq!(props.rows[0].tone, MenuTone::AccentOrange);
        assert_eq!(props.rows[0].action, Some(MenuAction::StartVectorHeading));
        assert!(props.rows.iter().any(|r| {
            r.action
                == Some(MenuAction::ToggleSubmenu(InstructorSubmenu::Airborne(
                    AirborneMenuSubmenu::Altitude,
                )))
        }));
        assert!(props.rows.iter().any(|r| {
            r.action
                == Some(MenuAction::ToggleSubmenu(InstructorSubmenu::Airborne(
                    AirborneMenuSubmenu::Speed,
                )))
        }));
        // D1 parity: airborne menu also offers Orbit L and Orbit R outside a pattern.
        assert!(props.rows.iter().any(|r| {
            r.action
                == Some(MenuAction::Run(AircraftAction::OrbitPattern(
                    PatternDirection::Left,
                )))
        }));
        assert!(props.rows.iter().any(|r| {
            r.action
                == Some(MenuAction::Run(AircraftAction::OrbitPattern(
                    PatternDirection::Right,
                )))
        }));

        assert!(matches!(
            interaction.choose_menu_action(
                MenuAction::ToggleSubmenu(InstructorSubmenu::Airborne(
                    AirborneMenuSubmenu::Altitude,
                )),
                Some(&ctx),
            ),
            ContextMenuOutcome::SubmenuToggled
        ));
        let expanded = context_menu_props(&interaction, &ctx, map).unwrap();
        assert!(expanded.rows.iter().any(|r| {
            r.indented && r.action == Some(MenuAction::Run(AircraftAction::AssignAltitude(3_000)))
        }));

        assert!(matches!(
            interaction.choose_menu_action(MenuAction::StartVectorHeading, Some(&ctx)),
            ContextMenuOutcome::ModeChanged
        ));
        assert_eq!(
            interaction.mode,
            InteractionMode::VectorHeading {
                trigger: VectorTrigger::Manual
            }
        );

        let mut vfr = ifr;
        vfr.flight_plan.flight_rules = FlightRuleType::Vfr;
        interaction.mode = InteractionMode::Idle;
        interaction.open_menu(point(px(140.), px(140.)));
        let vfr_props = context_menu_props(&interaction, &OpsContext::new(&vfr, &[]), map).unwrap();
        assert_eq!(
            vfr_props.rows[0].action,
            Some(MenuAction::StartVectorHeading)
        );
    }
}
