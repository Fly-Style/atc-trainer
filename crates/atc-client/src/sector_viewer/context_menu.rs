use atc_shared::{
    aircraft::{AircraftState, MovementMode, PhysicalAircraftState},
    ids::AircraftId,
    protocol::TrainerCommand,
    GroundState,
};
use gpui::{
    div, point, prelude::*, px, rgb, size, Bounds, Context, MouseDownEvent, Pixels, Point, Size,
    Window,
};

use super::{traffic::AircraftHit, InteractionMode, SectorViewer, BORDER, MUTED, PANEL, SELECTED};

const MENU_WIDTH: Pixels = px(202.0);
const HEADER_HEIGHT: Pixels = px(28.0);
const ROW_HEIGHT: Pixels = px(28.0);
const CURSOR_GAP: Pixels = px(8.0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    ClearanceReceived,
    Pushback { with_startup: bool },
    ApproveStartup,
    PickRoute,
    Move,
    Stop,
    MarkDepReady,
    Shutdown,
}

#[derive(Clone, Copy)]
struct MenuRow {
    label: &'static str,
    action: Option<MenuAction>,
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

fn menu_rows(physical: &PhysicalAircraftState) -> impl Iterator<Item = MenuRow> + Clone {
    use GroundState::{
        Arrived, Cleared, DepReady, Flight, New, Pushback, Shutdown, Startup, TaxiIn, TaxiOut,
    };
    let action = |label, action| Some(MenuRow::action(label, action, true));
    let approve_startup = || action("Startup Approved", MenuAction::ApproveStartup);
    let rows = match physical.ground_state {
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
    };
    rows.into_iter().flatten()
}

#[must_use]
pub(super) fn popover_offset(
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

impl SectorViewer {
    fn menu_aircraft(&self, id: &AircraftId) -> Option<&AircraftState> {
        let aircraft = if let Some(session) = &self.session {
            &session.state.aircraft
        } else {
            &self.scenario.as_ref()?.aircraft
        };
        aircraft.iter().find(|aircraft| &aircraft.aircraft_id == id)
    }

    pub(super) fn open_aircraft_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.student.is_some() {
            return;
        }
        if self.interaction.cancel_pushback() {
            cx.notify();
        }
        let id = match self.traffic_layout.borrow().hit_test(event.position) {
            Some(AircraftHit::Label(label)) => label.aircraft_id.clone(),
            Some(AircraftHit::Silhouette(id)) => id.clone(),
            None => return,
        };
        if self.menu_aircraft(&id).is_none() {
            return;
        }
        self.focus.focus(window);
        self.cancel_map_press();
        self.select_aircraft(Some(id), cx);
        self.interaction.menu_anchor = Some(event.position);
        cx.notify();
    }

    pub(super) fn dismiss_aircraft_menu(&mut self, cx: &mut Context<Self>) -> bool {
        if self.interaction.menu_anchor.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    fn choose_aircraft_menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        if !self.dismiss_aircraft_menu(cx) || self.student.is_some() {
            return;
        }
        let Some(aircraft) = self
            .interaction
            .selected_aircraft
            .as_ref()
            .and_then(|id| self.menu_aircraft(id))
        else {
            return;
        };
        // A WebSocket update can change which actions are valid while the menu is open.
        if !menu_rows(&aircraft.physical).any(|row| row.action == Some(action)) {
            return;
        }
        let aircraft_id = aircraft.aircraft_id.clone();
        let command = match action {
            MenuAction::Pushback { with_startup } => {
                self.interaction.mode = InteractionMode::pick_pushback(with_startup);
                return;
            }
            MenuAction::PickRoute => {
                self.interaction.mode = InteractionMode::PickRoute;
                return;
            }
            MenuAction::ClearanceReceived => TrainerCommand::MarkClearanceReceived { aircraft_id },
            MenuAction::ApproveStartup => TrainerCommand::ApproveStartup { aircraft_id },
            MenuAction::Move => TrainerCommand::MoveGroundAircraft { aircraft_id },
            MenuAction::Stop => TrainerCommand::StopGroundAircraft { aircraft_id },
            MenuAction::MarkDepReady => TrainerCommand::MarkDepReady { aircraft_id },
            MenuAction::Shutdown => TrainerCommand::MarkShutdown { aircraft_id },
        };
        self.interaction.mode = InteractionMode::Idle;
        self.send_trainer_command(command, cx);
    }

    pub(super) fn render_aircraft_menu(
        &self,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if self.student.is_some() {
            return None;
        }
        let cursor = self.interaction.menu_anchor?;
        let aircraft = self.menu_aircraft(self.interaction.selected_aircraft.as_ref()?)?;
        let rows = menu_rows(&aircraft.physical);
        let map = self.canvas_bounds.get();
        let menu_size = size(
            MENU_WIDTH.min(map.size.width),
            (HEADER_HEIGHT + ROW_HEIGHT * rows.clone().count() as f32 + px(2.0))
                .min(map.size.height),
        );
        let offset = popover_offset(cursor, map, menu_size);
        Some(
            div()
                .id("aircraft-context-menu")
                .absolute()
                .top(offset.y)
                .left(offset.x)
                .w(menu_size.width)
                .max_h(menu_size.height)
                .occlude()
                .overflow_hidden()
                .overflow_y_scroll()
                .rounded_sm()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .on_mouse_down_out(cx.listener(|viewer, _, _, cx| {
                    viewer.dismiss_aircraft_menu(cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(HEADER_HEIGHT)
                        .flex_shrink_0()
                        .px_3()
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(div().truncate().child(format!(
                            "{} · {}",
                            aircraft.callsign,
                            ground_state_label(aircraft.physical.ground_state)
                        ))),
                )
                .children(rows.map(|row| {
                    div()
                        .id(row.label)
                        .flex()
                        .items_center()
                        .h(ROW_HEIGHT)
                        .flex_shrink_0()
                        .px_3()
                        .text_sm()
                        .child(div().truncate().child(row.label))
                        .when(row.action.is_none(), |row| row.text_color(rgb(MUTED)))
                        .when_some(row.action, |row, action| {
                            row.cursor_pointer()
                                .hover(|style| style.bg(rgb(SELECTED)))
                                .on_click(cx.listener(move |viewer, _, _, cx| {
                                    viewer.choose_aircraft_menu_action(action, cx);
                                }))
                        })
                })),
        )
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
            auto_stopped_for_occupancy: false,
        }
    }

    fn assert_rows(physical: &PhysicalAircraftState, expected: &[(&str, bool)]) {
        let actual: Vec<_> = menu_rows(physical)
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
