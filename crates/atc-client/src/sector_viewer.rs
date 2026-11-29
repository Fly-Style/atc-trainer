use std::{cell::Cell, path::PathBuf, rc::Rc, sync::Arc};

use atc_shared::aircraft::{AircraftState, LabelControlState};
use atc_shared::protocol::JoinStudentResponse;
use atc_shared::scenario::{ResolvedScenario, ScenarioFile};
use gpui::{
    actions, canvas, div, fill, point, prelude::*, px, rgb, size, App, Application, Bounds,
    Context, Entity, FocusHandle, Focusable, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, PathBuilder, PathPromptOptions, Pixels, Point, ScrollHandle, ScrollWheelEvent,
    SharedString, Size, TextRun, TitlebarOptions, Window, WindowBounds, WindowOptions,
};

use crate::{
    aurora::{self, Airport, Anchor, LabelKind, Sector},
    host::{self, HostInfo},
    sector_camera::{MapBounds, SectorCamera},
};

mod student;
mod text_input;

use text_input::TextInput;

const MAP: u32 = 0x0a0b0b;
const PANEL: u32 = 0x171a1b;
const BORDER: u32 = 0x333839;
const TEXT: u32 = 0xe0e4e1;
const MUTED: u32 = 0xa3adaa;
const SELECTED: u32 = 0x29443b;
const ANCHOR: u32 = 0x79b6b4;
const ANCHOR_HOVERED: u32 = 0xffc15c;
const ANCHOR_RADIUS: f32 = 3.5;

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

