use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use atc_shared::{aircraft::TurnDirection, ids::AircraftId};
use gpui::{
    div, prelude::*, rgb, Bounds, Context, Entity, FocusHandle, KeyDownEvent,
    ModifiersChangedEvent, MouseButton, Pixels, Point, ScrollHandle, Subscription, Task, Window,
};

use crate::{
    core::{
        instructor::pushback::OutsideClickButton,
        map::{
            anchors::{visible_anchors, AnchorFilter},
            traffic::{self, AircraftHit, LabelDrag, LabelInteractionOutcome, TrafficLayout},
        },
        view_model::WorkspaceViewModel,
        workspace::{KeyCommand, WorkspaceConfig, WorkspaceIntent, WorkspaceState},
    },
    transport::session::host_address,
    ui::{
        self,
        text_input::TextInput,
        theme::{MAP, TEXT},
        JoinFormInputs, UiDispatcher, UiEvent, WorkspaceWidgets,
    },
};

use super::{effects::WsHandle, CloseWindow, FitAirport, NextAirport, OpenSector, PreviousAirport};

struct MapPress {
    start: Point<Pixels>,
    last_pan: Option<Point<Pixels>>,
    aircraft: Option<AircraftId>,
}

pub(super) struct WorkspaceController {
    pub(super) state: WorkspaceState,
    pub(super) focus: FocusHandle,
    pub(super) airport_scroll: ScrollHandle,
    pub(super) join_inputs: Option<JoinFormInputs>,
    pub(super) list_cell_input: Option<Entity<TextInput>>,
    pub(super) atc_filter_input: Option<(Entity<TextInput>, Subscription)>,
    pub(super) airborne_input: Option<Entity<TextInput>>,
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) traffic_layout: Rc<RefCell<TrafficLayout>>,
    map_press: Option<MapPress>,
    label_drag: Option<LabelDrag>,
    pub(super) ws_handle: Option<WsHandle>,
    pub(super) ws_task: Option<Task<()>>,
    pub(super) http_runtime: Result<tokio::runtime::Handle, String>,
}

impl WorkspaceController {
    pub(super) fn new(
        config: WorkspaceConfig,
        http_runtime: Result<tokio::runtime::Handle, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        Self {
            state: WorkspaceState::new(config),
            focus,
            airport_scroll: ScrollHandle::new(),
            join_inputs: None,
            list_cell_input: None,
            atc_filter_input: None,
            airborne_input: None,
            canvas_bounds: Rc::default(),
            traffic_layout: Rc::default(),
            map_press: None,
            label_drag: None,
            ws_handle: None,
            ws_task: None,
            http_runtime,
        }
    }

