use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    div, prelude::*, App, Bounds, ClickEvent, Entity, EntityId, MouseButton, Pixels, Point,
    ScrollHandle, Window,
};

use crate::core::{
    instructor::{menu::MenuAction, panel::ControlPanelAction},
    map::traffic::TrafficLayout,
    view_model::{ScreenViewModel, WorkspaceViewModel},
    workspace::UserIntent,
};

mod join_screen;
mod map;
mod overlays;
mod sidebar;
mod status_bar;
pub(crate) mod text_input;
pub(crate) mod theme;
mod toolbar;
pub(crate) mod widgets;

#[derive(Clone)]
pub(crate) enum UiEvent {
    Intent(UserIntent),
    FitAirport,
    SubmitJoin,
    SubmitAirborneInput,
    SubmitListCellInput,
    ControlPanelAction(ControlPanelAction),
    ChooseAircraftMenuAction(MenuAction),
    PushbackPopoverOutsideClick {
        position: Point<Pixels>,
        button: MouseButton,
    },
    MapMouseDown {
        position: Point<Pixels>,
        button: MouseButton,
        control_pressed: bool,
    },
    MapMouseMove {
        position: Point<Pixels>,
        dragging: bool,
        control_pressed: bool,
    },
    MapMouseUp {
        position: Point<Pixels>,
    },
    MapMouseUpOut,
    MapScrollWheel {
        position: Point<Pixels>,
        delta_y: f64,
    },
    MapHoverChanged {
        hovered: bool,
    },
}

type UiCallback = dyn Fn(UiEvent, &mut Window, &mut App);

#[derive(Clone)]
pub(crate) struct UiDispatcher(Rc<UiCallback>);

impl UiDispatcher {
    pub(crate) fn new(callback: impl Fn(UiEvent, &mut Window, &mut App) + 'static) -> Self {
        Self(Rc::new(callback))
    }

    pub(crate) fn emit(&self, event: UiEvent, window: &mut Window, cx: &mut App) {
        (self.0)(event, window, cx);
    }

    pub(crate) fn emit_intent(&self, intent: UserIntent, window: &mut Window, cx: &mut App) {
        (self.0)(UiEvent::Intent(intent), window, cx);
    }

    fn callback(&self, event: UiEvent) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let dispatch = self.clone();
        move |_, window, cx| dispatch.emit(event.clone(), window, cx)
    }

    fn intent_callback(
        &self,
        intent: UserIntent,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        self.callback(UiEvent::Intent(intent))
    }
}

pub(crate) struct JoinFormInputs {
    pub address: Entity<text_input::TextInput>,
    pub invitation: Entity<text_input::TextInput>,
}

pub(crate) struct WorkspaceWidgets<'a> {
    pub scroll: &'a ScrollHandle,
    pub join_inputs: Option<&'a JoinFormInputs>,
    pub list_cell_input: Option<&'a Entity<text_input::TextInput>>,
    pub atc_filter_input: Option<&'a Entity<text_input::TextInput>>,
    pub airborne_input: Option<&'a Entity<text_input::TextInput>>,
    pub canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub traffic_layout: Rc<RefCell<TrafficLayout>>,
    pub owner: EntityId,
}

pub(crate) fn render_workspace(
    root: gpui::Div,
    view: WorkspaceViewModel<'_>,
    widgets: WorkspaceWidgets<'_>,
    dispatch: &UiDispatcher,
) -> gpui::Div {
    match view.screen {
        ScreenViewModel::Join(props) => root.child(join_screen::render_join_screen(
            props,
            widgets.join_inputs,
            view.error,
            dispatch,
        )),
        ScreenViewModel::PositionLogin(props) => root.child(
            overlays::position_login::render_position_login(props, view.error, dispatch),
        ),
        ScreenViewModel::Workspace(props) => {
            let sidebar = props
                .sidebar
                .as_ref()
                .map(|sidebar| sidebar::render_sidebar(sidebar, widgets.scroll, dispatch));
            let status = props.status.as_ref().map(status_bar::render_status_bar);
            root.child(toolbar::render_toolbar(
                &props.toolbar,
                widgets.atc_filter_input,
                dispatch,
            ))
            .children(
                props
                    .scenario
                    .as_ref()
                    .map(|row| toolbar::render_scenario_bar(row, dispatch)),
            )
            .children(
                props
                    .host
                    .as_ref()
                    .map(|row| toolbar::render_host_banner(row, dispatch)),
            )
            .children(props.student.as_ref().map(toolbar::render_student_banner))
            .children(view.error.map(theme::error_banner))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .children(sidebar)
                    .child(map::render_map_area(props, widgets, dispatch)),
            )
            .children(status)
        }
    }
}