pub fn run(path: Option<PathBuf>) {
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
                        drag_from: None,
                        busy: false,
                        error: None,
                        scenario: None,
                        hosting: false,
                        host: None,
                        student: None,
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

struct SectorViewer {
    focus: FocusHandle,
    sector: Option<(SharedString, Arc<Sector>)>,
    selected: usize,
    airport_scroll: ScrollHandle,
    airport_bounds: Option<MapBounds>,
    camera: SectorCamera,
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    drag_from: Option<Point<Pixels>>,
    busy: bool,
    error: Option<String>,
    scenario: Option<Arc<ResolvedScenario>>,
    hosting: bool,
    host: Option<HostInfo>,
    student: Option<StudentMode>,
    http_runtime: Result<tokio::runtime::Handle, String>,
}

enum StudentMode {
    JoinForm {
        address: Entity<TextInput>,
        invitation: Entity<TextInput>,
    },
    Admitted(JoinStudentResponse),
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
                        viewer.select(0, cx);
                        // Evidence hook: host immediately after load for screenshots.
                        if std::env::var_os("ATC_AUTO_HOST").is_some_and(|value| value == "1") {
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
                        viewer.scenario = Some(Arc::new(scenario));
                        viewer.select(airport, cx);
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

    fn host_session(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.hosting || self.host.is_some() || self.student.is_some() {
            return;
        }
        let Some((_, sector)) = self.sector.as_ref() else {
            return;
        };
        let identity = sector.identity.clone();
        self.hosting = true;
        self.error = None;
        cx.notify();

        let ready = match host::spawn(identity, self.scenario.as_deref().cloned()) {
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
                    Ok(Ok(info)) => viewer.host = Some(info),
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

        let request = runtime.spawn(student::join(address, invitation));
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |viewer, window, cx| {
                viewer.busy = false;
                match result {
                    Ok(Ok(admission)) => {
                        viewer.student = Some(StudentMode::Admitted(admission));
                        viewer.focus.focus(window);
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
        let Some(StudentMode::Admitted(admission)) = &self.student else {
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
            Some(StudentMode::Admitted(admission)) if self.joined_student().is_none() => {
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

    fn fit(&mut self, cx: &mut Context<Self>) {
        self.camera = SectorCamera::default();
        self.drag_from = None;
        cx.notify();
    }

    fn start_pan(&mut self, event: &MouseDownEvent, window: &mut Window, _: &mut Context<Self>) {
        self.focus.focus(window);
        if self.airport_bounds.is_some() {
            self.drag_from = Some(event.position);
        }
    }

    fn pan(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !event.dragging() {
            self.drag_from = None;
        } else if let Some(previous) = self.drag_from.as_mut() {
            let delta = event.position - *previous;
            *previous = event.position;
            self.camera.pan([delta.x.into(), delta.y.into()]);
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
        let airport = self
            .sector
            .as_ref()
            .and_then(|(_, sector)| sector.airports.get(selected));
        let anchor_file = airport
            .filter(|_| self.student.is_none())
            .map(|airport| &airport.anchors);
        let anchors_visible =
            anchor_file.is_some_and(|file| file.as_ref().is_ok_and(|anchors| !anchors.is_empty()));
        let anchor_error = anchor_file
            .and_then(|file| file.as_ref().err())
            .map(ToString::to_string);
        let map_bounds = self.airport_bounds;
        let canvas_bounds = Rc::clone(&self.canvas_bounds);
        let camera = self.camera;
        let scenario = self.student.is_none().then(|| self.scenario.clone()).flatten();
        let map = canvas(
            move |bounds, _, _| canvas_bounds.set(bounds),
            move |bounds, _, window, cx| {
                if let (Some(sector), Some(map_bounds)) = (&sector, map_bounds) {
                    let airport = &sector.airports[selected];
                    let transform = camera.layout(map_bounds, viewport(bounds));
                    let project = |position| {
                        let [x, y] = transform.project(position);
                        bounds.origin + point(px(x as f32), px(y as f32))
                    };
                    paint_airport(airport, anchors_visible, project, bounds, window, cx);
                    if let Some(scenario) = scenario
                        .as_ref()
                        .filter(|s| aurora::matches_icao(airport, &s.airport_icao))
                    {
                        paint_aircraft(airport, &scenario.aircraft, project, bounds, window, cx);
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
                    && (self.scenario.is_some() || (self.host.is_none() && !self.hosting)),
                |root| root.child(self.render_scenario_row(cx)),
            )
            .when_some(self.host.as_ref(), |root, info| {
                let address = info.address.clone();
                let join_string = info.join_string.clone();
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
                root.child(div().px_3().py_2().bg(rgb(PANEL)).text_color(rgb(MUTED))
                    .child(format!("Joined as Student · {}", admission.sector_name)))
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
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::start_pan))
                        .on_mouse_up(MouseButton::Left, cx.listener(|viewer, _, _, _| viewer.drag_from = None))
                        .on_mouse_up_out(MouseButton::Left, cx.listener(|viewer, _, _, _| viewer.drag_from = None))
                        .on_mouse_move(cx.listener(move |viewer, event, window, cx| {
                            viewer.pan(event, window, cx);
                            if anchors_visible && !event.dragging() {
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
                        }),
                ),
            )
            .when(self.sector.is_some(), |root| {
                root.child(
                    div().px_3().py_1().flex_shrink_0().bg(rgb(PANEL)).border_t_1()
                        .border_color(rgb(BORDER)).text_xs().text_color(rgb(MUTED))
                        .child("Drag or Shift+arrows to pan · Scroll or +/− to zoom · ↑/↓ to change airport"),
                )
            })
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

fn paint_airport(
    airport: &Airport,
    anchors_visible: bool,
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
    let anchors = if anchors_visible {
        airport.anchors.as_deref().unwrap_or_default()
    } else {
        &[]
    };
    paint_labels(airport, anchors, project, bounds, window, cx);
    if !anchors.is_empty() {
        paint_anchors(anchors, project, bounds, window, cx);
    }
}

fn paint_aircraft(
    airport: &Airport,
    aircraft: &[AircraftState],
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let visible: Vec<_> = aircraft
        .iter()
        .filter_map(|aircraft| {
            let physical = &aircraft.physical;
            let position = project(airport.project_geo(physical.lat_deg, physical.lon_deg));
            bounds.contains(&position).then_some((aircraft, position))
        })
        .collect();
    let marker_radius = px(4.0);
    let mut occupied = Vec::with_capacity(visible.len() * 2);
    occupied.extend(
        visible
            .iter()
            .map(|(_, position)| dot_bounds(*position, marker_radius)),
    );
    let font = window.text_style().font();
    for (aircraft, position) in visible {
        let color = rgb(match aircraft.student.label_control {
            LabelControlState::Free => 0x00e0_e4e1,
            LabelControlState::Assumed => 0x0071_daa1,
            LabelControlState::Transferred => 0x0067_cde8,
        });
        window.paint_quad(
            fill(dot_bounds(position, marker_radius), color)
                .border_widths(px(1.0))
                .border_color(rgb(MAP)),
        );

        let first_line = format!(
            "{} {}/{}",
            aircraft.callsign,
            aircraft.aircraft_type,
            aircraft.wake_turbulence.as_code()
        );
        let plan = &aircraft.flight_plan;
        let endpoint = if plan.destination_airfield.eq_ignore_ascii_case(&airport.id) {
            &plan.departure_airfield
        } else {
            &plan.destination_airfield
        };
        let stand = aircraft.physical.stand_label.as_deref();
        let status = aircraft.student.status.short_label();
        let cap = endpoint.len()
            + stand.map_or(0, |s| " · STAND ".len() + s.len())
            + status.map_or(0, |s| " · ".len() + s.len());
        let mut second_line = String::with_capacity(cap);
        second_line.push_str(endpoint);
        if let Some(stand) = stand {
            second_line.push_str(" · STAND ");
            second_line.push_str(stand);
        }
        if let Some(status) = status {
            second_line.push_str(" · ");
            second_line.push_str(status);
        }
        let shape = |text: String, font_size, text_color: gpui::Rgba| {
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
        let top = shape(first_line, px(11.0), color);
        let bottom = shape(second_line, px(10.0), rgb(TEXT));
        let line_height = px(12.0);
        let dimensions = size(
            top.width.max(bottom.width) + px(8.0),
            line_height * 2.0 + px(4.0),
        );
        let Some(label) = label_placement(position, dimensions, px(7.0), bounds, &occupied) else {
            continue;
        };
        occupied.push(label);
        window.paint_quad(
            fill(label, gpui::rgba(0x101617f5))
                .border_widths(px(1.0))
                .border_color(rgb(BORDER)),
        );
        let text_origin = label.origin + point(px(4.0), px(2.0));
        let _ = top.paint(text_origin, line_height, window, cx);
        let _ = bottom.paint(
            text_origin + point(px(0.0), line_height),
            line_height,
            window,
            cx,
        );
    }
}

fn paint_anchors(
    anchors: &[Anchor],
    project: impl Fn([f64; 2]) -> Point<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let hovered = hovered_anchor(
        anchors.iter().map(|anchor| project(anchor.position)),
        window.mouse_position(),
        bounds,
    );

    for anchor in anchors {
        let center = project(anchor.position);
        if bounds.contains(&center) {
            paint_anchor_dot(center, px(ANCHOR_RADIUS), ANCHOR, window);
        }
    }

    if let Some(index) = hovered {
        let anchor = &anchors[index];
        let center = project(anchor.position);
        paint_anchor_dot(center, px(5.5), ANCHOR_HOVERED, window);

        let run = TextRun {
            len: anchor.id.len(),
            font: window.text_style().font(),
            color: rgb(ANCHOR_HOVERED).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = window
            .text_system()
            .shape_line(anchor.id.clone().into(), px(12.0), &[run], None);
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

fn paint_anchor_dot(center: Point<Pixels>, radius: Pixels, color: u32, window: &mut Window) {
    window.paint_quad(
        fill(dot_bounds(center, radius), rgb(color))
            .corner_radii(radius)
            .border_widths(px(1.0))
            .border_color(rgb(MAP)),
    );
}

fn dot_bounds(center: Point<Pixels>, radius: Pixels) -> Bounds<Pixels> {
    let diameter = radius * 2.0;
    Bounds::new(center - point(radius, radius), size(diameter, diameter))
}

fn hovered_anchor(
    centers: impl Iterator<Item = Point<Pixels>>,
    cursor: Point<Pixels>,
    bounds: Bounds<Pixels>,
) -> Option<usize> {
    if !bounds.contains(&cursor) {
        return None;
    }
    centers
        .enumerate()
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
        .map(|anchor| project(anchor.position))
        .filter(|center| bounds.contains(center))
        .map(|center| dot_bounds(center, px(ANCHOR_RADIUS)))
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

    #[test]
    fn hover_picks_the_closest_visible_anchor_and_clears_off_target() {
        let map = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let centers = [
            point(px(20.), px(20.)),
            point(px(27.), px(20.)),
            point(px(-1.), px(40.)),
        ];
        let hit = |x, y| hovered_anchor(centers.into_iter(), point(px(x), px(y)), map);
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
}