    pub(super) fn dispatch(
        &mut self,
        intent: WorkspaceIntent,
        mut window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let transition = self.state.apply(intent);
        if transition.stop_propagation {
            cx.stop_propagation();
        }
        for effect in transition.effects {
            self.execute_effect(effect, window.as_deref_mut(), cx);
        }
        if transition.changed {
            cx.notify();
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Legacy UI event bridge; scheduled for split in post-Phase 5 cleanup (#148)."
    )]
    fn handle_ui_event(&mut self, event: UiEvent, window: &mut Window, cx: &mut Context<Self>) {
        use WorkspaceIntent as Intent;
        let map = self.canvas_bounds.get();
        let intent = match event {
            UiEvent::OpenSector => Intent::OpenSectorRequested,
            UiEvent::LoadScenario => Intent::LoadScenarioRequested,
            UiEvent::ClearScenario => Intent::ClearScenario,
            UiEvent::FitAirport => Intent::FitAirport(map),
            UiEvent::SelectAirport(index) => Intent::SelectAirport(index),
            UiEvent::HostSession => Intent::HostSessionRequested,
            UiEvent::ShowJoinForm => Intent::ShowJoinForm,
            UiEvent::CloseJoinForm => Intent::CloseJoinForm,
            UiEvent::SelectLoginPosition(callsign) => Intent::SelectLoginPosition(callsign),
            UiEvent::ConfirmPositionLogin => Intent::ConfirmPositionLogin,
            UiEvent::CopyAddress => Intent::CopyHostAddress,
            UiEvent::CopyInvitation => Intent::CopyHostJoinString,
            UiEvent::CancelPushback => Intent::CancelPushback,
            UiEvent::CancelLanding => Intent::CancelLanding,
            UiEvent::CancelVectoring => Intent::CancelVectoring,
            UiEvent::SubmitAirborneInput => {
                self.submit_airborne_input(Some(window), cx);
                return;
            }
            UiEvent::ToggleRoutePicking => Intent::ToggleRoutePicking,
            UiEvent::UndoRouteAnchor => Intent::UndoRouteAnchor,
            UiEvent::ClearRoute => Intent::ClearRoute,
            UiEvent::CloseControlPanel => Intent::SelectAircraft(None),
            UiEvent::ControlPanelAction(action) => {
                if self.state.has_vectorable_selection() {
                    self.dispatch(
                        WorkspaceIntent::UpdateVectorCursor {
                            cursor: Some(window.mouse_position()),
                        },
                        Some(window),
                        cx,
                    );
                }
                Intent::ControlPanelAction(action)
            }
            UiEvent::ToggleAtcNeighbors => Intent::ToggleAtcNeighbors,
            UiEvent::DismissAtcNeighbors => Intent::DismissAtcNeighbors,
            UiEvent::ToggleEmulatedNeighbor(callsign) => Intent::ToggleEmulatedNeighbor(callsign),
            UiEvent::ToggleTransfersHud => Intent::ToggleTransfersHud,
            UiEvent::CloseTransfersHud => Intent::CloseTransfersHud,
            UiEvent::TransferHudAction {
                aircraft_id,
                action,
            } => Intent::TransferHudAction {
                aircraft_id,
                action,
            },
            UiEvent::ToggleRunwayPicker => Intent::ToggleRunwayPicker,
            UiEvent::DismissRunwayPicker => Intent::DismissRunwayPicker,
            UiEvent::ToggleActiveRunway { runway, kind } => {
                Intent::ToggleActiveRunway { runway, kind }
            }
            UiEvent::ToggleTrafficList(kind) => Intent::ToggleTrafficList(kind),
            UiEvent::CloseTrafficList(kind) => Intent::CloseTrafficList(kind),
            UiEvent::ToggleTrafficListCollapsed(kind) => Intent::ToggleTrafficListCollapsed(kind),
            UiEvent::ToggleFlightPlan => Intent::ToggleFlightPlan,
            UiEvent::ToggleAirspaceMenu => Intent::ToggleAirspaceMenu,
            UiEvent::DismissAirspaceMenu => Intent::DismissAirspaceMenu,
            UiEvent::ToggleAirspaceLayer(layer) => Intent::ToggleAirspaceLayer(layer),
            UiEvent::OpenFlightPlan => Intent::OpenFlightPlan,
            UiEvent::CloseFlightPlan => Intent::CloseFlightPlan,
            UiEvent::SetTrafficListFilter { kind, filter } => {
                Intent::SetTrafficListFilter { kind, filter }
            }
            UiEvent::SelectListRow(aircraft_id) => Intent::SelectAircraft(Some(aircraft_id)),
            UiEvent::RightClickListRow {
                aircraft_id,
                position,
            } => Intent::OpenAircraftMenu {
                aircraft_id: Some(aircraft_id),
                anchor: position,
            },
            UiEvent::OpenListCellEditor {
                list,
                aircraft_id,
                cell,
            } => Intent::OpenListCellEditor {
                list,
                aircraft_id,
                cell,
            },
            UiEvent::DismissListCellEditor => Intent::DismissListCellEditor,
            UiEvent::ChooseListCellOption(value) => Intent::ChooseListCellOption(value),
            UiEvent::ChooseListStatusOption(status) => Intent::ChooseListStatusOption(status),
            UiEvent::SubmitListCellInput => {
                self.submit_list_cell_input(Some(window), cx);
                return;
            }
            UiEvent::ClearListCellValue => Intent::ClearListCellValue,
            UiEvent::DismissAircraftMenu => Intent::DismissAircraftMenu,
            UiEvent::ChooseAircraftMenuAction(action) => {
                if self.state.has_vectorable_selection() {
                    self.dispatch(
                        WorkspaceIntent::UpdateVectorCursor {
                            cursor: Some(window.mouse_position()),
                        },
                        Some(window),
                        cx,
                    );
                }
                Intent::ChooseAircraftMenuAction(action)
            }
            UiEvent::ChooseStudentMenuAction(action) => Intent::ChooseStudentMenuAction(action),
            UiEvent::ChoosePushbackHeading {
                target_index,
                heading,
            } => Intent::ChoosePushbackHeading {
                target_index,
                heading,
            },
            UiEvent::PushbackPopoverOutsideClick { position, button } => {
                let button = match button {
                    MouseButton::Left => OutsideClickButton::Left,
                    MouseButton::Right => OutsideClickButton::Right,
                    _ => OutsideClickButton::Other,
                };
                Intent::PushbackPopoverOutsideClick {
                    in_map: map.contains(&position),
                    button,
                    hit_pushback_anchor: (button == OutsideClickButton::Left)
                        .then(|| self.state.pushback_anchor_at(position, map))
                        .flatten(),
                }
            }
            UiEvent::SubmitJoin => {
                self.submit_join_inputs(Some(window), cx);
                return;
            }
            UiEvent::MapMouseDown {
                position,
                button: MouseButton::Right,
                control_pressed,
            } => {
                // On macOS, AppKit converts Ctrl+Left-click into MouseButton::Right (and may clear
                // modifiers.control on the synthesized event). Whenever Ctrl-hold vectoring is
                // active or Ctrl is held, commit the heading vector instead of cancelling/opening menu.
                let commit_vector = self.state.is_ctrl_hold_vectoring()
                    || ((control_pressed || window.modifiers().control)
                        && (self.state.is_vectoring() || self.state.has_vectorable_selection()));
                if commit_vector {
                    if !self.state.is_vectoring() {
                        self.dispatch(
                            WorkspaceIntent::ControlKeyChanged {
                                pressed: true,
                                cursor: Some(position),
                            },
                            Some(window),
                            cx,
                        );
                    }
                    self.dispatch(
                        WorkspaceIntent::ClickVectorMap {
                            cursor: position,
                            map_bounds: map,
                        },
                        Some(window),
                        cx,
                    );
                    return;
                }
                let aircraft_id =
                    self.traffic_layout
                        .borrow()
                        .hit_test(position)
                        .map(|hit| match hit {
                            AircraftHit::Label(label) => label.aircraft_id.clone(),
                            AircraftHit::Silhouette(id) => id.clone(),
                        });
                Intent::OpenAircraftMenu {
                    aircraft_id,
                    anchor: position,
                }
            }
            UiEvent::MapMouseDown {
                position,
                control_pressed,
                ..
            } => {
                self.mouse_down_left(position, control_pressed, window, cx);
                return;
            }
            UiEvent::MapMouseMove {
                position,
                dragging,
                control_pressed,
            } => {
                self.mouse_move(position, dragging, control_pressed, window, cx);
                return;
            }
            UiEvent::MapMouseUp { position } => {
                self.mouse_up_left(position, cx);
                return;
            }
            UiEvent::MapMouseUpOut => {
                self.cancel_map_press();
                return;
            }
            UiEvent::MapHoverChanged { hovered } => {
                if !hovered {
                    self.traffic_layout.borrow_mut().update_hover(None);
                    // Only clear the vector cursor when the pointer actually leaves the map bounds,
                    // not when hovering an occluded child overlay (context menu / control panel).
                    if !map.contains(&window.mouse_position())
                        && (self.state.is_vectoring() || self.state.has_vectorable_selection())
                    {
                        self.dispatch(
                            WorkspaceIntent::UpdateVectorCursor { cursor: None },
                            Some(window),
                            cx,
                        );
                        return;
                    }
                }
                cx.notify();
                return;
            }
            UiEvent::MapScrollWheel { position, delta_y } => {
                if self.state.airport_bounds.is_none() {
                    return;
                }
                let cursor = position - map.origin;
                cx.stop_propagation();
                Intent::ZoomCamera {
                    factor: (delta_y * 0.005).exp(),
                    cursor: [cursor.x.into(), cursor.y.into()],
                    map_bounds: map,
                }
            }
        };
        self.dispatch(intent, Some(window), cx);
    }

    pub(super) fn submit_airborne_input(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = &self.airborne_input else {
            return;
        };
        let value = input.read(cx).value().to_owned();
        self.dispatch(WorkspaceIntent::SubmitAirborneInput(value), window, cx);
    }

    pub(super) fn submit_list_cell_input(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = &self.list_cell_input else {
            return;
        };
        let value = input.read(cx).value().to_owned();
        self.dispatch(WorkspaceIntent::SubmitListCellInput(value), window, cx);
    }

    pub(super) fn submit_join_inputs(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(inputs) = &self.join_inputs else {
            return;
        };
        let intent = WorkspaceIntent::SubmitJoin {
            address_result: host_address(inputs.address.read(cx).value()),
            raw_invitation: inputs.invitation.read(cx).value().to_owned(),
        };
        self.dispatch(intent, window, cx);
    }

    fn picking_pushback(&self) -> bool {
        self.state
            .role()
            .instructor()
            .is_some_and(|role| role.interaction.pushback_selection().is_some())
    }

    fn picking_landing(&self) -> bool {
        self.state
            .role()
            .instructor()
            .is_some_and(|role| role.interaction.picking_landing())
    }

    fn picking_route(&self) -> bool {
        self.state
            .role()
            .instructor()
            .is_some_and(|role| role.interaction.picking_route())
    }

    fn mouse_down_left(
        &mut self,
        position: Point<Pixels>,
        control_pressed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window);
        self.cancel_map_press();
        if control_pressed && !self.state.is_vectoring() && self.state.has_vectorable_selection() {
            self.dispatch(
                WorkspaceIntent::ControlKeyChanged {
                    pressed: true,
                    cursor: Some(position),
                },
                Some(window),
                cx,
            );
        }
        if self.state.is_vectoring() {
            self.dispatch(
                WorkspaceIntent::ClickVectorMap {
                    cursor: position,
                    map_bounds: self.canvas_bounds.get(),
                },
                Some(window),
                cx,
            );
            return;
        }
        let on_route_anchor = self.picking_route()
            && self
                .state
                .route_anchor_at(position, self.canvas_bounds.get(), AnchorFilter::All)
                .is_some();
        if self.picking_pushback() || self.picking_landing() || on_route_anchor {
            self.map_press = Some(MapPress {
                start: position,
                last_pan: None,
                aircraft: None,
            });
            return;
        }
        let layout = self.traffic_layout.borrow();
        match layout.hit_test(position) {
            Some(AircraftHit::Label(label)) => {
                let offset = label.bounds.origin - label.aircraft_center;
                self.label_drag = Some(LabelDrag::begin(
                    label.aircraft_id.clone(),
                    position,
                    [offset.x.into(), offset.y.into()],
                ));
            }
            hit if self.state.airport_bounds.is_some() => {
                let aircraft = match hit {
                    Some(AircraftHit::Silhouette(id)) => Some(id.clone()),
                    _ => None,
                };
                self.map_press = Some(MapPress {
                    start: position,
                    last_pan: None,
                    aircraft,
                });
            }
            _ => {}
        }
    }

