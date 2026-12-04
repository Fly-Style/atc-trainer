use std::{
    cell::{Cell, RefCell},
    fmt::Write as _,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use atc_shared::{
    aircraft::AircraftState,
    ids::{AircraftId, SessionId},
    protocol::{
        ClientEvent, JoinStudentResponse, ServerEvent, TrainerCommand, TrainerCommandEnvelope,
    },
    scenario::{ResolvedScenario, ScenarioFile},
    AnchorSpeedClass,
};
use gpui::{
    actions, canvas, div, fill, point, prelude::*, px, rgb, size, App, Application, Bounds,
    Context, Entity, FocusHandle, Focusable, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathBuilder, PathPromptOptions, Pixels, Point, ScrollHandle,
    ScrollWheelEvent, SharedString, Size, Task, TextRun, TitlebarOptions, Window, WindowBounds,
    WindowOptions,
};
use tokio::sync::oneshot;

use crate::{
    aurora::{self, Airport, Anchor, LabelKind, Sector},
    core::{
        ws::{WsCommandSender, WsSession},
        CachedSession,
    },
    host::{self, HostInfo},
    sector_camera::{MapBounds, SectorCamera, SectorTransform},
};

mod context_menu;
mod pushback;
pub mod silhouettes;
pub mod student;
mod text_input;
pub mod traffic;

use pushback::{
    map_anchor_at, pushback_headings, supports_pushback, AnchorFilter, PushbackTarget,
};
use text_input::TextInput;

const MAP: u32 = 0x0a0b0b;
const PANEL: u32 = 0x171a1b;
const BORDER: u32 = 0x333839;
const TEXT: u32 = 0xe0e4e1;
const MUTED: u32 = 0xa3adaa;
const SELECTED: u32 = 0x29443b;
const ANCHOR_STANDARD: u32 = 0x79b6b4;
const ANCHOR_MAIN: u32 = 0x5ec6e8;
const ANCHOR_HOVERED: u32 = 0xffc15c;
const ANCHOR_DIMMED: u32 = 0x425050;
const AIRCRAFT_SELECTED: u32 = 0x71daa1;
const ANCHOR_RADIUS: f32 = 3.5;
const ANCHOR_DIAMOND_RADIUS: f32 = 4.5;
const ANCHOR_HOVERED_RADIUS: f32 = 5.5;
const ANCHOR_HOVERED_DIAMOND_RADIUS: f32 = 6.5;

actions!(
    sector_viewer,
    [
        OpenSector,
        FitAirport,
        NextAirport,
        PreviousAirport,
        CloseWindow
    ]
);

pub fn run(path: Option<PathBuf>, scenario_path: Option<PathBuf>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build();
    let http_runtime = runtime
        .as_ref()
        .map(|runtime| runtime.handle().clone())
        .map_err(ToString::to_string);

    Application::new().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("secondary-o", OpenSector, None),
            KeyBinding::new("secondary-0", FitAirport, None),
            KeyBinding::new("secondary-w", CloseWindow, None),
            KeyBinding::new("up", PreviousAirport, None),
            KeyBinding::new("down", NextAirport, None),
        ]);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1040.0), px(760.0)), cx);
        cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("ATC Trainer · Sector Viewer".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(500.0), px(360.0))),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window);
                    let mut viewer = SectorViewer {
                        focus,
                        sector: None,
                        selected: 0,
                        airport_scroll: ScrollHandle::new(),
                        airport_bounds: None,
                        camera: SectorCamera::default(),
                        canvas_bounds: Rc::default(),
                        map_press: None,
                        traffic_layout: Rc::default(),
                        label_drag: None,
                        interaction: InstructorInteraction::default(),
                        busy: false,
                        error: None,
                        pending_scenario: scenario_path,
                        scenario: None,
                        hosting: false,
                        host: None,
                        student: None,
                        session: None,
                        ws_handle: None,
                        ws_task: None,
                        ws_connected: false,
                        http_runtime,
                    };
                    if let Some(path) = path {
                        viewer.load(path, cx);
                    }
                    viewer
                })
            },
        )
        .expect("Opening the sector viewer window");
        cx.activate(true);
    });
    if let Ok(runtime) = runtime {
        runtime.shutdown_background();
    }
}

struct WsHandle {
    // Field order matters: dropping `_close` first signals a clean WebSocket close frame
    // before `commands` drops the command channel.
    _close: oneshot::Sender<()>,
    commands: WsCommandSender,
}

enum TrafficSource {
    Session(Arc<CachedSession>),
    Scenario(Arc<ResolvedScenario>),
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
enum InteractionMode {
    #[default]
    Idle,
    PickPushback {
        with_startup: bool,
        target: Option<Box<PushbackTarget>>,
    },
    PickRoute,
}

impl InteractionMode {
    #[must_use]
    const fn pick_pushback(with_startup: bool) -> Self {
        Self::PickPushback {
            with_startup,
            target: None,
        }
    }
}

#[derive(Default)]
struct InstructorInteraction {
    selected_aircraft: Option<AircraftId>,
    mode: InteractionMode,
    menu_anchor: Option<Point<Pixels>>,
}

impl InstructorInteraction {
    fn select(&mut self, is_student: bool, aircraft: Option<AircraftId>) -> bool {
        if is_student || (aircraft.is_some() && self.selected_aircraft == aircraft) {
            return false;
        }
        let changed = self.selected_aircraft != aircraft || self.mode != InteractionMode::Idle;
        self.selected_aircraft = aircraft;
        self.mode = InteractionMode::Idle;
        self.menu_anchor = None;
        changed
    }

    fn retain_selection(&mut self, aircraft: &[AircraftState]) {
        if self
            .selected_aircraft
            .as_ref()
            .is_some_and(|selected| !aircraft.iter().any(|entry| &entry.aircraft_id == selected))
        {
            *self = Self::default();
        }
    }
}

struct MapPress {
    start: Point<Pixels>,
    last_pan: Option<Point<Pixels>>,
    aircraft: Option<AircraftId>,
}

struct SectorViewer {
    focus: FocusHandle,
    sector: Option<(SharedString, Arc<Sector>)>,
    selected: usize,
    airport_scroll: ScrollHandle,
    airport_bounds: Option<MapBounds>,
    camera: SectorCamera,
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    map_press: Option<MapPress>,
    traffic_layout: Rc<RefCell<traffic::TrafficLayout>>,
    label_drag: Option<traffic::LabelDrag>,
    interaction: InstructorInteraction,
    busy: bool,
    error: Option<String>,
    pending_scenario: Option<PathBuf>,
    scenario: Option<Arc<ResolvedScenario>>,
    hosting: bool,
    host: Option<HostInfo>,
    student: Option<StudentMode>,
    session: Option<Arc<CachedSession>>,
    ws_handle: Option<WsHandle>,
    ws_task: Option<Task<()>>,
    ws_connected: bool,
    http_runtime: Result<tokio::runtime::Handle, String>,
}

enum StudentMode {
    JoinForm {
        address: Entity<TextInput>,
        invitation: Entity<TextInput>,
    },
    Admitted {
        address: String,
        admission: JoinStudentResponse,
    },
}

impl SectorViewer {
    fn can_open(&self) -> bool {
        !self.busy
            && !self.hosting
            && self.host.is_none()
            && self.joined_student().is_none()
            && !matches!(self.student, Some(StudentMode::JoinForm { .. }))
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        self.choose_file("Open Aurora sector (.isc)", Self::load, cx);
    }

