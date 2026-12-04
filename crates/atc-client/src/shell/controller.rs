use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use atc_shared::ids::AircraftId;
use gpui::{
    div, prelude::*, px, rgb, Bounds, Context, FocusHandle, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, Task, Window,
};

use crate::{
    core::{
        anchors::visible_anchors,
        pushback::OutsideClickButton,
        role::{ClientRole, StudentRoleState},
        traffic::{self, AircraftHit, LabelDrag, LabelInteractionOutcome, TrafficLayout},
        view_model::WorkspaceViewModel,
        workspace::{KeyCommand, WorkspaceConfig, WorkspaceIntent, WorkspaceState},
    },
    transport::session::host_address,
    ui::{
        self,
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
            UiEvent::CopyAddress => Intent::CopyHostAddress,
            UiEvent::CopyInvitation => Intent::CopyHostJoinString,
            UiEvent::CancelPushback => Intent::CancelPushback,
            UiEvent::DismissAircraftMenu => Intent::DismissAircraftMenu,
            UiEvent::ChooseAircraftMenuAction(action) => Intent::ChooseAircraftMenuAction(action),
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
                let Some(inputs) = &self.join_inputs else {
                    return;
                };
                Intent::SubmitJoin {
                    address_result: host_address(inputs.address.read(cx).value()),
                    raw_invitation: inputs.invitation.read(cx).value().to_owned(),
                }
            }
            UiEvent::MapMouseDown(event) if event.button == MouseButton::Right => {
                let aircraft_id =
                    self.traffic_layout
                        .borrow()
                        .hit_test(event.position)
                        .map(|hit| match hit {
                            AircraftHit::Label(label) => label.aircraft_id.clone(),
                            AircraftHit::Silhouette(id) => id.clone(),
                        });
                Intent::OpenAircraftMenu {
                    aircraft_id,
                    anchor: event.position,
                }
            }
            UiEvent::MapMouseDown(event) => {
                self.mouse_down_left(&event, window);
                return;
            }
            UiEvent::MapMouseMove(event) => {
                self.mouse_move(&event, cx);
                return;
            }
            UiEvent::MapMouseUp(event) => {
                self.mouse_up_left(&event, cx);
                return;
            }
            UiEvent::MapMouseUpOut => {
                self.cancel_map_press();
                return;
            }
            UiEvent::MapHoverChanged => {
                cx.notify();
                return;
            }
            UiEvent::MapScrollWheel(event) => {
                if self.state.airport_bounds.is_none() {
                    return;
                }
                let cursor = event.position - map.origin;
                let delta = f64::from(event.delta.pixel_delta(px(34.0)).y);
                cx.stop_propagation();
                Intent::ZoomCamera {
                    factor: (delta * 0.005).exp(),
                    cursor: [cursor.x.into(), cursor.y.into()],
                    map_bounds: map,
                }
            }
        };
        self.dispatch(intent, Some(window), cx);
    }

    fn picking_pushback(&self) -> bool {
        self.state
            .role
            .instructor()
            .is_some_and(|role| role.interaction.pushback_selection().is_some())
    }

    fn mouse_down_left(&mut self, event: &MouseDownEvent, window: &mut Window) {
        self.focus.focus(window);
        self.cancel_map_press();
        if self.picking_pushback() {
            self.map_press = Some(MapPress {
                start: event.position,
                last_pan: None,
                aircraft: None,
            });
            return;
        }
        let layout = self.traffic_layout.borrow();
        match layout.hit_test(event.position) {
            Some(AircraftHit::Label(label)) => {
                let offset = label.bounds.origin - label.aircraft_center;
                self.label_drag = Some(LabelDrag::begin(
                    label.aircraft_id.clone(),
                    event.position,
                    [offset.x.into(), offset.y.into()],
                ));
            }
            hit if self.state.airport_bounds.is_some() => {
                let aircraft = match hit {
                    Some(AircraftHit::Silhouette(id)) if self.state.role.instructor().is_some() => {
                        Some(id.clone())
                    }
                    _ => None,
                };
                self.map_press = Some(MapPress {
                    start: event.position,
                    last_pan: None,
                    aircraft,
                });
            }
            _ => {}
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !event.dragging() {
            self.cancel_map_press();
            if !visible_anchors(self.state.airport(), &self.state.role).is_empty() {
                cx.notify();
            }
            return;
        }
        if let Some(drag) = &mut self.label_drag {
            if drag
                .update(
                    event.position,
                    &mut self.traffic_layout.borrow_mut().label_offsets,
                )
                .is_some()
            {
                cx.notify();
            }
            return;
        }
        if let Some(press) = &mut self.map_press {
            if press.last_pan.is_some()
                || traffic::crossed_drag_threshold(press.start, event.position)
            {
                let previous = press
                    .last_pan
                    .replace(event.position)
                    .unwrap_or(press.start);
                let delta = event.position - previous;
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

    fn mouse_up_left(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if let Some(mut drag) = self.label_drag.take() {
            if drag
                .update(
                    event.position,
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
            if press.last_pan.is_none()
                && !traffic::crossed_drag_threshold(press.start, event.position)
            {
                let intent = if self.picking_pushback() {
                    WorkspaceIntent::ClickPushbackMap {
                        hit_anchor: self
                            .state
                            .pushback_anchor_at(event.position, self.canvas_bounds.get()),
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

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if matches!(
            self.state.role,
            ClientRole::Student(StudentRoleState::JoinForm)
        ) && key.key == "enter"
        {
            self.handle_ui_event(UiEvent::SubmitJoin, window, cx);
            return;
        }
        let command = if key.key == "escape" {
            KeyCommand::Escape
        } else {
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
                canvas_bounds: Rc::clone(&self.canvas_bounds),
                traffic_layout: Rc::clone(&self.traffic_layout),
                owner: cx.entity_id(),
            },
            &dispatch,
        )
    }
}