    fn mouse_move(
        &mut self,
        position: Point<Pixels>,
        dragging: bool,
        control_pressed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !dragging {
            self.cancel_map_press();
            if self.state.is_vectoring() || self.state.has_vectorable_selection() {
                if control_pressed && !self.state.is_vectoring() {
                    self.dispatch(
                        WorkspaceIntent::ControlKeyChanged {
                            pressed: true,
                            cursor: Some(position),
                        },
                        Some(window),
                        cx,
                    );
                } else if !control_pressed && self.state.is_ctrl_hold_vectoring() {
                    self.dispatch(
                        WorkspaceIntent::ControlKeyChanged {
                            pressed: false,
                            cursor: Some(position),
                        },
                        Some(window),
                        cx,
                    );
                } else {
                    self.dispatch(
                        WorkspaceIntent::UpdateVectorCursor {
                            cursor: Some(position),
                        },
                        Some(window),
                        cx,
                    );
                }
            }
            let hover_changed = self
                .traffic_layout
                .borrow_mut()
                .update_hover(Some(position));
            if hover_changed || !visible_anchors(self.state.airport(), self.state.role()).is_empty()
            {
                cx.notify();
            }
            return;
        }
        if let Some(drag) = &mut self.label_drag {
            if drag
                .update(
                    position,
                    &mut self.traffic_layout.borrow_mut().label_offsets,
                )
                .is_some()
            {
                cx.notify();
            }
            return;
        }
        if let Some(press) = &mut self.map_press {
            if press.last_pan.is_some() || traffic::crossed_drag_threshold(press.start, position) {
                let previous = press.last_pan.replace(position).unwrap_or(press.start);
                let delta = position - previous;
                self.dispatch(
                    WorkspaceIntent::PanCamera {
                        delta: [delta.x.into(), delta.y.into()],
                        map_bounds: self.canvas_bounds.get(),
                    },
                    None,
                    cx,
                );
            }
        }
    }