    fn choose_file(
        &mut self,
        prompt: &'static str,
        on_select: fn(&mut Self, PathBuf, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        if !self.can_open() {
            return;
        }
        self.busy = true;
        cx.notify();

        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let selection = picker.await;
            let _ = this.update(cx, |viewer, cx| {
                viewer.busy = false;
                match selection {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            on_select(viewer, path, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => viewer.error = Some(error.to_string()),
                    Err(_) => viewer.error = Some("The file picker closed unexpectedly.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        cx.notify();

        let file_name: SharedString = path
            .file_name()
            .map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
            .into();
        let load = cx.background_executor().spawn(async move {
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("isc"))
            {
                return Err(format!(
                    "Choose an Aurora .isc file (selected {}).",
                    path.display()
                ));
            }
            aurora::load(&path).map_err(|error| error.to_string())
        });

        cx.spawn(async move |this, cx| {
            let result: Result<Sector, String> = load.await;
            let _ = this.update(cx, |viewer, cx| {
                viewer.busy = false;
                match result {
                    Ok(sector) => {
                        viewer.sector = Some((file_name, Arc::new(sector)));
                        viewer.scenario = None;
                        viewer.reset_traffic_interaction();
                        viewer.select(0, cx);
                        if viewer.joined_student().is_some() {
                            viewer.pending_scenario = None;
                            viewer.connect_student_ws_if_ready(cx);
                        } else if let Some(scenario_path) = viewer.pending_scenario.take() {
                            viewer.load_scenario(scenario_path, cx);
                        } else if std::env::var_os("ATC_AUTO_HOST")
                            .is_some_and(|value| value == "1")
                        {
                            // Evidence hook: host immediately after load for screenshots.
                            viewer.host_session(cx);
                        }
                    }
                    Err(error) => viewer.error = Some(format!("Could not open sector. {error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_scenario(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some((_, sector)) = self.sector.as_ref() else {
            return;
        };
        let sector = Arc::clone(sector);
        self.busy = true;
        self.error = None;
        cx.notify();
        let load = cx.background_executor().spawn(async move {
            let file = ScenarioFile::from_path(path).map_err(|error| error.to_string())?;
            sector
                .resolve_scenario(&file)
                .map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = load.await;
            let _ = this.update(cx, |viewer, cx| {
                viewer.busy = false;
                match result {
                    Ok((airport, scenario)) => {
                        viewer.interaction = InstructorInteraction::default();
                        viewer.scenario = Some(Arc::new(scenario));
                        viewer.select(airport, cx);
                        if viewer.host.is_none()
                            && !viewer.hosting
                            && viewer.student.is_none()
                            && std::env::var_os("ATC_AUTO_HOST").is_some_and(|value| value == "1")
                        {
                            viewer.host_session(cx);
                        }
                    }
                    Err(error) => {
                        viewer.error = Some(format!("Could not load scenario. {error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_airport_icao(&mut self, icao: &str, cx: &mut Context<Self>) -> bool {
        let Some((_, sector)) = self.sector.as_ref() else {
            return false;
        };
        if let Some((index, _)) = sector.find_airport(icao) {
            if self.selected != index {
                self.select(index, cx);
            }
            true
        } else {
            self.error = Some(format!(
                "Session requires airport {icao}, which is not in sector {}.",
                sector.identity.name
            ));
            cx.notify();
            false
        }
    }

    fn apply_server_event(&mut self, event: ServerEvent, cx: &mut Context<Self>) {
        let (changed, airport_icao) = apply_viewer_event(
            &mut self.session,
            &mut self.interaction,
            &mut self.error,
            event,
        );
        if let Some(icao) = airport_icao {
            self.select_airport_icao(&icao, cx);
        }
        if changed {
            cx.notify();
        }
    }

    fn send_trainer_command(&mut self, command: TrainerCommand, cx: &mut Context<Self>) {
        if self.student.is_some() {
            return;
        }
        let message = match self.ws_handle.as_ref() {
            Some(handle) => handle
                .commands
                .send(ClientEvent::TrainerCommand(TrainerCommandEnvelope {
                    correlation_id: atc_server::sessions::prefixed_id("cli_", 16),
                    command,
                }))
                .err()
                .map(|error| format!("Could not send trainer command. {error}")),
            None => Some("Connect to a session to send trainer commands.".into()),
        };
        if let Some(message) = message {
            self.error = Some(message);
            cx.notify();
        }
    }

    fn connect_session_ws(
        &mut self,
        address: String,
        token: String,
        session_id: SessionId,
        cx: &mut Context<Self>,
    ) {
        self.ws_handle = None;
        self.ws_task = None;
        self.ws_connected = false;
        self.session = None;
        self.reset_traffic_interaction();
        let runtime = match &self.http_runtime {
            Ok(runtime) => runtime,
            Err(error) => {
                self.error = Some(format!("Could not start the network runtime. {error}"));
                cx.notify();
                return;
            }
        };

        let connect = runtime.spawn(student::connect_ws(address, token, session_id));
        self.ws_task = Some(cx.spawn(async move |this, cx| {
            let result = connect.await;
            let mut events = match result {
                Ok(Ok(WsSession {
                    events,
                    commands,
                    _close,
                })) => {
                    let ok = this.update(cx, |viewer, cx| {
                        viewer.ws_handle = Some(WsHandle { _close, commands });
                        viewer.ws_connected = true;
                        cx.notify();
                    });
                    if ok.is_err() {
                        return;
                    }
                    events
                }
                Ok(Err(error)) => {
                    let _ = this.update(cx, |viewer, cx| {
                        viewer.ws_connected = false;
                        viewer.ws_task = None;
                        viewer.error = Some(error);
                        cx.notify();
                    });
                    return;
                }
                Err(_) => {
                    let _ = this.update(cx, |viewer, cx| {
                        viewer.ws_connected = false;
                        viewer.ws_task = None;
                        viewer.error =
                            Some("The session stream connection stopped unexpectedly.".into());
                        cx.notify();
                    });
                    return;
                }
            };

            while let Some(event) = events.recv().await {
                if this
                    .update(cx, |viewer, cx| viewer.apply_server_event(event, cx))
                    .is_err()
                {
                    return;
                }
            }

            let _ = this.update(cx, |viewer, cx| {
                viewer.ws_connected = false;
                viewer.ws_handle = None;
                viewer.ws_task = None;
                if viewer.host.is_some() || viewer.joined_student().is_some() {
                    viewer.error = Some("Disconnected from the session stream.".into());
                }
                cx.notify();
            });
        }));
    }

    fn connect_student_ws_if_ready(&mut self, cx: &mut Context<Self>) {
        if self.ws_task.is_some() {
            return;
        }
        let Some(StudentMode::Admitted { address, admission }) = &self.student else {
            return;
        };
        let local = self.sector.as_ref().map(|(_, sector)| &sector.identity);
        if !student::matches_sector(admission, local) {
            return;
        }
        let address = address.clone();
        let token = admission.student_token.as_str().to_owned();
        let session_id = admission.session_id.clone();
        self.connect_session_ws(address, token, session_id, cx);
    }

    fn host_session(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.hosting || self.host.is_some() || self.student.is_some() {
            return;
        }
        let Some((_, sector)) = self.sector.as_ref() else {
            return;
        };
        // Browsing another airport does not change the loaded scenario's airport.
        let airport = match self.scenario.as_deref() {
            Some(scenario) => sector
                .find_airport(&scenario.airport_icao)
                .map(|(_, airport)| airport),
            None => sector.airports.get(self.selected),
        };
        let anchors = match airport.map(|airport| airport.ground_anchors()).transpose() {
            Ok(anchors) => anchors.unwrap_or_default(),
            Err(error) => {
                self.error = Some(format!(
                    "Could not load the session anchor catalog. {error}"
                ));
                cx.notify();
                return;
            }
        };
        let identity = sector.identity.clone();
        self.hosting = true;
        self.error = None;
        cx.notify();

        let ready = match host::spawn(identity, self.scenario.as_deref().cloned(), anchors) {
            Ok(ready) => ready,
            Err(error) => {
                self.hosting = false;
                self.error = Some(format!("Could not start the session server. {error}"));
                cx.notify();
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let result = ready.await;
            let _ = this.update(cx, |viewer, cx| {
                viewer.hosting = false;
                match result {
                    Ok(Ok(info)) => {
                        let address = info.address.clone();
                        let token = info.trainer_token.as_str().to_owned();
                        let session_id = info.session_id.clone();
                        viewer.host = Some(info);
                        viewer.connect_session_ws(address, token, session_id, cx);
                    }
                    Ok(Err(error)) => {
                        viewer.error = Some(format!("Could not start the session server. {error}"));
                    }
                    Err(_) => {
                        viewer.error =
                            Some("The session server stopped before reporting its address.".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_scenario_row(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .flex_shrink_0()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .when(self.host.is_none() && !self.hosting, |row| {
                row.child(toolbar_button("load-scenario", "Load Scenario…").when(
                    self.can_open(),
                    |button| {
                        button.on_click(cx.listener(|viewer, _, _, cx| {
                            viewer.choose_file(
                                "Load training scenario (.toml)",
                                Self::load_scenario,
                                cx,
                            );
                        }))
                    },
                ))
            })
            .when_some(self.scenario.as_ref(), |row, scenario| {
                row.child(div().flex_1().min_w_0().truncate().child(format!(
                    "{} · {} · {} aircraft",
                    scenario.name,
                    scenario.airport_icao,
                    scenario.aircraft.len()
                )))
                .when(self.can_open(), |row| {
                    row.child(toolbar_button("clear-scenario", "Clear Scenario").on_click(
                        cx.listener(|viewer, _, _, cx| {
                            viewer.scenario = None;
                            viewer.error = None;
                            viewer.reset_traffic_interaction();
                            cx.notify();
                        }),
                    ))
                })
            })
    }

    fn show_join_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.hosting || self.host.is_some() || self.student.is_some() {
            return;
        }
        let address = cx.new(|cx| TextInput::new("http://127.0.0.1:8080", cx));
        let invitation = cx.new(|cx| TextInput::new("join-XXXXXX", cx));
        address.read(cx).focus_handle(cx).focus(window);
        self.interaction = InstructorInteraction::default();
        self.cancel_map_press();
        self.student = Some(StudentMode::JoinForm {
            address,
            invitation,
        });
        self.error = None;
        cx.notify();
    }

    fn close_join_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy && matches!(self.student, Some(StudentMode::JoinForm { .. })) {
            self.student = None;
            self.error = None;
            self.focus.focus(window);
            cx.notify();
        }
    }

    fn join_session(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(StudentMode::JoinForm {
            address,
            invitation,
        }) = &self.student
        else {
            return;
        };
        let address = match student::host_address(address.read(cx).value()) {
            Ok(address) => address,
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
                return;
            }
        };
        let invitation = invitation.read(cx).value().trim().to_owned();
        if invitation.is_empty() {
            self.error = Some("Enter the student invitation.".into());
            cx.notify();
            return;
        }
        let runtime = match &self.http_runtime {
            Ok(runtime) => runtime,
            Err(error) => {
                self.error = Some(format!("Could not start the network runtime. {error}"));
                cx.notify();
                return;
            }
        };

        self.busy = true;
        self.error = None;
        cx.notify();

        let request = runtime.spawn(student::join(address.clone(), invitation));
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |viewer, window, cx| {
                viewer.busy = false;
                match result {
                    Ok(Ok(admission)) => {
                        viewer.scenario = None;
                        viewer.pending_scenario = None;
                        viewer.student = Some(StudentMode::Admitted { address, admission });
                        viewer.focus.focus(window);
                        viewer.connect_student_ws_if_ready(cx);
                    }
                    Ok(Err(error)) => viewer.error = Some(error),
                    Err(_) => viewer.error = Some("The join request stopped unexpectedly.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn joined_student(&self) -> Option<&JoinStudentResponse> {
        let Some(StudentMode::Admitted { admission, .. }) = &self.student else {
            return None;
        };
        let local = self.sector.as_ref().map(|(_, sector)| &sector.identity);
        student::matches_sector(admission, local).then_some(admission)
    }

    fn render_join_screen(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let mut card = div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .max_w(px(420.0))
            .p_5()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER));

        match &self.student {
            Some(StudentMode::JoinForm {
                address,
                invitation,
            }) => {
                card = card
                    .child(div().text_lg().child("Join as Student"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child("Host address")
                            .child(address.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child("Student invitation")
                            .child(invitation.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                toolbar_button(
                                    "submit-join",
                                    if self.busy {
                                        "Joining…"
                                    } else {
                                        "Join Session"
                                    },
                                )
                                .when(!self.busy, |button| {
                                    button.on_click(cx.listener(|viewer, _, window, cx| {
                                        viewer.join_session(window, cx);
                                    }))
                                }),
                            )
                            .when(!self.busy, |buttons| {
                                buttons.child(toolbar_button("back", "Back").on_click(cx.listener(
                                    |viewer, _, window, cx| viewer.close_join_form(window, cx),
                                )))
                            }),
                    );
            }
            Some(StudentMode::Admitted { admission, .. }) if self.joined_student().is_none() => {
                let description = match &self.sector {
                    Some((name, _)) => format!(
                        "{name} does not match the host’s sector. Choose the matching Aurora .isc file."
                    ),
                    None => "Choose the matching Aurora .isc file to open the session.".into(),
                };
                card = card
                    .child(div().text_lg().child("Select the session sector"))
                    .child(div().child(format!("Required sector · {}", admission.sector_name)))
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .child(admission.sector_id.to_string()),
                    )
                    .child(div().text_color(rgb(MUTED)).child(description))
                    .child(
                        div().flex().child(
                            toolbar_button(
                                "open-matching-sector",
                                if self.busy {
                                    "Opening…"
                                } else {
                                    "Select Sector…"
                                },
                            )
                            .when(!self.busy, |button| {
                                button.on_click(cx.listener(|viewer, _, _, cx| viewer.open(cx)))
                            }),
                        ),
                    );
            }
            _ => return None,
        }

        Some(
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p_4()
                .child(card.children(self.error.as_deref().map(error_banner))),
        )
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(airport) = self
            .sector
            .as_ref()
            .and_then(|(_, sector)| sector.airports.get(index))
        else {
            return;
        };
        if self.selected != index {
            self.interaction = InstructorInteraction::default();
        }
        self.selected = index;
        self.airport_scroll.scroll_to_item(index);
        self.airport_bounds = MapBounds::from_points(
            airport
                .lines
                .iter()
                .flat_map(|line| [line.start, line.end])
                .chain(
                    airport
                        .fills
                        .iter()
                        .flat_map(|fill| fill.vertices.iter().copied()),
                ),
        );
        self.fit(cx);
    }

    fn reset_traffic_interaction(&mut self) {
        let mut layout = self.traffic_layout.borrow_mut();
        layout.label_offsets.clear();
        layout.labels.clear();
        layout.markers.clear();
        self.interaction = InstructorInteraction::default();
        self.map_press = None;
        self.label_drag = None;
    }

    fn fit(&mut self, cx: &mut Context<Self>) {
        self.camera = SectorCamera::default();
        self.cancel_map_press();
        self.dismiss_offscreen_pushback_target();
        cx.notify();
    }

    fn mouse_down_left(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.focus.focus(window);
        self.cancel_map_press();
        if self
            .interaction
            .pushback_selection(self.student.is_some())
            .is_some()
        {
            self.map_press = Some(MapPress {
                start: event.position,
                last_pan: None,
                aircraft: None,
            });
            return;
        }
        let layout = self.traffic_layout.borrow();
        match layout.hit_test(event.position) {
            Some(traffic::AircraftHit::Label(label)) => {
                let initial_offset = [
                    f32::from(label.bounds.origin.x - label.aircraft_center.x),
                    f32::from(label.bounds.origin.y - label.aircraft_center.y),
                ];
                self.label_drag = Some(traffic::LabelDrag::begin(
                    label.aircraft_id.clone(),
                    event.position,
                    initial_offset,
                ));
            }
            hit if self.airport_bounds.is_some() => {
                let aircraft = match hit {
                    Some(traffic::AircraftHit::Silhouette(id)) if self.student.is_none() => {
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

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        if !event.dragging() {
            self.cancel_map_press();
            return false;
        }
        if let Some(drag) = self.label_drag.as_mut() {
            let updated = drag
                .update(
                    event.position,
                    &mut self.traffic_layout.borrow_mut().label_offsets,
                )
                .is_some();
            if updated {
                cx.notify();
            }
            return true;
        }
        if let Some(press) = self.map_press.as_mut() {
            if press.last_pan.is_some()
                || traffic::crossed_drag_threshold(press.start, event.position)
            {
                let previous = press
                    .last_pan
                    .replace(event.position)
                    .unwrap_or(press.start);
                let delta = event.position - previous;
                self.camera.pan([delta.x.into(), delta.y.into()]);
                self.dismiss_offscreen_pushback_target();
                cx.notify();
            }
        }
        false
    }

    fn mouse_up_left(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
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
            if let traffic::LabelInteractionOutcome::Clicked(id) = drag.finish() {
                self.select_aircraft(Some(id), cx);
            }
        } else if let Some(press) = self.map_press.take() {
            if press.last_pan.is_none()
                && !traffic::crossed_drag_threshold(press.start, event.position)
                && !self.click_pushback_map(event.position, cx)
            {
                self.select_aircraft(press.aircraft, cx);
            }
        }
    }

    fn cancel_map_press(&mut self) {
        self.label_drag = None;
        self.map_press = None;
    }

    fn select_aircraft(&mut self, aircraft: Option<AircraftId>, cx: &mut Context<Self>) {
        // A session update can remove the aircraft between press and release.
        if let (Some(id), Some(session)) = (&aircraft, &self.session) {
            if !session
                .state
                .aircraft
                .iter()
                .any(|entry| &entry.aircraft_id == id)
            {
                return;
            }
        }
        if self.interaction.select(self.student.is_some(), aircraft) {
            cx.notify();
        }
    }

    fn zoom(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.airport_bounds.is_none() {
            return;
        }
        let bounds = self.canvas_bounds.get();
        let cursor = event.position - bounds.origin;
        let delta = f64::from(event.delta.pixel_delta(px(34.0)).y);
        self.camera.zoom(
            (delta * 0.005).exp(),
            [cursor.x.into(), cursor.y.into()],
            viewport(bounds),
        );
        self.dismiss_offscreen_pushback_target();
        cx.stop_propagation();
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.student, Some(StudentMode::JoinForm { .. })) {
            match event.keystroke.key.as_str() {
                "enter" => self.join_session(window, cx),
                "escape" => self.close_join_form(window, cx),
                _ => {}
            }
            return;
        }
        if self.student.is_some() && self.joined_student().is_none() {
            return;
        }

        let key = &event.keystroke;
        if key.key == "escape" && self.student.is_none() {
            self.cancel_map_press();
            if self.interaction.dismiss_pushback_target() || self.interaction.cancel_pushback() {
                cx.notify();
            } else if !self.dismiss_aircraft_menu(cx) {
                self.select_aircraft(None, cx);
            }
            return;
        }
        if self.airport_bounds.is_none()
            || key.modifiers.control
            || key.modifiers.platform
            || key.modifiers.alt
        {
            return;
        }
        if key.modifiers.shift {
            let offset = match key.key.as_str() {
                "left" => Some([30.0, 0.0]),
                "right" => Some([-30.0, 0.0]),
                "up" => Some([0.0, 30.0]),
                "down" => Some([0.0, -30.0]),
                _ => None,
            };
            if let Some(offset) = offset {
                self.camera.pan(offset);
                self.dismiss_offscreen_pushback_target();
                cx.notify();
                return;
            }
        }
        let factor = match key.key_char.as_deref().unwrap_or(&key.key) {
            "+" | "=" => 1.25,
            "-" => 0.8,
            _ => return,
        };
        let size = viewport(self.canvas_bounds.get());
        self.camera.zoom(factor, size.map(|axis| axis / 2.0), size);
        self.dismiss_offscreen_pushback_target();
        cx.notify();
    }
}

impl Render for SectorViewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root =
            div()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::key_down))
                .on_action(cx.listener(|viewer, _: &OpenSector, _, cx| viewer.open(cx)))
                .on_action(cx.listener(|viewer, _: &FitAirport, _, cx| viewer.fit(cx)))
                .on_action(cx.listener(|viewer, _: &NextAirport, _, cx| {
                    viewer.select(viewer.selected + 1, cx)
                }))
                .on_action(cx.listener(|viewer, _: &PreviousAirport, _, cx| {
                    if viewer.selected > 0 {
                        viewer.select(viewer.selected - 1, cx);
                    }
                }))
                .on_action(|_: &CloseWindow, window, _| window.remove_window())
                .flex()
                .flex_col()
                .size_full()
                .bg(rgb(MAP))
                .text_sm()
                .text_color(rgb(TEXT));

        if let Some(join_screen) = self.render_join_screen(cx) {
            return root.child(join_screen);
        }

        let sector = self.sector.as_ref().map(|(_, sector)| Arc::clone(sector));
        let selected = self.selected;
        let airport = selected_airport(self.sector.as_ref(), selected);
        let is_student = self.student.is_some();
        let anchor_file = airport
            .filter(|_| !is_student)
            .map(|airport| &airport.anchors);
        let anchors = visible_anchors(airport, is_student);
        let anchors_visible = !anchors.is_empty();
        let has_pushback_anchors = anchors.iter().any(supports_pushback);
        let anchor_error = anchor_file
            .and_then(|file| file.as_ref().err())
            .map(ToString::to_string);
        let map_bounds = self.airport_bounds;
        let canvas_bounds = Rc::clone(&self.canvas_bounds);
        let overlay_viewer = (self.interaction.menu_anchor.is_some()
            || self.interaction.has_pushback_target())
        .then(|| cx.entity_id());
        let picking_pushback = self.interaction.pushback_selection(is_student).is_some();
        let anchor_paint_mode = if picking_pushback {
            AnchorPaintMode::PickingPushback {
                selected_target: self.interaction.pushback_target_index(),
            }
        } else {
            AnchorPaintMode::Normal
        };
        let traffic_layout = Rc::clone(&self.traffic_layout);
        let selected_aircraft = if is_student {
            None
        } else {
            self.interaction.selected_aircraft.clone()
        };
        let camera = self.camera;
        let traffic_source = if let Some(session) = &self.session {
            Some(TrafficSource::Session(Arc::clone(session)))
        } else if !is_student {
            self.scenario
                .as_ref()
                .map(|scenario| TrafficSource::Scenario(Arc::clone(scenario)))
        } else {
            None
        };
        let map = canvas(
            move |bounds, window, _| {
                let previous = canvas_bounds.replace(bounds);
                if let Some(viewer) = overlay_viewer.filter(|_| previous != bounds) {
                    window.on_next_frame(move |_, cx| cx.notify(viewer));
                }
            },
            move |bounds, _, window, cx| {
                let mut traffic_layout = traffic_layout.borrow_mut();
                traffic_layout.labels.clear();
                traffic_layout.markers.clear();
                if let (Some(sector), Some(map_bounds)) = (&sector, map_bounds) {
                    let airport = &sector.airports[selected];
                    let transform = camera.layout(map_bounds, viewport(bounds));
                    let project = |position| project_map_point(transform, bounds.origin, position);
                    let anchors = visible_anchors(Some(airport), is_student);
                    paint_airport(
                        airport,
                        anchors,
                        anchor_paint_mode,
                        project,
                        bounds,
                        window,
                        cx,
                    );
                    if let Some(source) = &traffic_source {
                        let (required_airport, aircraft) = match source {
                            TrafficSource::Session(session) => (
                                session.state.airport_icao.as_deref(),
                                session.state.aircraft.as_slice(),
                            ),
                            TrafficSource::Scenario(scenario) => (
                                Some(scenario.airport_icao.as_str()),
                                scenario.aircraft.as_slice(),
                            ),
                        };
                        let traffic =
                            traffic::build_render_items(required_airport, airport, aircraft);
                        paint_aircraft(
                            traffic,
                            &mut traffic_layout,
                            selected_aircraft.as_ref(),
                            transform,
                            bounds,
                            window,
                            cx,
                        );
                    }
                }
            },
        )
        .size_full();

        let sidebar = self.sector.as_ref().map(|(_, sector)| {
            div()
                .flex()
                .flex_col()
                .w(px(132.0))
                .flex_shrink_0()
                .bg(rgb(PANEL))
                .border_r_1()
                .border_color(rgb(BORDER))
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("AIRPORTS"),
                )
                .child(
                    div()
                        .id("airports")
                        .min_h_0()
                        .track_scroll(&self.airport_scroll)
                        .overflow_y_scroll()
                        .children(sector.airports.iter().enumerate().map(|(index, airport)| {
                            div()
                                .id(index)
                                .px_3()
                                .py_1()
                                .text_sm()
                                .cursor_pointer()
                                .when(index == selected, |row| row.bg(rgb(SELECTED)))
                                .hover(|row| row.bg(rgb(0x303a37)))
                                .child(airport.id.clone())
                                .on_click(
                                    cx.listener(move |viewer, _, _, cx| viewer.select(index, cx)),
                                )
                        })),
                )
        });

        let can_join = !self.busy && !self.hosting && self.host.is_none() && self.student.is_none();
        let can_host = self.sector.is_some() && can_join;
        let toolbar = div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .h(px(43.0))
            .flex_shrink_0()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .when(
                self.student.is_none() && self.host.is_none() && !self.hosting,
                |toolbar| {
                    toolbar.child(
                        toolbar_button("open-sector", "Open Sector…")
                            .when(!self.can_open(), |button| button.text_color(rgb(MUTED)))
                            .when(self.can_open(), |button| {
                                button.on_click(cx.listener(|viewer, _, _, cx| viewer.open(cx)))
                            }),
                    )
                },
            )
            .when_some(self.sector.as_ref(), |toolbar, (name, _)| {
                toolbar
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(MUTED))
                            .child(name.clone()),
                    )
                    .child(
                        toolbar_button("fit", "Fit Airport")
                            .on_click(cx.listener(|viewer, _, _, cx| viewer.fit(cx))),
                    )
                    .when(self.student.is_none(), |toolbar| {
                        toolbar.child(
                            toolbar_button(
                                "host-session",
                                if self.hosting {
                                    "Starting…"
                                } else if self.host.is_some() {
                                    "Hosting"
                                } else {
                                    "Host Session"
                                },
                            )
                            .when(!can_host, |button| button.text_color(rgb(MUTED)))
                            .when(can_host, |button| {
                                button.on_click(
                                    cx.listener(|viewer, _, _, cx| viewer.host_session(cx)),
                                )
                            }),
                        )
                    })
            })
            .when(can_join, |toolbar| {
                toolbar.child(toolbar_button("join-student", "Join as Student").on_click(
                    cx.listener(|viewer, _, window, cx| viewer.show_join_form(window, cx)),
                ))
            });

        root
            .child(toolbar)
            .when(
                self.sector.is_some()
                    && self.student.is_none()
                    && self.host.is_none()
                    && !self.hosting,
                |root| root.child(self.render_scenario_row(cx)),
            )
            .when_some(self.host.as_ref(), |root, info| {
                let address = info.address.clone();
                let join_string = info.join_string.clone();
                let summary = session_summary(
                    self.session.as_deref(),
                    self.ws_connected,
                    self.ws_task.is_some(),
                );
                root.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .flex_shrink_0()
                        .bg(rgb(PANEL))
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .child(div().text_color(rgb(MUTED)).child("HOSTING"))
                        .child(div().text_color(rgb(MUTED)).child(summary))
                        .child(div().child(info.address.clone()))
                        .child(
                            toolbar_button("copy-address", "Copy Address").on_click(cx.listener(
                                move |_, _, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        address.clone(),
                                    ));
                                },
                            )),
                        )
                        .child(div().text_color(rgb(MUTED)).child("Student join:"))
                        .child(div().child(info.join_string.clone()))
                        .child(
                            toolbar_button("copy-join", "Copy Join String").on_click(cx.listener(
                                move |_, _, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        join_string.clone(),
                                    ));
                                },
                            )),
                        ),
                )
            })
            .when_some(self.joined_student(), |root, admission| {
                let summary = session_summary(
                    self.session.as_deref(),
                    self.ws_connected,
                    self.ws_task.is_some(),
                );
                root.child(
                    div()
                        .px_3()
                        .py_2()
                        .flex_shrink_0()
                        .bg(rgb(PANEL))
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "Joined as Student · {} · {}",
                            admission.sector_name, summary
                        )),
                )
            })
            .children(
                self.error
                    .as_deref()
                    .or(anchor_error.as_deref())
                    .map(error_banner),
            )
            .child(
                div().flex().flex_1().min_h_0().children(sidebar).child(
                    div()
                        .id("airport-map")
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down_left))
                        .when(!is_student, |map| {
                            map.on_mouse_down(MouseButton::Right, cx.listener(Self::open_aircraft_menu))
                        })
                        .when(picking_pushback, |map| {
                            map.on_mouse_down_out(cx.listener(|viewer, _, _, cx| {
                                if viewer.interaction.cancel_pushback() {
                                    cx.notify();
                                }
                            }))
                        })
                        .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up_left))
                        .on_mouse_up_out(MouseButton::Left, cx.listener(|viewer, _, _, _| viewer.cancel_map_press()))
                        .on_mouse_move(cx.listener(move |viewer, event, _, cx| {
                            let dragging_label = viewer.mouse_move(event, cx);
                            if !dragging_label && anchors_visible && !event.dragging() {
                                cx.notify();
                            }
                        }))
                        .when(anchors_visible, |map| {
                            map.on_hover(cx.listener(|_, _, _, cx| cx.notify()))
                        })
                        .on_scroll_wheel(cx.listener(Self::zoom))
                        .child(map)
                        .when_some(airport, |map, airport| {
                            map.child(div().absolute().top_3().left_4().child(airport.id.clone()))
                                .child(
                                    div()
                                        .absolute()
                                        .top_3()
                                        .right_4()
                                        .text_color(rgb(MUTED))
                                        .child("↑ N"),
                                )
                        })
                        .when(self.sector.is_none(), |map| {
                            map.child(
                                div().absolute().inset_0().flex().items_center().justify_center()
                                    .text_color(rgb(MUTED))
                                    .child("Choose a local Aurora .isc file to view its airport layout."),
                            )
                        })
                        .children(self.render_aircraft_menu(cx))
                        .children(self.render_pushback_headings(airport, cx)),
                ),
            )
            .when(self.sector.is_some(), |root| {
                root.child(
                    div()
                        .px_3()
                        .py_1()
                        .flex_shrink_0()
                        .bg(rgb(PANEL))
                        .border_t_1()
                        .border_color(rgb(BORDER))
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child(status_bar_hint(is_student))
                        .children(
                            picking_prompt(
                                is_student,
                                &self.interaction.mode,
                                has_pushback_anchors,
                            )
                            .map(|prompt| div().text_color(rgb(AIRCRAFT_SELECTED)).child(prompt)),
                        ),
                )
            })
    }
}

fn apply_viewer_event(
    session: &mut Option<Arc<CachedSession>>,
    interaction: &mut InstructorInteraction,
    error: &mut Option<String>,
    event: ServerEvent,
) -> (bool, Option<String>) {
    match event {
        ServerEvent::SessionState(snapshot) => {
            interaction.retain_selection(&snapshot.aircraft);
            let airport = snapshot.airport_icao.clone();
            if let Some(existing) = session.as_mut() {
                Arc::make_mut(existing).state = *snapshot;
            } else {
                *session = Some(Arc::new(CachedSession::from_snapshot(*snapshot)));
            }
            (true, airport)
        }
        ServerEvent::CommandRejected(rejected) => {
            *error = Some(format!("Command rejected: {}", rejected.message));
            (true, None)
        }
        ServerEvent::Hello(_) | ServerEvent::SystemNotice(_) => (false, None),
        other => {
            let Some(existing) = session.as_mut() else {
                return (false, None);
            };
            let changed = Arc::make_mut(existing).apply_event(&other);
            if changed && matches!(other, ServerEvent::AircraftRemoved(_)) {
                interaction.retain_selection(&existing.state.aircraft);
            }
            (changed, None)
        }
    }
}

#[must_use]
const fn status_bar_hint(is_student: bool) -> &'static str {
    if is_student {
        "Drag labels to reposition · Drag to pan · Scroll to zoom"
    } else {
        "Left-click aircraft to select · Right-click aircraft for actions · Drag labels to reposition · Click anchors to append route · Drag to pan · Scroll to zoom"
    }
}

#[must_use]
const fn picking_prompt(
    is_student: bool,
    mode: &InteractionMode,
    has_pushback_anchors: bool,
) -> Option<&'static str> {
    if is_student {
        return None;
    }
    match mode {
        InteractionMode::Idle => None,
        InteractionMode::PickPushback {
            target: Some(_), ..
        } => Some("Choose a pushback heading · Esc to cancel"),
        InteractionMode::PickPushback { .. } if !has_pushback_anchors => {
            Some("No pushback anchors for this airport · Esc to cancel")
        }
        InteractionMode::PickPushback {
            with_startup: false,
            ..
        } => Some("Click a pushback anchor · Esc to cancel"),
        InteractionMode::PickPushback {
            with_startup: true, ..
        } => Some("Click a pushback anchor for pushback and startup · Esc to cancel"),
        InteractionMode::PickRoute => Some("Click anchors to append route · Esc to cancel"),
    }
}

#[must_use]
fn session_summary(
    session: Option<&CachedSession>,
    connected: bool,
    connecting: bool,
) -> SharedString {
    if let Some(session) = session {
        let count = session.state.aircraft.len();
        return match session.state.airport_icao.as_deref() {
            Some(icao) if !icao.is_empty() => format!("{icao} · {count} aircraft").into(),
            _ => format!("{count} aircraft").into(),
        };
    }
    if connected || connecting {
        SharedString::new_static("Connecting…")
    } else {
        SharedString::new_static("Disconnected")
    }
}

fn error_banner(error: &str) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .max_h(px(84.0))
        .id("load-error")
        .overflow_y_scroll()
        .px_3()
        .py_2()
        .bg(rgb(0x332121))
        .text_color(rgb(0xffc9bd))
        .child(error.to_owned())
}

fn toolbar_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .bg(rgb(0x252a2b))
        .border_1()
        .border_color(rgb(BORDER))
        .hover(|button| button.bg(rgb(0x343b3b)))
        .cursor_pointer()
        .child(label)
}

fn viewport(bounds: Bounds<Pixels>) -> [f64; 2] {
    [bounds.size.width.into(), bounds.size.height.into()]
}

#[must_use]
fn project_map_point(
    transform: SectorTransform,
    origin: Point<Pixels>,
    position: [f64; 2],
) -> Point<Pixels> {
    let [x, y] = transform.project(position);
    origin + point(px(x as f32), px(y as f32))
}

fn paint_airport(
    airport: &Airport,
    anchors: &[Anchor],
    anchor_mode: AnchorPaintMode,
    project: impl Fn([f64; 2]) -> Point<Pixels> + Copy,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    // Fills share the same transform as the linework and are painted beneath it.
    for fill in &airport.fills {
        if let Some((first, rest)) = fill.vertices.split_first() {
            let mut path = PathBuilder::fill();
            path.move_to(project(*first));
            for vertex in rest {
                path.line_to(project(*vertex));
            }
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(fill.color));
            }
        }
    }

    // Batch equal styles without heap-heavy BTreeMap nodes (there are at most 5 styles),
    // culling lines whose bounding boxes lie completely outside the viewport.
    let left = bounds.left();
    let right = bounds.right();
    let top = bounds.top();
    let bottom = bounds.bottom();
    let mut paths: Vec<((bool, u32), PathBuilder)> = Vec::with_capacity(6);
    for line in &airport.lines {
        let start = project(line.start);
        let end = project(line.end);
        if (start.x < left && end.x < left)
            || (start.x > right && end.x > right)
            || (start.y < top && end.y < top)
            || (start.y > bottom && end.y > bottom)
        {
            continue;
        }
        let key = (line.runway, line.color);
        let index = paths.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
            let index = paths.len();
            paths.push((
                key,
                PathBuilder::stroke(px(if line.runway { 1.35 } else { 0.9 })),
            ));
            index
        });
        let path = &mut paths[index].1;
        path.move_to(start);
        path.line_to(end);
    }
    paths.sort_unstable_by_key(|(key, _)| *key);
    for ((_, color), path) in paths {
        if let Ok(path) = path.build() {
            window.paint_path(path, rgb(color));
        }
    }
    paint_labels(airport, anchors, project, bounds, window, cx);
    if !anchors.is_empty() {
        paint_anchors(anchors, anchor_mode, project, bounds, window, cx);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchorPaintMode {
    Normal,
    PickingPushback { selected_target: Option<usize> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchorMarkerShape {
    Circle,
    Diamond,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AnchorVisual {
    color_rgb: u32,
    shape: AnchorMarkerShape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AnchorMarkerStyle {
    shape: AnchorMarkerShape,
    color_rgb: u32,
    stroke_rgb: u32,
    enlarged: bool,
}

#[must_use]
fn anchor_marker_style(
    anchor: &Anchor,
    mode: AnchorPaintMode,
    emphasized: bool,
) -> AnchorMarkerStyle {
    let visual = classify_anchor_visual(anchor);
    let (color_rgb, stroke_rgb, enlarged) = match mode {
        AnchorPaintMode::Normal => {
            if emphasized {
                (ANCHOR_HOVERED, MAP, true)
            } else {
                (visual.color_rgb, MAP, false)
            }
        }
        AnchorPaintMode::PickingPushback { .. } => {
            if supports_pushback(anchor) {
                if emphasized {
                    (ANCHOR_HOVERED, TEXT, true)
                } else {
                    (ANCHOR_HOVERED, MAP, false)
                }
            } else {
                (ANCHOR_DIMMED, MAP, false)
            }
        }
    };
    AnchorMarkerStyle {
        shape: visual.shape,
        color_rgb,
        stroke_rgb,
        enlarged,
    }
}

#[must_use]
fn selected_airport(
    sector: Option<&(SharedString, Arc<Sector>)>,
    selected: usize,
) -> Option<&Airport> {
    sector.and_then(|(_, sector)| sector.airports.get(selected))
}

#[must_use]
fn visible_anchors(airport: Option<&Airport>, is_student: bool) -> &[Anchor] {
    if is_student {
        return &[];
    }
    airport
        .and_then(|airport| airport.anchors.as_deref().ok())
        .unwrap_or_default()
}

#[must_use]
fn classify_anchor_visual(anchor: &Anchor) -> AnchorVisual {
    let has_pushback = supports_pushback(anchor);
    let color_rgb = match anchor.speed_class {
        AnchorSpeedClass::Standard => ANCHOR_STANDARD,
        AnchorSpeedClass::Main => ANCHOR_MAIN,
    };
    let shape = if has_pushback {
        AnchorMarkerShape::Diamond
    } else {
        AnchorMarkerShape::Circle
    };
    AnchorVisual { color_rgb, shape }
}

#[must_use]
fn anchor_tooltip(anchor: &Anchor) -> String {
    let mut headings = Vec::with_capacity(anchor.capabilities.len());
    headings.extend(pushback_headings(anchor));
    headings.sort_unstable();

    let extra_len = if headings.is_empty() {
        0
    } else {
        " · ".len() + headings.len() * ("000°".len() + " / ".len())
    } + if anchor.speed_class == AnchorSpeedClass::Main {
        " · 30 kt".len()
    } else {
        0
    };
    let mut text = String::with_capacity(anchor.id.len() + extra_len);
    text.push_str(&anchor.id);
    if !headings.is_empty() {
        text.push_str(" · ");
        for (index, heading) in headings.iter().enumerate() {
            if index > 0 {
                text.push_str(" / ");
            }
            let _ = write!(text, "{heading:03}°");
        }
    }
    if anchor.speed_class == AnchorSpeedClass::Main {
        text.push_str(" · 30 kt");
    }
    text
}

fn paint_aircraft<'a>(
    traffic: impl Iterator<Item = traffic::TrafficRenderItem<'a>>,
    layout: &mut traffic::TrafficLayout,
    selected_aircraft: Option<&AircraftId>,
    transform: SectorTransform,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let font = window.text_style().font();
    let shape = |text: String, font_size: Pixels, text_color: gpui::Rgba| {
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color: text_color.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(text.into(), font_size, &[run], None)
    };

    struct PreparedAircraft<'a> {
        item: traffic::TrafficRenderItem<'a>,
        center: Point<Pixels>,
        vertices: [Point<Pixels>; silhouettes::SILHOUETTE_VERTEX_COUNT],
        vertex_count: usize,
        silhouette_bounds: Bounds<Pixels>,
        color: gpui::Rgba,
        top: gpui::ShapedLine,
        bottom: Option<gpui::ShapedLine>,
        dimensions: Size<Pixels>,
        label: Option<Bounds<Pixels>>,
    }

    let mut prepared: Vec<PreparedAircraft<'a>> = traffic
        .filter_map(|item| {
            let projected = silhouettes::project(
                item.aircraft_model(),
                item.position_m,
                item.heading_deg(),
                transform,
            );
            let mut vertices = [Point::default(); silhouettes::SILHOUETTE_VERTEX_COUNT];
            let projected_vertices = projected.vertices();
            let vertex_count = projected_vertices.len();
            for (slot, &[x, y]) in vertices.iter_mut().zip(projected_vertices) {
                *slot = bounds.origin + point(px(x as f32), px(y as f32));
            }
            let silhouette_bounds = polygon_bounds(&vertices[..vertex_count], px(1.0));
            if !bounds.intersects(&silhouette_bounds) {
                return None;
            }
            let [cx_px, cy_px] = transform.project(item.position_m);
            let center = bounds.origin + point(px(cx_px as f32), px(cy_px as f32));
            let color = rgb(item.accent_rgb);
            let (first_line, second_line) = item.label_lines();
            let top = shape(first_line, px(traffic::LABEL_PRIMARY_FONT_PX), color);
            let bottom = (!second_line.is_empty())
                .then(|| shape(second_line, px(traffic::LABEL_SECONDARY_FONT_PX), rgb(TEXT)));
            let text_width = bottom
                .as_ref()
                .map_or(top.width, |line| top.width.max(line.width));
            let dimensions = traffic::label_box_dimensions(text_width, bottom.is_some());
            Some(PreparedAircraft {
                item,
                center,
                vertices,
                vertex_count,
                silhouette_bounds,
                color,
                top,
                bottom,
                dimensions,
                label: None,
            })
        })
        .collect();
    if prepared.is_empty() {
        return;
    }

    let mut occupied = Vec::with_capacity(prepared.len() * 2);
    occupied.extend(prepared.iter().map(|entry| entry.silhouette_bounds));

    // Place user-positioned labels first so auto-placed labels stay clear of them.
    if !layout.label_offsets.is_empty() {
        for entry in &mut prepared {
            if let Some(offset) = layout.label_offsets.get(entry.item.aircraft_id()) {
                if let Some(label) = traffic::placed_label_from_offset(
                    entry.center,
                    offset,
                    entry.dimensions,
                    bounds,
                ) {
                    occupied.push(label);
                    entry.label = Some(label);
                }
            }
        }
    }
    for entry in &mut prepared {
        if entry.label.is_none() {
            if let Some(label) = traffic::default_label_placement(
                entry.silhouette_bounds,
                entry.dimensions,
                px(traffic::LABEL_DEFAULT_GAP_PX),
                bounds,
                &occupied,
            ) {
                occupied.push(label);
                entry.label = Some(label);
            }
        }
    }

    // 1. Paint all leader lines beneath silhouettes and label boxes in a single stroke batch.
    let mut leaders = PathBuilder::stroke(px(1.0));
    let mut has_leaders = false;
    for entry in &prepared {
        if let Some(label) = entry.label {
            if let Some((start, end)) = traffic::leader_line_endpoints(entry.center, label) {
                leaders.move_to(start);
                leaders.line_to(end);
                has_leaders = true;
            }
        }
    }
    if has_leaders {
        if let Ok(path) = leaders.build() {
            window.paint_path(path, gpui::rgba(0xa3ad_aac8));
        }
    }

    // Paint the halo below all markers so it does not hide nearby traffic.
    if let Some(selected) = selected_aircraft
        .and_then(|id| prepared.iter().find(|entry| entry.item.aircraft_id() == id))
    {
        let radius = selected.vertices[..selected.vertex_count]
            .iter()
            .map(|vertex| {
                let delta = *vertex - selected.center;
                f32::from(delta.x).hypot(delta.y.into())
            })
            .fold(0.0_f32, f32::max);
        let radius = px((radius + 5.0).max(14.0));
        window.paint_quad(
            fill(dot_bounds(selected.center, radius), gpui::rgba(0x71da_a166))
                .corner_radii(radius)
                .border_widths(px(1.5))
                .border_color(rgb(AIRCRAFT_SELECTED)),
        );
    }

    // 2. Paint aircraft silhouettes / zoomed-out pentagons on top of leader lines.
    layout.markers.reserve(prepared.len());
    for entry in &prepared {
        paint_closed_polygon(
            &entry.vertices[..entry.vertex_count],
            entry.color,
            rgb(MAP),
            px(1.0),
            window,
        );
        layout.markers.push(traffic::RenderedAircraftMarker {
            aircraft_id: entry.item.aircraft_id().clone(),
            bounds: entry.silhouette_bounds,
            vertices: entry.vertices,
            vertex_count: entry.vertex_count,
        });
    }

    // 3. Paint aircraft labels on top and record hit areas in paint order.
    let primary_line_height = px(traffic::LABEL_PRIMARY_LINE_HEIGHT_PX);
    let secondary_line_height = px(traffic::LABEL_SECONDARY_LINE_HEIGHT_PX);
    let secondary_y_offset = px(traffic::LABEL_PRIMARY_LINE_HEIGHT_PX + traffic::LABEL_LINE_GAP_PX);
    layout.labels.reserve(prepared.len());
    for entry in prepared {
        let Some(label) = entry.label else {
            continue;
        };
        window.paint_quad(
            fill(label, gpui::rgba(0x171a_1bf2))
                .border_widths(px(1.0))
                .border_color(rgb(BORDER)),
        );
        window.paint_quad(fill(
            Bounds::new(
                label.origin + point(px(1.0), px(1.0)),
                size(
                    px(traffic::LABEL_ACCENT_WIDTH_PX),
                    label.size.height - px(2.0),
                ),
            ),
            entry.color,
        ));
        let text_origin = label.origin
            + point(
                px(traffic::LABEL_TEXT_LEFT_INSET_PX),
                px(traffic::LABEL_TEXT_VERTICAL_PAD_PX),
            );
        let _ = entry
            .top
            .paint(text_origin, primary_line_height, window, cx);
        if let Some(bottom) = entry.bottom {
            let _ = bottom.paint(
                text_origin + point(px(0.0), secondary_y_offset),
                secondary_line_height,
                window,
                cx,
            );
        }
        layout.labels.push(traffic::RenderedAircraftLabel {
            aircraft_id: entry.item.aircraft_id().clone(),
            aircraft_center: entry.center,
            bounds: label,
        });
    }
}

fn paint_anchors(
    anchors: &[Anchor],
    mode: AnchorPaintMode,
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let hovered = match mode {
        AnchorPaintMode::Normal => map_anchor_at(
            anchors,
            &project,
            window.mouse_position(),
            bounds,
            AnchorFilter::All,
        ),
        AnchorPaintMode::PickingPushback {
            selected_target: None,
        } => map_anchor_at(
            anchors,
            &project,
            window.mouse_position(),
            bounds,
            AnchorFilter::PushbackOnly,
        ),
        // Suppress map hover detection and tooltips while the heading popover is open.
        AnchorPaintMode::PickingPushback {
            selected_target: Some(_),
        } => None,
    };

    let mut paint_one = |anchor: &Anchor, emphasized: bool| {
        let center = project(anchor.position);
        if bounds.contains(&center) {
            paint_anchor_marker(
                center,
                anchor_marker_style(anchor, mode, emphasized),
                window,
            );
        }
    };

    match mode {
        AnchorPaintMode::Normal => {
            for anchor in anchors {
                paint_one(anchor, false);
            }
        }
        AnchorPaintMode::PickingPushback { .. } => {
            // Paint dimmed non-pushback anchors first so highlighted targets always stay on top.
            for anchor in anchors.iter().filter(|anchor| !supports_pushback(anchor)) {
                paint_one(anchor, false);
            }
            for anchor in anchors.iter().filter(|anchor| supports_pushback(anchor)) {
                paint_one(anchor, false);
            }
        }
    }

    if let AnchorPaintMode::PickingPushback {
        selected_target: Some(index),
    } = mode
    {
        if let Some(anchor) = anchors.get(index) {
            paint_one(anchor, true);
        }
    }

    if let Some(anchor) = hovered.and_then(|index| anchors.get(index)) {
        let center = project(anchor.position);
        paint_anchor_marker(center, anchor_marker_style(anchor, mode, true), window);

        let tooltip = anchor_tooltip(anchor);
        let run = TextRun {
            len: tooltip.len(),
            font: window.text_style().font(),
            color: rgb(ANCHOR_HOVERED).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = window
            .text_system()
            .shape_line(tooltip.into(), px(12.0), &[run], None);
        let height = px(22.0);
        let dimensions = size(text.width + px(12.0), height);
        if let Some(label) = label_placement(center, dimensions, px(10.0), bounds, &[]) {
            window.paint_quad(
                fill(label, rgb(PANEL))
                    .corner_radii(px(4.0))
                    .border_widths(px(1.0))
                    .border_color(rgb(ANCHOR_HOVERED)),
            );
            let _ = text.paint(label.origin + point(px(6.0), px(0.0)), height, window, cx);
        }
    }
}

fn paint_anchor_marker(center: Point<Pixels>, style: AnchorMarkerStyle, window: &mut Window) {
    match style.shape {
        AnchorMarkerShape::Circle => {
            let radius = px(if style.enlarged {
                ANCHOR_HOVERED_RADIUS
            } else {
                ANCHOR_RADIUS
            });
            paint_anchor_dot(center, radius, style.color_rgb, style.stroke_rgb, window);
        }
        AnchorMarkerShape::Diamond => {
            let radius = px(if style.enlarged {
                ANCHOR_HOVERED_DIAMOND_RADIUS
            } else {
                ANCHOR_DIAMOND_RADIUS
            });
            let diamond = [
                center + point(px(0.0), -radius),
                center + point(radius, px(0.0)),
                center + point(px(0.0), radius),
                center + point(-radius, px(0.0)),
            ];
            let stroke_width = px(if style.stroke_rgb == TEXT { 1.5 } else { 1.0 });
            paint_closed_polygon(
                &diamond,
                rgb(style.color_rgb),
                rgb(style.stroke_rgb),
                stroke_width,
                window,
            );
        }
    }
}

fn paint_closed_polygon(
    points: &[Point<Pixels>],
    fill_color: gpui::Rgba,
    stroke_color: gpui::Rgba,
    stroke_width: Pixels,
    window: &mut Window,
) {
    let Some((&first, rest)) = points.split_first() else {
        return;
    };
    let mut fill_path = PathBuilder::fill();
    fill_path.move_to(first);
    for &vertex in rest {
        fill_path.line_to(vertex);
    }
    fill_path.close();
    if let Ok(path) = fill_path.build() {
        window.paint_path(path, fill_color);
    }

    let mut stroke_path = PathBuilder::stroke(stroke_width);
    stroke_path.move_to(first);
    for &vertex in rest {
        stroke_path.line_to(vertex);
    }
    stroke_path.close();
    if let Ok(path) = stroke_path.build() {
        window.paint_path(path, stroke_color);
    }
}

#[must_use]
fn polygon_bounds(points: &[Point<Pixels>], padding: Pixels) -> Bounds<Pixels> {
    let Some((&first, rest)) = points.split_first() else {
        return Bounds::default();
    };
    let mut min_x = first.x;
    let mut max_x = first.x;
    let mut min_y = first.y;
    let mut max_y = first.y;
    for &vertex in rest {
        min_x = min_x.min(vertex.x);
        max_x = max_x.max(vertex.x);
        min_y = min_y.min(vertex.y);
        max_y = max_y.max(vertex.y);
    }
    Bounds::new(
        point(min_x - padding, min_y - padding),
        size(
            (max_x - min_x) + padding * 2.0,
            (max_y - min_y) + padding * 2.0,
        ),
    )
}

fn paint_anchor_dot(
    center: Point<Pixels>,
    radius: Pixels,
    color: u32,
    stroke: u32,
    window: &mut Window,
) {
    window.paint_quad(
        fill(dot_bounds(center, radius), rgb(color))
            .corner_radii(radius)
            .border_widths(px(1.0))
            .border_color(rgb(stroke)),
    );
}

fn dot_bounds(center: Point<Pixels>, radius: Pixels) -> Bounds<Pixels> {
    let diameter = radius * 2.0;
    Bounds::new(center - point(radius, radius), size(diameter, diameter))
}

fn hovered_anchor(
    centers: impl Iterator<Item = (usize, Point<Pixels>)>,
    cursor: Point<Pixels>,
    bounds: Bounds<Pixels>,
) -> Option<usize> {
    if !bounds.contains(&cursor) {
        return None;
    }
    centers
        .filter(|(_, center)| bounds.contains(center))
        .filter_map(|(index, center)| {
            let delta = center - cursor;
            let distance = f64::from(delta.x).powi(2) + f64::from(delta.y).powi(2);
            (distance <= 9.0_f64.powi(2)).then_some((index, distance))
        })
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(index, _)| index)
}

fn paint_labels(
    airport: &Airport,
    anchors: &[Anchor],
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let font = window.text_style().font();
    let mut occupied: Vec<_> = anchors
        .iter()
        .filter_map(|anchor| {
            let center = project(anchor.position);
            if !bounds.contains(&center) {
                return None;
            }
            let radius = match classify_anchor_visual(anchor).shape {
                AnchorMarkerShape::Circle => ANCHOR_RADIUS,
                AnchorMarkerShape::Diamond => ANCHOR_DIAMOND_RADIUS,
            };
            Some(dot_bounds(center, px(radius)))
        })
        .collect();
    // Give the threshold designators first choice of space at every zoom level.
    for kind in [LabelKind::Runway, LabelKind::Stand] {
        let runway = kind == LabelKind::Runway;
        let font_size = px(if runway { 13.0 } else { 10.0 });
        let height = font_size + px(4.0);
        let color = rgb(if runway { 0xf0f1ed } else { 0xe0ce9c });
        for label in airport.labels.iter().filter(|label| label.kind == kind) {
            let anchor = project(label.position);
            if !bounds.contains(&anchor) {
                continue;
            }
            let run = TextRun {
                len: label.text.len(),
                font: font.clone(),
                color: color.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let text =
                window
                    .text_system()
                    .shape_line(label.text.clone().into(), font_size, &[run], None);
            let gap = px(match (runway, anchors.is_empty()) {
                (true, _) => 8.0,
                (false, true) => 4.0,
                (false, false) => ANCHOR_RADIUS + 1.0,
            });
            let dimensions = size(text.width + px(6.0), height);
            let Some(label_bounds) = label_placement(anchor, dimensions, gap, bounds, &occupied)
            else {
                continue;
            };
            occupied.push(label_bounds);
            if !runway
                && !occupied
                    .iter()
                    .any(|label_bounds| label_bounds.contains(&anchor))
            {
                window.paint_quad(fill(
                    Bounds::new(anchor - point(px(1.0), px(1.0)), size(px(2.0), px(2.0))),
                    color,
                ));
            }
            window.paint_quad(fill(label_bounds, gpui::rgba(0x0a0b0be8)));
            let _ = text.paint(
                label_bounds.origin + point(px(3.0), px(0.0)),
                height,
                window,
                cx,
            );
        }
    }
}

fn label_placement(
    anchor: Point<Pixels>,
    dimensions: Size<Pixels>,
    gap: Pixels,
    map: Bounds<Pixels>,
    occupied: &[Bounds<Pixels>],
) -> Option<Bounds<Pixels>> {
    if dimensions.height > map.size.height || dimensions.width > map.size.width {
        return None;
    }
    let vertical_margin = dimensions.height / 2.0;
    let y = anchor.y.clamp(
        map.origin.y + vertical_margin,
        map.bottom_right().y - vertical_margin,
    ) - vertical_margin;
    [anchor.x + gap, anchor.x - gap - dimensions.width]
        .into_iter()
        .map(|x| Bounds::new(point(x, y), dimensions))
        .find(|candidate| {
            map.contains(&candidate.origin)
                && map.contains(&candidate.bottom_right())
                && !occupied.iter().any(|other| candidate.intersects(other))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use atc_shared::{
        ids::{ConnectionId, SectorId, SessionHash},
        protocol::{CommandRejectedPayload, HelloPayload, SessionUpdatedPayload},
        role::Role,
        session::{SessionState, SessionStatus},
        AnchorCapability,
    };
    use time::OffsetDateTime;

    #[test]
    fn hover_picks_the_closest_visible_anchor_and_clears_off_target() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let centers = [
            point(px(20.), px(20.)),
            point(px(27.), px(20.)),
            point(px(-1.), px(40.)),
        ];
        let hit = |x, y| hovered_anchor(centers.into_iter().enumerate(), point(px(x), px(y)), map);
        assert_eq!(hit(26., 20.), Some(1));
        assert_eq!(hit(20., 20.), Some(0));
        assert_eq!(hit(60., 60.), None);
        assert_eq!(hit(1., 40.), None);
    }

    #[test]
    fn labels_fit_on_either_side_and_never_overlap() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let anchor = point(px(65.), px(25.));
        let dimensions = size(px(24.), px(12.));
        let pick = |occupied: &[Bounds<Pixels>]| {
            label_placement(anchor, dimensions, px(4.), map, occupied)
        };
        let right = pick(&[]).unwrap();
        assert_eq!(right.origin.x, px(69.));
        let left = pick(&[right]).unwrap();
        assert_eq!(left.origin.x, px(37.));
        assert!(pick(&[right, left]).is_none());
        let edge = point(px(96.), px(25.));
        assert_eq!(
            label_placement(edge, dimensions, px(4.), map, &[])
                .unwrap()
                .origin
                .x,
            px(68.)
        );
        let top = point(px(20.), px(1.));
        let top_label = label_placement(top, dimensions, px(4.), map, &[]).unwrap();
        assert_eq!(top_label.origin.y, px(0.));
        let bottom = point(px(20.), px(99.));
        let bottom_label = label_placement(bottom, dimensions, px(4.), map, &[]).unwrap();
        assert_eq!(bottom_label.bottom_right().y, px(100.));
        assert!(label_placement(top, size(px(101.), px(12.)), px(4.), map, &[]).is_none());
    }

    #[test]
    fn traffic_labels_place_adjacent_parked_aircraft_without_overlapping() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let anchors = [
            dot_bounds(point(px(442.), px(300.)), px(4.)),
            dot_bounds(point(px(421.), px(300.)), px(4.)),
            dot_bounds(point(px(400.), px(300.)), px(4.)),
        ];
        let dimensions = size(px(96.), px(28.));
        let mut occupied = anchors.to_vec();

        let mut placed = Vec::new();
        for anchor in anchors {
            let label = traffic::default_label_placement(anchor, dimensions, px(3.), map, &occupied)
                .expect("adjacent parked aircraft should each receive a non-overlapping label");
            for existing in &occupied {
                assert!(!label.intersects(existing));
            }
            occupied.push(label);
            placed.push(label);
        }
        assert_eq!(placed.len(), 3);
    }

    #[test]
    fn traffic_label_clears_large_zoomed_in_silhouette_bounds() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let b77w_bounds = Bounds::new(point(px(363.), px(267.)), size(px(74.), px(66.)));
        let label = traffic::default_label_placement(
            b77w_bounds,
            size(px(108.), px(28.)),
            px(4.),
            map,
            &[b77w_bounds],
        )
        .expect("zoomed-in heavy silhouette should still place a non-overlapping label");
        assert!(!label.intersects(&b77w_bounds));
    }

    #[test]
    fn classifies_anchor_markers_by_speed_class_and_pushback_capability() {
        let anchor = |id: &str, speed_class, capabilities| Anchor {
            id: id.into(),
            lat_deg: 50.33,
            lon_deg: 30.89,
            position: [0.0, 0.0],
            speed_class,
            capabilities,
        };

        assert_eq!(
            classify_anchor_visual(&anchor(
                "STAND-101",
                AnchorSpeedClass::Standard,
                vec![AnchorCapability::Taxi],
            )),
            AnchorVisual {
                shape: AnchorMarkerShape::Circle,
                color_rgb: ANCHOR_STANDARD,
            }
        );
        assert_eq!(
            classify_anchor_visual(&anchor(
                "TWY-B1",
                AnchorSpeedClass::Main,
                vec![AnchorCapability::Taxi],
            )),
            AnchorVisual {
                shape: AnchorMarkerShape::Circle,
                color_rgb: ANCHOR_MAIN,
            }
        );
        assert_eq!(
            classify_anchor_visual(&anchor(
                "PB-101",
                AnchorSpeedClass::Standard,
                vec![
                    AnchorCapability::Taxi,
                    AnchorCapability::PushbackFacing(90),
                    AnchorCapability::PushbackFacing(270),
                ],
            )),
            AnchorVisual {
                shape: AnchorMarkerShape::Diamond,
                color_rgb: ANCHOR_STANDARD,
            }
        );
        assert_eq!(
            classify_anchor_visual(&anchor(
                "PB-MAIN",
                AnchorSpeedClass::Main,
                vec![AnchorCapability::PushbackFacing(180)],
            )),
            AnchorVisual {
                shape: AnchorMarkerShape::Diamond,
                color_rgb: ANCHOR_MAIN,
            }
        );
    }

    #[test]
    fn formats_anchor_tooltips_with_sorted_pushback_headings_and_main_speed() {
        let anchor = |id: &str, speed_class, capabilities| Anchor {
            id: id.into(),
            lat_deg: 50.33,
            lon_deg: 30.89,
            position: [0.0, 0.0],
            speed_class,
            capabilities,
        };

        assert_eq!(
            anchor_tooltip(&anchor(
                "STAND-101",
                AnchorSpeedClass::Standard,
                vec![AnchorCapability::Taxi],
            )),
            "STAND-101"
        );
        assert_eq!(
            anchor_tooltip(&anchor(
                "TWY-B1",
                AnchorSpeedClass::Main,
                vec![AnchorCapability::Taxi],
            )),
            "TWY-B1 · 30 kt"
        );
        assert_eq!(
            anchor_tooltip(&anchor(
                "PB-101",
                AnchorSpeedClass::Standard,
                vec![
                    AnchorCapability::Taxi,
                    AnchorCapability::PushbackFacing(270),
                    AnchorCapability::PushbackFacing(90),
                ],
            )),
            "PB-101 · 090° / 270°"
        );
        assert_eq!(
            anchor_tooltip(&anchor(
                "PB-000",
                AnchorSpeedClass::Main,
                vec![AnchorCapability::PushbackFacing(0)],
            )),
            "PB-000 · 000° · 30 kt"
        );
    }

    #[test]
    fn student_view_hides_all_ground_anchors_while_rendering_real_scale_silhouettes() {
        let directory = tempfile::tempdir().unwrap();
        let manifest = directory.path().join("UKBU.isc");
        let include = directory.path().join("Include");
        let anchors_dir = directory.path().join("anchors");
        std::fs::create_dir(&include).unwrap();
        std::fs::create_dir(&anchors_dir).unwrap();
        std::fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.33;30.88;50.34;30.89;RUNWAY;\n",
        )
        .unwrap();
        std::fs::write(include.join("ukbb.gts"), "100;UKBB;50.335;30.887;\n").unwrap();
        std::fs::write(
            anchors_dir.join("UKBB.toml"),
            concat!(
                "[[anchors]]\nid = 'PB-100'\nlat = 50.335\nlon = 30.887\n",
                "speed_class = 'main'\ncapabilities = ['TAXI', 'PUSHBACK_FACING_090']\n",
            ),
        )
        .unwrap();

        let sector = aurora::load(&manifest).unwrap();
        let airport = &sector.airports[0];
        assert_eq!(visible_anchors(Some(airport), false).len(), 1);
        assert!(visible_anchors(Some(airport), true).is_empty());

        let mut scenario = ScenarioFile::from_toml_str(include_str!(
            "../../../docs/scenarios/ukbb-ground-sample.toml"
        ))
        .unwrap();
        scenario.aircraft.truncate(1);
        let (_, resolved) = sector.resolve_scenario(&scenario).unwrap();
        let item = traffic::build_render_items(Some("UKBB"), airport, &resolved.aircraft)
            .next()
            .expect("student session still produces aircraft render items");
        assert_eq!(item.aircraft_model(), atc_shared::AircraftModel::B737);
    }

    #[test]
    fn pushback_picking_dims_taxi_anchors_and_distinguishes_hovered_pushback_targets() {
        let taxi = Anchor {
            id: "TWY-B1".into(),
            lat_deg: 0.0,
            lon_deg: 0.0,
            position: [0.0; 2],
            speed_class: AnchorSpeedClass::Main,
            capabilities: vec![AnchorCapability::Taxi],
        };
        let pushback = Anchor {
            id: "PB-101".into(),
            lat_deg: 0.0,
            lon_deg: 0.0,
            position: [0.0; 2],
            speed_class: AnchorSpeedClass::Standard,
            capabilities: vec![
                AnchorCapability::Taxi,
                AnchorCapability::PushbackFacing(90),
                AnchorCapability::PushbackFacing(270),
            ],
        };

        let picking = AnchorPaintMode::PickingPushback {
            selected_target: None,
        };
        let dimmed = anchor_marker_style(&taxi, picking, false);
        assert_eq!(dimmed.color_rgb, ANCHOR_DIMMED);
        assert!(!dimmed.enlarged);

        let highlighted = anchor_marker_style(&pushback, picking, false);
        let emphasized = anchor_marker_style(&pushback, picking, true);
        assert_eq!(highlighted.color_rgb, ANCHOR_HOVERED);
        assert!(!highlighted.enlarged);
        assert_eq!(emphasized.color_rgb, ANCHOR_HOVERED);
        assert!(emphasized.enlarged);
        assert_ne!(highlighted, emphasized);

        let normal = anchor_marker_style(&pushback, AnchorPaintMode::Normal, false);
        assert_eq!(normal.color_rgb, ANCHOR_STANDARD);
        assert!(!normal.enlarged);
    }

    #[test]
    fn footer_only_shows_instructor_actions_and_picking_prompts_to_instructors() {
        assert_eq!(
            status_bar_hint(true),
            "Drag labels to reposition · Drag to pan · Scroll to zoom"
        );
        assert_eq!(
            status_bar_hint(false),
            "Left-click aircraft to select · Right-click aircraft for actions · Drag labels to reposition · Click anchors to append route · Drag to pan · Scroll to zoom"
        );
        assert_eq!(picking_prompt(true, &InteractionMode::PickRoute, true), None);
        assert_eq!(
            picking_prompt(true, &InteractionMode::pick_pushback(true), true),
            None
        );
        assert_eq!(picking_prompt(false, &InteractionMode::Idle, true), None);
        assert_eq!(
            picking_prompt(false, &InteractionMode::PickRoute, true),
            Some("Click anchors to append route · Esc to cancel")
        );
        assert_eq!(
            picking_prompt(false, &InteractionMode::pick_pushback(false), true),
            Some("Click a pushback anchor · Esc to cancel")
        );
        assert_eq!(
            picking_prompt(false, &InteractionMode::pick_pushback(true), true),
            Some("Click a pushback anchor for pushback and startup · Esc to cancel")
        );
        assert_eq!(
            picking_prompt(false, &InteractionMode::pick_pushback(false), false),
            Some("No pushback anchors for this airport · Esc to cancel")
        );
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(AircraftId::new("ac_1")),
            mode: InteractionMode::pick_pushback(false),
            ..Default::default()
        };
        let multi = Anchor {
            id: "PB-100".into(),
            lat_deg: 0.0,
            lon_deg: 0.0,
            position: [0.0; 2],
            speed_class: AnchorSpeedClass::Standard,
            capabilities: vec![
                AnchorCapability::PushbackFacing(90),
                AnchorCapability::PushbackFacing(270),
            ],
        };
        assert!(interaction.pick_pushback_target(false, 0, &multi).is_none());
        assert_eq!(
            picking_prompt(false, &interaction.mode, true),
            Some("Choose a pushback heading · Esc to cancel")
        );
        assert_eq!(picking_prompt(true, &interaction.mode, true), None);
    }

    #[test]
    fn selecting_and_deselecting_aircraft_resets_mode_for_instructors_only() {
        let first = AircraftId::new("ac_1");
        let second = AircraftId::new("ac_2");
        let mut interaction = InstructorInteraction::default();

        assert!(!interaction.select(true, Some(first.clone())));
        assert_eq!(interaction.selected_aircraft, None);
        assert!(interaction.select(false, Some(first.clone())));
        assert_eq!(interaction.selected_aircraft.as_ref(), Some(&first));

        interaction.mode = InteractionMode::PickRoute;
        assert!(!interaction.select(false, Some(first)));
        assert_eq!(interaction.mode, InteractionMode::PickRoute);
        assert!(interaction.select(false, Some(second)));
        assert_eq!(interaction.mode, InteractionMode::Idle);

        interaction.mode = InteractionMode::pick_pushback(true);
        let multi = Anchor {
            id: "PB-100".into(),
            lat_deg: 0.0,
            lon_deg: 0.0,
            position: [0.0; 2],
            speed_class: AnchorSpeedClass::Standard,
            capabilities: vec![
                AnchorCapability::PushbackFacing(90),
                AnchorCapability::PushbackFacing(270),
            ],
        };
        assert!(interaction.pick_pushback_target(false, 0, &multi).is_none());
        assert!(interaction.has_pushback_target());
        assert!(interaction.select(false, None));
        assert_eq!(interaction.selected_aircraft, None);
        assert_eq!(interaction.mode, InteractionMode::Idle);
        assert!(!interaction.has_pushback_target());
    }

    #[test]
    fn command_rejection_sets_the_viewer_banner_without_requiring_a_snapshot() {
        let mut error = None;
        let (changed, airport) = apply_viewer_event(
            &mut None,
            &mut InstructorInteraction::default(),
            &mut error,
            ServerEvent::CommandRejected(CommandRejectedPayload {
                correlation_id: "cli_1".into(),
                code: "invalid_ground_state".into(),
                message: "Clearance is required before pushback.".into(),
            }),
        );
        assert!(changed);
        assert_eq!(airport, None);
        assert_eq!(
            error.as_deref(),
            Some("Command rejected: Clearance is required before pushback.")
        );
    }

    #[test]
    fn viewer_event_tracks_snapshots_updates_and_summary() {
        let mut session = None;
        let mut error = None;
        let mut interaction = InstructorInteraction::default();
        assert_eq!(
            session_summary(session.as_deref(), false, true),
            "Connecting…"
        );
        assert_eq!(
            session_summary(session.as_deref(), false, false),
            "Disconnected"
        );

        let (changed, airport) = apply_viewer_event(
            &mut session,
            &mut interaction,
            &mut error,
            ServerEvent::Hello(HelloPayload {
                connection_id: ConnectionId::new("conn_1"),
                role: Role::Student,
            }),
        );
        assert!(!changed);
        assert_eq!(airport, None);
        assert!(session.is_none());

        let snapshot = SessionState {
            session_id: SessionId::new("sess_1"),
            name: "Coast Ground".into(),
            sector_id: SectorId::new("aurora-coast"),
            sector_name: "COAST".into(),
            airport_icao: Some("ZZXY".into()),
            session_hash: SessionHash::new("join-123456"),
            status: SessionStatus::WaitingForStudent,
            active_runway: "18".into(),
            metar: String::new(),
            trainers: Vec::new(),
            student_position: None,
            aircraft: Vec::new(),
            server_time: OffsetDateTime::UNIX_EPOCH,
            revision: 1,
        };
        interaction.select(false, Some(AircraftId::new("removed")));
        interaction.mode = InteractionMode::PickRoute;
        let (changed, airport) = apply_viewer_event(
            &mut session,
            &mut interaction,
            &mut error,
            ServerEvent::SessionState(Box::new(snapshot)),
        );
        assert!(changed);
        assert_eq!(interaction.selected_aircraft, None);
        assert_eq!(interaction.mode, InteractionMode::Idle);
        assert_eq!(airport.as_deref(), Some("ZZXY"));
        assert_eq!(
            session_summary(session.as_deref(), true, true),
            "ZZXY · 0 aircraft"
        );

        let (changed, airport) = apply_viewer_event(
            &mut session,
            &mut interaction,
            &mut error,
            ServerEvent::SessionUpdated(SessionUpdatedPayload {
                status: Some(SessionStatus::Running),
                active_runway: Some("36".into()),
                revision: 2,
            }),
        );
        assert!(changed);
        assert_eq!(airport, None);
        assert_eq!(
            session.as_ref().unwrap().state.status,
            SessionStatus::Running
        );
        assert_eq!(session.as_ref().unwrap().state.active_runway, "36");
    }
}
