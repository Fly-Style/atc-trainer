use super::role::{InstructorInteraction, InteractionMode};
use atc_shared::{
    aircraft::{AircraftState, MovementMode, PhysicalAircraftState},
    protocol::TrainerCommand,
    GroundState,
};
use gpui::{point, px, size, Bounds, Pixels, Point, SharedString, Size};

const MENU_WIDTH: Pixels = px(202.0);
pub(crate) const HEADER_HEIGHT: Pixels = px(28.0);
pub(crate) const ROW_HEIGHT: Pixels = px(28.0);
const CURSOR_GAP: Pixels = px(8.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    ClearanceReceived,
    Pushback { with_startup: bool },
    ApproveStartup,
    PickRoute,
    Move,
    Stop,
    MarkDepReady,
    Shutdown,
}

#[derive(Debug, Clone, Copy)]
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
        Pushback if physical.active_pushback.is_none() && physical.ground_speed_kt == 0.0 => {
            [approve_startup(), None, None, None]
        }
        Pushback => [
            Some(MenuRow::status("Pushback in progress…")),
            None,
            None,
            None,
        ],
        Startup | Arrived | TaxiOut | TaxiIn => {
            let starting = matches!(physical.ground_state, Startup | Arrived);
            let has_route = if starting {
                !physical.draft_ground_route.is_empty()
            } else {
                !physical.active_ground_route.is_empty()
            };
            let taxiing = physical.movement_mode == MovementMode::Taxiing;
            let stationary = physical.ground_speed_kt == 0.0 && !taxiing;
            let can_finish_taxi = stationary
                && matches!(
                    physical.movement_mode,
                    MovementMode::Parked | MovementMode::Holding
                );
            let route_label = if starting {
                "Select Taxi Route"
            } else {
                "Edit Taxi Route"
            };
            let terminal_action = match physical.ground_state {
                TaxiOut if can_finish_taxi => action("Mark Dep Ready", MenuAction::MarkDepReady),
                TaxiIn if can_finish_taxi => action("Shutdown", MenuAction::Shutdown),
                _ => None,
            };
            [
                action(route_label, MenuAction::PickRoute),
                Some(MenuRow::action(
                    "Move",
                    MenuAction::Move,
                    has_route && stationary,
                )),
                Some(MenuRow::action(
                    "Stop",
                    MenuAction::Stop,
                    !starting && taxiing,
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

const fn ground_state_label(state: GroundState) -> &'static str {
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

#[derive(Debug)]
pub(crate) struct ContextMenuProps {
    pub bounds: Bounds<Pixels>,
    pub header: SharedString,
    pub rows: [Option<MenuRow>; 4],
}

pub(crate) fn context_menu_props(
    interaction: &InstructorInteraction,
    aircraft: &AircraftState,
    map: Bounds<Pixels>,
) -> Option<ContextMenuProps> {
    let cursor = interaction.menu_anchor?;
    if interaction.selected_aircraft.as_ref() != Some(&aircraft.aircraft_id) {
        return None;
    }
    let rows = menu_rows(&aircraft.physical);
    let count: f32 = rows.iter().flatten().map(|_| 1.0).sum();
    let dimensions = size(
        MENU_WIDTH.min(map.size.width),
        (HEADER_HEIGHT + ROW_HEIGHT * count + px(2.0)).min(map.size.height),
    );
    Some(ContextMenuProps {
        bounds: Bounds::new(popover_offset(cursor, map, dimensions), dimensions),
        header: format!(
            "{} · {}",
            aircraft.callsign,
            ground_state_label(aircraft.physical.ground_state)
        )
        .into(),
        rows,
    })
}

#[derive(Debug)]
pub enum ContextMenuOutcome {
    Ignored,
    Dismissed,
    ModeChanged,
    DispatchCommand(TrainerCommand),
}

impl InstructorInteraction {
    pub(crate) fn choose_menu_action(
        &mut self,
        action: MenuAction,
        aircraft: Option<&AircraftState>,
    ) -> ContextMenuOutcome {
        if self.menu_anchor.take().is_none() {
            return ContextMenuOutcome::Ignored;
        }
        let Some(aircraft) = aircraft
            .filter(|aircraft| self.selected_aircraft.as_ref() == Some(&aircraft.aircraft_id))
        else {
            return ContextMenuOutcome::Dismissed;
        };
        if !menu_rows(&aircraft.physical)
            .into_iter()
            .flatten()
            .any(|row| row.action == Some(action))
        {
            return ContextMenuOutcome::Dismissed;
        }
        let aircraft_id = aircraft.aircraft_id.clone();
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
}