    fn mouse_up_left(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(mut drag) = self.label_drag.take() {
            if drag
                .update(
                    position,
                    &mut self.traffic_layout.borrow_mut().label_offsets,
                )
                .is_some()
            {
                cx.notify();
            }
            if let LabelInteractionOutcome::Clicked(id) = drag.finish() {
                self.dispatch(WorkspaceIntent::SelectAircraft(Some(id)), None, cx);
            }
        } else if let Some(press) = self.map_press.take() {
            if press.last_pan.is_none() && !traffic::crossed_drag_threshold(press.start, position) {
                let map = self.canvas_bounds.get();
                let intent = if self.picking_pushback() {
                    WorkspaceIntent::ClickPushbackMap {
                        hit_anchor: self.state.pushback_anchor_at(position, map),
                    }
                } else if self.picking_landing() {
                    WorkspaceIntent::ClickLandingMap {
                        hit_tdz_anchor: self.state.tdz_anchor_at(position, map),
                    }
                } else if self.picking_route() {
                    WorkspaceIntent::ClickRouteMap {
                        hit_taxi_anchor: self.state.route_anchor_at(
                            position,
                            map,
                            AnchorFilter::TaxiOnly,
                        ),
                        hit_aircraft: press.aircraft,
                    }
                } else {
                    WorkspaceIntent::SelectAircraft(press.aircraft)
                };
                self.dispatch(intent, None, cx);
            }
        }
    }

