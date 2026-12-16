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
        map::traffic::{self, AircraftHit, LabelDrag, LabelInteractionOutcome, TrafficLayout},
        pointer::{self, MapButton, MapClick, MapHover, MapPress as PointerPress, PressOutcome},
        view_model::WorkspaceViewModel,
        workspace::{
            KeyCommand, ListIntent, UserIntent, VectorIntent, WorkspaceConfig, WorkspaceIntent,
            WorkspaceState,
        },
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
        intent: impl Into<WorkspaceIntent>,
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

    fn handle_ui_event(&mut self, event: UiEvent, window: &mut Window, cx: &mut Context<Self>) {
        let map = self.canvas_bounds.get();
        let intent = match event {
            UiEvent::Intent(intent) => intent,
            UiEvent::FitAirport => UserIntent::FitAirport(map),
            UiEvent::SubmitAirborneInput => {
                self.submit_airborne_input(Some(window), cx);
                return;
            }
            UiEvent::SubmitListCellInput => {
                self.submit_list_cell_input(Some(window), cx);
                return;
            }
            UiEvent::SubmitJoin => {
                self.submit_join_inputs(Some(window), cx);
                return;
            }
            UiEvent::ControlPanelAction(action) => {
                if let Some(sync) =
                    pointer::cursor_sync_before_action(&self.state, window.mouse_position())
                {
                    self.dispatch(sync, Some(window), cx);
                }
                UserIntent::ControlPanelAction(action)
            }
            UiEvent::ChooseAircraftMenuAction(action) => {
                if let Some(sync) =
                    pointer::cursor_sync_before_action(&self.state, window.mouse_position())
                {
                    self.dispatch(sync, Some(window), cx);
                }
                UserIntent::ChooseAircraftMenuAction(action)
            }
            UiEvent::PushbackPopoverOutsideClick { position, button } => {
                let button = match button {
                    MouseButton::Left => OutsideClickButton::Left,
                    MouseButton::Right => OutsideClickButton::Right,
                    _ => OutsideClickButton::Other,
                };
                pointer::decide_pushback_outside_click(&self.state, position, map, button)
            }
            UiEvent::MapMouseDown {
                position,
                button,
                control_pressed,
            } => {
                self.map_mouse_down(position, button, control_pressed, window, cx);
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
                    let mut layout = self.traffic_layout.borrow_mut();
                    let changed = layout.update_hover(None) | layout.update_hovered_anchor(None);
                    drop(layout);
                    // Only clear the vector cursor when the pointer actually leaves the map bounds,
                    // not when hovering an occluded child overlay (context menu / control panel).
                    if !map.contains(&window.mouse_position()) {
                        let outcome = pointer::decide_hover(
                            &self.state,
                            MapHover {
                                position: None,
                                map_bounds: map,
                                control: window.modifiers().control,
                            },
                        );
                        if let Some(update) = outcome.vector_update {
                            self.dispatch(update.into_intent(), Some(window), cx);
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                }
                return;
            }
            UiEvent::MapScrollWheel { position, delta_y } => {
                if self.state.airport_bounds.is_none() {
                    return;
                }
                let cursor = position - map.origin;
                cx.stop_propagation();
                UserIntent::ZoomCamera {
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
        self.dispatch(UserIntent::SubmitAirborneInput(value), window, cx);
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
        self.dispatch(UserIntent::List(ListIntent::SubmitCellInput(value)), window, cx);
    }

    pub(super) fn submit_join_inputs(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(inputs) = &self.join_inputs else {
            return;
        };
        let intent = UserIntent::SubmitJoin {
            address_result: host_address(inputs.address.read(cx).value()),
            raw_invitation: inputs.invitation.read(cx).value().to_owned(),
        };
        self.dispatch(intent, window, cx);
    }

    fn map_mouse_down(
        &mut self,
        position: Point<Pixels>,
        button: MouseButton,
        control_pressed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let map = self.canvas_bounds.get();
        let mapped_button = match button {
            MouseButton::Left => MapButton::Left,
            MouseButton::Right => MapButton::Right,
            _ => MapButton::Other,
        };
        if mapped_button == MapButton::Left {
            self.focus.focus(window);
            self.cancel_map_press();
        }
        let (hit_aircraft, hit_label, label_drag_seed) = {
            let layout = self.traffic_layout.borrow();
            match layout.hit_test(position) {
                Some(AircraftHit::Label(label)) => {
                    let offset = label.bounds.origin - label.aircraft_center;
                    (
                        Some(label.aircraft_id.clone()),
                        true,
                        Some((label.aircraft_id.clone(), [offset.x.into(), offset.y.into()])),
                    )
                }
                Some(AircraftHit::Silhouette(id)) => (Some(id.clone()), false, None),
                None => (None, false, None),
            }
        };
        let outcome = pointer::decide_press(
            &self.state,
            PointerPress {
                button: mapped_button,
                position,
                map_bounds: map,
                hit_aircraft,
                hit_label,
                control: control_pressed || window.modifiers().control,
            },
        );
        match outcome {
            PressOutcome::CommitVector { enter_ctrl_hold } => {
                if enter_ctrl_hold {
                    self.dispatch(
                        UserIntent::Vector(VectorIntent::ControlKeyChanged {
                            pressed: true,
                            cursor: Some(position),
                        }),
                        Some(window),
                        cx,
                    );
                }
                self.dispatch(
                    UserIntent::Vector(VectorIntent::ClickMap {
                        cursor: position,
                        map_bounds: map,
                    }),
                    Some(window),
                    cx,
                );
            }
            PressOutcome::OpenMenu {
                aircraft_id,
                anchor,
            } => {
                self.dispatch(
                    UserIntent::OpenAircraftMenu {
                        aircraft_id,
                        anchor,
                    },
                    Some(window),
                    cx,
                );
            }
            PressOutcome::StartLabelDrag => {
                if let Some((aircraft_id, offset)) = label_drag_seed {
                    self.label_drag = Some(LabelDrag::begin(aircraft_id, position, offset));
                }
            }
            PressOutcome::StartMapPress { aircraft } => {
                self.map_press = Some(MapPress {
                    start: position,
                    last_pan: None,
                    aircraft,
                });
            }
            PressOutcome::Ignore => {}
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
            let outcome = pointer::decide_hover(
                &self.state,
                MapHover {
                    position: Some(position),
                    map_bounds: self.canvas_bounds.get(),
                    control: control_pressed,
                },
            );
            if let Some(update) = outcome.vector_update {
                self.dispatch(update.into_intent(), Some(window), cx);
            }
            let mut layout = self.traffic_layout.borrow_mut();
            let hover_changed = layout.update_hover(Some(position))
                | layout.update_hovered_anchor(outcome.hovered_anchor);
            if hover_changed {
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
                    UserIntent::PanCamera {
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
                self.dispatch(UserIntent::SelectAircraft(Some(id)), None, cx);
            }
        } else if let Some(press) = self.map_press.take() {
            if press.last_pan.is_none() && !traffic::crossed_drag_threshold(press.start, position) {
                let intent = pointer::decide_click(
                    &self.state,
                    MapClick {
                        position,
                        map_bounds: self.canvas_bounds.get(),
                        hit_aircraft: press.aircraft,
                    },
                );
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
        if let Some(update) = pointer::decide_modifiers_change(
            &self.state,
            event.modifiers.control,
            window.mouse_position(),
        ) {
            self.dispatch(update.into_intent(), Some(window), cx);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let command = match key.key.as_str() {
            "enter" => KeyCommand::Enter,
            "escape" => KeyCommand::Escape,
            "l" if !key.modifiers.platform && !key.modifiers.alt => {
                KeyCommand::VectorTurn(TurnDirection::Left)
            }
            "r" if !key.modifiers.platform && !key.modifiers.alt => {
                KeyCommand::VectorTurn(TurnDirection::Right)
            }
            "a" if !key.modifiers.platform && !key.modifiers.alt => {
                KeyCommand::VectorTurn(TurnDirection::Shortest)
            }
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
            UserIntent::Key(command, self.canvas_bounds.get()),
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
                controller.dispatch(UserIntent::OpenSectorRequested, Some(window), cx);
            }))
            .on_action(cx.listener(|controller, _: &FitAirport, window, cx| {
                controller.dispatch(
                    UserIntent::FitAirport(controller.canvas_bounds.get()),
                    Some(window),
                    cx,
                );
            }))
            .on_action(cx.listener(|controller, _: &NextAirport, window, cx| {
                controller.dispatch(UserIntent::NextAirport, Some(window), cx);
            }))
            .on_action(cx.listener(|controller, _: &PreviousAirport, window, cx| {
                controller.dispatch(UserIntent::PreviousAirport, Some(window), cx);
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
