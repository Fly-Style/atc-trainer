use std::path::PathBuf;
use std::sync::Arc;

use atc_shared::{
    ids::SessionId,
    protocol::{
        ClientEvent, StudentCommand, StudentCommandEnvelope, TrainerCommand, TrainerCommandEnvelope,
    },
    scenario::{ResolvedScenario, ScenarioFile},
    sector::SectorIdentity,
    session::SessionCatalog,
};
use gpui::{
    AppContext, ClipboardItem, Context, Focusable, PathPromptOptions, SharedString, Window,
};
use tokio::sync::oneshot;

use crate::{
    core::{
        map::traffic::TrafficLayout,
        workspace::{
            AtcNeighborsIntent, ConnectWebSocketEffect, FileKind, HostStartedPayload, RuntimeEvent,
            StartHostEffect, UserIntent, WorkspaceEffect,
        },
    },
    host, sector,
    transport::{
        session,
        ws::{WsCommandSender, WsSession},
    },
    ui::{text_input::TextInput, JoinFormInputs},
};

use super::controller::WorkspaceController;

pub(super) struct WsHandle {
    // Signal a clean close before dropping the command channel.
    _close: oneshot::Sender<()>,
    commands: WsCommandSender,
}

impl WorkspaceController {
    pub(super) fn execute_effect(
        &mut self,
        effect: WorkspaceEffect,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        use RuntimeEvent as Event;
        use WorkspaceEffect as Effect;
        match effect {
            Effect::PromptSectorFile => {
                Self::prompt_file(FileKind::Sector, "Open sector (.isc)", cx);
            }
            Effect::PromptScenarioFile => {
                Self::prompt_file(FileKind::Scenario, "Load training scenario (.toml)", cx);
            }
            Effect::LoadSector { path } => {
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
                            "Choose a sector .isc file (selected {}).",
                            path.display()
                        ));
                    }
                    sector::load(&path)
                        .map(Box::new)
                        .map_err(|error| error.to_string())
                });
                cx.spawn(async move |this, cx| {
                    let result = load.await;
                    let _ = this.update(cx, |controller, cx| {
                        controller.dispatch(Event::SectorLoaded { file_name, result }, None, cx);
                    });
                })
                .detach();
            }
            Effect::LoadScenario { path, sector } => {
                let load = cx.background_executor().spawn(async move {
                    let file = ScenarioFile::from_path(path).map_err(|error| error.to_string())?;
                    sector
                        .resolve_scenario(&file)
                        .map(|(airport, resolved)| (airport, Box::new(resolved)))
                        .map_err(|error| error.to_string())
                });
                cx.spawn(async move |this, cx| {
                    let result = load.await;
                    let _ = this.update(cx, |controller, cx| {
                        controller.dispatch(Event::ScenarioLoaded(result), None, cx);
                    });
                })
                .detach();
            }
            Effect::StartHost(start) => {
                let StartHostEffect {
                    identity,
                    scenario,
                    catalog,
                    session_log_dir,
                } = *start;
                Self::start_host(identity, scenario, catalog, session_log_dir, cx);
            }
            Effect::JoinStudent {
                address,
                invitation,
            } => {
                self.join_student(address, invitation, window, cx);
            }
            Effect::ConnectWebSocket(connect) => {
                let ConnectWebSocketEffect {
                    address,
                    token,
                    session_id,
                } = *connect;
                self.connect_ws(address, token, session_id, cx);
            }
            Effect::SendTrainerCommand(command) => self.send_command(*command, cx),
            Effect::SendStudentCommand(command) => self.send_student_command(*command, cx),
            Effect::CopyToClipboard(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
            }
            Effect::ScrollAirportIntoView(index) => self.airport_scroll.scroll_to_item(index),
            Effect::ResetTrafficLayout => {
                *self.traffic_layout.borrow_mut() = TrafficLayout::default();
                self.cancel_map_press();
            }
            Effect::CancelPointerGesture => self.cancel_map_press(),
            Effect::OpenJoinFormInputs => {
                let address = cx.new(|cx| TextInput::new("http://127.0.0.1:8080", cx));
                let invitation = cx.new(|cx| TextInput::new("join-XXXXXX", cx));
                if let Some(window) = window {
                    address.read(cx).focus_handle(cx).focus(window);
                }
                self.join_inputs = Some(JoinFormInputs {
                    address,
                    invitation,
                });
            }
            Effect::SubmitJoinForm => self.submit_join_inputs(window, cx),
            Effect::CloseJoinFormInputs => self.join_inputs = None,
            Effect::OpenListCellInput {
                initial_value,
                placeholder,
            } => {
                let input = cx.new(|cx| TextInput::with_value(placeholder, initial_value, cx));
                if let Some(window) = window {
                    input.read(cx).focus_handle(cx).focus(window);
                }
                self.list_cell_input = Some(input);
            }
            Effect::SubmitListCellInput => self.submit_list_cell_input(window, cx),
            Effect::CloseListCellInput => self.list_cell_input = None,
            Effect::OpenAtcNeighborsFilter { placeholder } => {
                let input = cx.new(|cx| TextInput::new(placeholder, cx));
                let subscription = cx.observe(&input, |controller, input, cx| {
                    let query = input.read(cx).value().to_owned();
                    controller.dispatch(
                        UserIntent::AtcNeighbors(AtcNeighborsIntent::SetFilter(query)),
                        None,
                        cx,
                    );
                });
                self.atc_filter_input = Some((input, subscription));
            }
            Effect::CloseAtcNeighborsFilter => self.atc_filter_input = None,
            Effect::OpenAirborneInput {
                initial_value,
                placeholder,
            } => {
                let input = cx.new(|cx| TextInput::with_value(placeholder, initial_value, cx));
                if let Some(window) = window {
                    input.read(cx).focus_handle(cx).focus(window);
                }
                self.airborne_input = Some(input);
            }
            Effect::SubmitAirborneInput => self.submit_airborne_input(window, cx),
            Effect::CloseAirborneInput => self.airborne_input = None,
            Effect::FocusWorkspace => {
                if let Some(window) = window {
                    self.focus.focus(window);
                }
            }
        }
    }

    fn start_host(
        identity: SectorIdentity,
        scenario: Option<Arc<ResolvedScenario>>,
        catalog: SessionCatalog,
        session_log_dir: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        use RuntimeEvent as Event;
        let start = cx.background_executor().spawn(async move {
            host::spawn_with_log_dir(
                identity,
                scenario.as_deref().cloned(),
                catalog,
                session_log_dir,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = match start.await {
                Ok(ready) => match ready.await {
                    Ok(Ok(info)) => {
                        if let Some(path) = &info.log_path {
                            eprintln!("Session log: {}", path.display());
                        }
                        Ok(Box::new(HostStartedPayload {
                            address: info.address,
                            join_string: info.join_string,
                            session_id: info.session_id,
                            trainer_token: info.trainer_token.as_str().to_owned(),
                        }))
                    }
                    Ok(Err(error)) => Err(format!("Could not start the session server. {error}")),
                    Err(_) => {
                        Err("The session server stopped before reporting its address.".into())
                    }
                },
                Err(error) => Err(format!("Could not start the session server. {error}")),
            };
            let _ = this.update(cx, |controller, cx| {
                controller.dispatch(Event::HostStarted(result), None, cx);
            });
        })
        .detach();
    }

    fn join_student(
        &mut self,
        address: String,
        invitation: String,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        use RuntimeEvent as Event;
        let Some(window) = window else {
            self.dispatch(
                Event::JoinCompleted {
                    address,
                    result: Err("The join form is unavailable.".into()),
                },
                None,
                cx,
            );
            return;
        };
        let runtime = match &self.http_runtime {
            Ok(runtime) => runtime,
            Err(error) => {
                let result = Err(format!("Could not start the network runtime. {error}"));
                self.dispatch(Event::JoinCompleted { address, result }, Some(window), cx);
                return;
            }
        };
        let join = runtime.spawn(session::join(address.clone(), invitation));
        cx.spawn_in(window, async move |this, cx| {
            let result = join
                .await
                .unwrap_or_else(|_| Err("The join request stopped unexpectedly.".into()))
                .map(Box::new);
            let _ = this.update_in(cx, |controller, window, cx| {
                controller.dispatch(Event::JoinCompleted { address, result }, Some(window), cx);
            });
        })
        .detach();
    }

    fn prompt_file(kind: FileKind, prompt: &'static str, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("The file picker closed unexpectedly.".into()),
            };
            let _ = this.update(cx, |controller, cx| {
                controller.dispatch(
                    RuntimeEvent::FilePickerFinished { kind, result },
                    None,
                    cx,
                );
            });
        })
        .detach();
    }

    fn connect_ws(
        &mut self,
        address: String,
        token: String,
        session_id: SessionId,
        cx: &mut Context<Self>,
    ) {
        use RuntimeEvent as Event;
        self.ws_handle = None;
        self.ws_task = None;
        let runtime = match &self.http_runtime {
            Ok(runtime) => runtime,
            Err(error) => {
                let error = Some(format!("Could not start the network runtime. {error}"));
                self.dispatch(Event::WebSocketDisconnected { error }, None, cx);
                return;
            }
        };
        let connect = runtime.spawn(session::connect_ws(address, token, session_id));
        self.ws_task = Some(cx.spawn(async move |this, cx| {
            let error = match connect.await {
                Ok(Ok(WsSession {
                    mut events,
                    commands,
                    close,
                })) => {
                    if this
                        .update(cx, |controller, cx| {
                            controller.ws_handle = Some(WsHandle {
                                _close: close,
                                commands,
                            });
                            controller.dispatch(Event::WebSocketConnected, None, cx);
                        })
                        .is_err()
                    {
                        return;
                    }
                    while let Some(event) = events.recv().await {
                        if this
                            .update(cx, |controller, cx| {
                                controller.dispatch(
                                    Event::ServerEventReceived(Box::new(event)),
                                    None,
                                    cx,
                                );
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    None
                }
                Ok(Err(error)) => Some(error),
                Err(_) => Some("The session stream connection stopped unexpectedly.".into()),
            };
            let _ = this.update(cx, |controller, cx| {
                controller.ws_handle = None;
                controller.ws_task = None;
                controller.dispatch(Event::WebSocketDisconnected { error }, None, cx);
            });
        }));
    }

    fn send_command(&mut self, command: TrainerCommand, cx: &mut Context<Self>) {
        let result = match &self.ws_handle {
            Some(handle) => handle
                .commands
                .send(ClientEvent::TrainerCommand(TrainerCommandEnvelope {
                    correlation_id: crate::transport::ws::next_client_id(),
                    command,
                }))
                .map_err(|error| format!("Could not send trainer command. {error}")),
            None => Err("Connect to a session to send trainer commands.".into()),
        };
        if let Err(error) = result {
            self.dispatch(RuntimeEvent::CommandSendFailed(error), None, cx);
        }
    }

    fn send_student_command(&mut self, command: StudentCommand, cx: &mut Context<Self>) {
        let result = match &self.ws_handle {
            Some(handle) => handle
                .commands
                .send(ClientEvent::StudentCommand(StudentCommandEnvelope {
                    correlation_id: crate::transport::ws::next_client_id(),
                    command,
                }))
                .map_err(|error| format!("Could not send student command. {error}")),
            None => Err("Connect to a session to send student commands.".into()),
        };
        if let Err(error) = result {
            self.dispatch(RuntimeEvent::CommandSendFailed(error), None, cx);
        }
    }
}