    pub(super) fn cancel_map_press(&mut self) {
        self.label_drag = None;
        self.map_press = None;
    }

    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.is_vectoring() || self.state.has_vectorable_selection() {
            self.dispatch(
                WorkspaceIntent::ControlKeyChanged {
                    pressed: event.modifiers.control,
                    cursor: Some(window.mouse_position()),
                },
                Some(window),
                cx,
            );
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if self.state.is_vectoring()
            && self.airborne_input.is_none()
            && !key.modifiers.platform
            && !key.modifiers.alt
        {
            let turn = match key.key.as_str() {
                "l" => Some(TurnDirection::Left),
                "r" => Some(TurnDirection::Right),
                "a" => Some(TurnDirection::Shortest),
                _ => None,
            };
            if let Some(direction) = turn {
                self.dispatch(
                    WorkspaceIntent::Key(
                        KeyCommand::VectorTurn(direction),
                        self.canvas_bounds.get(),
                    ),
                    Some(window),
                    cx,
                );
                return;
            }
        }
        let command = match key.key.as_str() {
            "enter" => KeyCommand::Enter,
            "escape" => KeyCommand::Escape,
            _ => {
                if key.modifiers.control || key.modifiers.platform || key.modifiers.alt {
                    return;
                }
                match (key.modifiers.shift, key.key.as_str()) {
                    (true, "left") => KeyCommand::Pan([30.0, 0.0]),
                    (true, "right") => KeyCommand::Pan([-30.0, 0.0]),
                    (true, "up") => KeyCommand::Pan([0.0, 30.0]),
                    (true, "down") => KeyCommand::Pan([0.0, -30.0]),
                    _ => match key.key_char.as_deref().unwrap_or(&key.key) {
                        "+" | "=" => KeyCommand::Zoom(1.25),
                        "-" => KeyCommand::Zoom(0.8),
                        _ => return,
                    },
                }
            }
        };
        self.dispatch(
            WorkspaceIntent::Key(command, self.canvas_bounds.get()),
            Some(window),
            cx,
        );
    }
}

impl Render for WorkspaceController {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();
        let dispatch = UiDispatcher::new(move |event, window, cx| {
            let _ = weak.update(cx, |controller, cx| {
                controller.handle_ui_event(event, window, cx);
            });
        });
        let root = div()
            .track_focus(&self.focus)
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(|controller, _: &OpenSector, window, cx| {
                controller.dispatch(WorkspaceIntent::OpenSectorRequested, Some(window), cx);
            }))
            .on_action(cx.listener(|controller, _: &FitAirport, window, cx| {
                controller.dispatch(
                    WorkspaceIntent::FitAirport(controller.canvas_bounds.get()),
                    Some(window),
                    cx,
                );
            }))
            .on_action(cx.listener(|controller, _: &NextAirport, window, cx| {
                controller.dispatch(WorkspaceIntent::NextAirport, Some(window), cx);
            }))
            .on_action(cx.listener(|controller, _: &PreviousAirport, window, cx| {
                controller.dispatch(WorkspaceIntent::PreviousAirport, Some(window), cx);
            }))
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(MAP))
            .text_sm()
            .text_color(rgb(TEXT));
        ui::render_workspace(
            root,
            WorkspaceViewModel::project(&self.state, self.canvas_bounds.get()),
            WorkspaceWidgets {
                scroll: &self.airport_scroll,
                join_inputs: self.join_inputs.as_ref(),
                list_cell_input: self.list_cell_input.as_ref(),
                atc_filter_input: self.atc_filter_input.as_ref().map(|(input, _)| input),
                airborne_input: self.airborne_input.as_ref(),
                canvas_bounds: Rc::clone(&self.canvas_bounds),
                traffic_layout: Rc::clone(&self.traffic_layout),
                owner: cx.entity_id(),
            },
            &dispatch,
        )
    }
}
