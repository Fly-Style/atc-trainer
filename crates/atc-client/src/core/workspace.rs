use std::{path::PathBuf, sync::Arc};

use atc_shared::{
    aircraft::{AircraftState, FlightRuleType, LabelControlState, StudentStatus, TurnDirection},
    ids::{AircraftId, AtcCallsign, SessionId},
    performance::AircraftPerformance,
    protocol::{JoinStudentResponse, ServerEvent, StudentCommand, TrainerCommand},
    scenario::ResolvedScenario,
    sector::SectorIdentity,
    session::SessionCatalog,
};
use gpui::{Bounds, Pixels, Point, SharedString};

use super::{
    airspace::{AirspaceLayer, AirspaceOverlayState},
    anchors::{airport_anchors, map_anchor_at, AnchorFilter},
    camera::{project_map_point, viewport, MapBounds, SectorCamera},
    context_menu::{ContextMenuOutcome, MenuAction},
    control_panel::{self, ControlPanelAction},
    lists::{
        build_cell_option_changes, build_cell_text_changes, build_status_changes,
        cell_initial_text, cell_uses_text_input, ActiveCellEditor, EditableListCell, ListFilter,
        MarkEditorHost, TrafficListKind, TrafficListsState, ASSUME_TO_EDIT_HINT,
    },
    pushback::OutsideClickButton,
    role::{
        ClientRole, HostedInvitation, HostingState, InstructorInteraction, InstructorRoleState,
        InteractionMode, PendingOp, StudentRoleState,
    },
    runways::{ActiveRunways, RunwayUse},
    session::{matches_sector, CachedSession, StreamState},
    student_menu::{StudentMenuAction, StudentMenuOutcome},
    traffic::TrafficSource,
    transfers::{
        atc_neighbors_filter_placeholder, command_for_transfer_hud_action,
        effective_atc_positions, preselect_login_position, toggle_emulated_neighbor,
        TransferHudAction,
    },
    vectoring::{
        build_assign_altitude_command, build_assign_heading_command, build_assign_speed_command,
        compute_cursor_vector, current_heading_u16, is_vectorable, parse_altitude_input,
        parse_heading_input, parse_speed_input, AirborneEditField, VectorTrigger,
    },
    visibility::AircraftVisibilityPolicy,
};
use crate::sector::{Airport, Sector, SidProcedure};

#[derive(Debug, Default)]
pub struct WorkspaceConfig {
    pub pending_scenario: Option<PathBuf>,
    pub session_log_dir: Option<PathBuf>,
    pub auto_host: bool,
}

pub struct WorkspaceState {
    pub(crate) sector: Option<(SharedString, Arc<Sector>)>,
    pub(crate) selected: usize,
    pub(crate) airport_bounds: Option<MapBounds>,
    pub(crate) camera: SectorCamera,
    role: ClientRole,
    pending_op: Option<PendingOp>,
    error: Option<SharedString>,
    pub(crate) session: Option<Arc<CachedSession>>,
    stream: StreamState,
    pub(crate) anchor_error: Option<SharedString>,
    pub(crate) scenario_summary: Option<SharedString>,
    pub(crate) lists: TrafficListsState,
    pub(crate) flight_plan_open: bool,
    pub(crate) airspace: AirspaceOverlayState,
    pub(crate) airspace_menu_open: bool,
    session_log_dir: Option<PathBuf>,
    auto_host: bool,
    // Preserve the local exercise when the student join form is cancelled.
    suspended_scenario: Option<(Option<PathBuf>, Option<Arc<ResolvedScenario>>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Sector,
    Scenario,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KeyCommand {
    Enter,
    Escape,
    Pan([f64; 2]),
    Zoom(f64),
    VectorTurn(TurnDirection),
}

#[derive(Debug)]
pub struct HostStartedPayload {
    pub address: String,
    pub join_string: String,
    pub session_id: SessionId,
    pub trainer_token: String,
}

#[derive(Debug)]
pub struct StartHostEffect {
    pub identity: SectorIdentity,
    pub scenario: Option<Arc<ResolvedScenario>>,
    pub catalog: SessionCatalog,
    pub session_log_dir: Option<PathBuf>,
}

#[derive(Debug)]
pub struct ConnectWebSocketEffect {
    pub address: String,
    pub token: String,
    pub session_id: SessionId,
}

#[derive(Debug)]
pub enum WorkspaceIntent {
    OpenSectorRequested,
    LoadScenarioRequested,
    StartSectorLoad(PathBuf),
    FilePickerFinished {
        kind: FileKind,
        result: Result<Option<PathBuf>, String>,
    },
    SectorLoaded {
        file_name: SharedString,
        result: Result<Box<Sector>, String>,
    },
    ScenarioLoaded(Result<(usize, Box<ResolvedScenario>), String>),
    ClearScenario,
    SelectAirport(usize),
    NextAirport,
    PreviousAirport,
    FitAirport(Bounds<Pixels>),
    PanCamera {
        delta: [f64; 2],
        map_bounds: Bounds<Pixels>,
    },
    ZoomCamera {
        factor: f64,
        cursor: [f64; 2],
        map_bounds: Bounds<Pixels>,
    },
    HostSessionRequested,
    HostStarted(Result<Box<HostStartedPayload>, String>),
    ShowJoinForm,
    CloseJoinForm,
    SubmitJoin {
        address_result: Result<String, &'static str>,
        raw_invitation: String,
    },
    JoinCompleted {
        address: String,
        result: Result<Box<JoinStudentResponse>, String>,
    },
    SelectLoginPosition(AtcCallsign),
    ConfirmPositionLogin,
    CopyHostAddress,
    CopyHostJoinString,
    WebSocketConnected,
    ServerEventReceived(Box<ServerEvent>),
    WebSocketDisconnected {
        error: Option<String>,
    },
    CommandSendFailed(String),
    SelectAircraft(Option<AircraftId>),
    ClickPushbackMap {
        hit_anchor: Option<usize>,
    },
    ChoosePushbackHeading {
        target_index: usize,
        heading: u16,
    },
    PushbackPopoverOutsideClick {
        in_map: bool,
        button: OutsideClickButton,
        hit_pushback_anchor: Option<usize>,
    },
    CancelPushback,
    ClickLandingMap {
        hit_tdz_anchor: Option<usize>,
    },
    CancelLanding,
    ControlKeyChanged {
        pressed: bool,
        cursor: Option<Point<Pixels>>,
    },
    UpdateVectorCursor {
        cursor: Option<Point<Pixels>>,
    },
    ClickVectorMap {
        cursor: Point<Pixels>,
        map_bounds: Bounds<Pixels>,
    },
    CancelVectoring,
    SubmitAirborneInput(String),
    ToggleRoutePicking,
    UndoRouteAnchor,
    ClearRoute,
    ClickRouteMap {
        hit_taxi_anchor: Option<usize>,
        hit_aircraft: Option<AircraftId>,
    },
    OpenAircraftMenu {
        aircraft_id: Option<AircraftId>,
        anchor: Point<Pixels>,
    },
    DismissAircraftMenu,
    ChooseAircraftMenuAction(MenuAction),
    ChooseStudentMenuAction(StudentMenuAction),
    ControlPanelAction(ControlPanelAction),
    ToggleAtcNeighbors,
    DismissAtcNeighbors,
    SetAtcNeighborsFilter(String),
    ToggleEmulatedNeighbor(AtcCallsign),
    ToggleTransfersHud,
    CloseTransfersHud,
    TransferHudAction {
        aircraft_id: AircraftId,
        action: TransferHudAction,
    },
    ToggleRunwayPicker,
    DismissRunwayPicker,
    ToggleActiveRunway {
        runway: SharedString,
        kind: RunwayUse,
    },
    ToggleTrafficList(TrafficListKind),
    CloseTrafficList(TrafficListKind),
    ToggleTrafficListCollapsed(TrafficListKind),
    ToggleFlightPlan,
    OpenFlightPlan,
    CloseFlightPlan,
    ToggleAirspaceMenu,
    DismissAirspaceMenu,
    ToggleAirspaceLayer(AirspaceLayer),
    SetTrafficListFilter {
        kind: TrafficListKind,
        filter: ListFilter,
    },
    OpenListCellEditor {
        list: TrafficListKind,
        aircraft_id: AircraftId,
        cell: EditableListCell,
    },
    DismissListCellEditor,
    ChooseListCellOption(Option<String>),
    ChooseListStatusOption(StudentStatus),
    SubmitListCellInput(String),
    ClearListCellValue,
    Key(KeyCommand, Bounds<Pixels>),
}

#[derive(Debug)]
pub enum WorkspaceEffect {
    PromptSectorFile,
    PromptScenarioFile,
    LoadSector { path: PathBuf },
    LoadScenario { path: PathBuf, sector: Arc<Sector> },
    StartHost(Box<StartHostEffect>),
    JoinStudent { address: String, invitation: String },
    ConnectWebSocket(Box<ConnectWebSocketEffect>),
    SendTrainerCommand(Box<TrainerCommand>),
    SendStudentCommand(Box<StudentCommand>),
    CopyToClipboard(SharedString),
    ScrollAirportIntoView(usize),
    ResetTrafficLayout,
    CancelPointerGesture,
    OpenJoinFormInputs,
    SubmitJoinForm,
    CloseJoinFormInputs,
    OpenListCellInput {
        initial_value: String,
        placeholder: &'static str,
    },
    SubmitListCellInput,
    CloseListCellInput,
    OpenAtcNeighborsFilter {
        placeholder: SharedString,
    },
    CloseAtcNeighborsFilter,
    OpenAirborneInput {
        initial_value: String,
        placeholder: &'static str,
    },
    SubmitAirborneInput,
    CloseAirborneInput,
    FocusWorkspace,
}

#[derive(Debug, Default)]
pub struct Transition {
    pub changed: bool,
    pub stop_propagation: bool,
    pub effects: Vec<WorkspaceEffect>,
}

impl WorkspaceState {
    #[must_use]
    pub fn new(config: WorkspaceConfig) -> Self {
        Self {
            role: ClientRole::Instructor(Box::new(InstructorRoleState {
                pending_scenario: config.pending_scenario,
                ..InstructorRoleState::default()
            })),
            sector: None,
            selected: 0,
            airport_bounds: None,
            camera: SectorCamera::default(),
            pending_op: None,
            error: None,
            session: None,
            stream: StreamState::Disconnected,
            session_log_dir: config.session_log_dir,
            auto_host: config.auto_host,
            suspended_scenario: None,
            anchor_error: None,
            scenario_summary: None,
            lists: TrafficListsState::default(),
            flight_plan_open: false,
            airspace: AirspaceOverlayState::default(),
            airspace_menu_open: false,
        }
    }

    #[must_use]
    pub const fn lists(&self) -> &TrafficListsState {
        &self.lists
    }

    #[must_use]
    pub(crate) fn is_vectoring(&self) -> bool {
        self.role
            .instructor()
            .is_some_and(|role| role.interaction.vector_trigger().is_some())
    }

    #[must_use]
    pub(crate) fn is_ctrl_hold_vectoring(&self) -> bool {
        self.role
            .instructor()
            .is_some_and(|role| role.interaction.vector_trigger() == Some(VectorTrigger::ControlHold))
    }

    #[must_use]
    pub(crate) fn has_vectorable_selection(&self) -> bool {
        let Some(selected_id) = self
            .role
            .instructor()
            .and_then(|role| role.interaction.selected_aircraft.as_ref())
        else {
            return false;
        };
        self.aircraft()
            .iter()
            .find(|aircraft| &aircraft.aircraft_id == selected_id)
            .is_some_and(is_vectorable)
    }

    #[must_use]
    pub fn visibility_policy(&self) -> AircraftVisibilityPolicy {
        let student_position_type = self
            .session
            .as_deref()
            .and_then(|session| session.state.student_position.as_ref())
            .map(|position| position.position_type)
            .or_else(|| {
                self.admitted_student()
                    .map(|admission| admission.position_type)
            });
        let aerodrome = self
            .runway_picker_airport()
            .or_else(|| self.airport())
            .map(|airport| airport.reference_lon_lat);
        AircraftVisibilityPolicy::for_role(&self.role, student_position_type, aerodrome)
    }

    #[must_use]
    pub(crate) fn selected_aircraft(&self) -> Option<&AircraftId> {
        match &self.role {
            ClientRole::Instructor(instructor) => instructor.interaction.selected_aircraft.as_ref(),
            ClientRole::Student(StudentRoleState::Admitted { interaction, .. }) => {
                interaction.selected_aircraft.as_ref()
            }
            ClientRole::Student(
                StudentRoleState::JoinForm | StudentRoleState::SelectPosition { .. },
            ) => None,
        }
    }

    #[must_use]
    pub const fn role(&self) -> &ClientRole {
        &self.role
    }

    #[must_use]
    pub const fn pending_op(&self) -> Option<PendingOp> {
        self.pending_op
    }

    #[must_use]
    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    #[must_use]
    pub const fn stream(&self) -> StreamState {
        self.stream
    }

    #[must_use]
    pub fn can_open(&self) -> bool {
        self.pending_op.is_none()
            && match &self.role {
                ClientRole::Instructor(instructor) => {
                    matches!(instructor.hosting, HostingState::Local)
                }
                ClientRole::Student(
                    StudentRoleState::Admitted { .. } | StudentRoleState::SelectPosition { .. },
                ) => self.admitted_student().is_none(),
                ClientRole::Student(StudentRoleState::JoinForm) => false,
            }
    }

    #[must_use]
    pub fn can_select_airport(&self) -> bool {
        self.role
            .instructor()
            .is_some_and(|role| matches!(role.hosting, HostingState::Local))
            && self.session.is_none()
    }

    pub(crate) fn can_join(&self) -> bool {
        self.role.instructor().is_some() && self.can_open()
    }

    /// Returns the student's admission response once the local sector matches, including while
    /// on the post-join Position Login screen.
    pub(crate) fn admitted_student(&self) -> Option<&JoinStudentResponse> {
        let admission = match &self.role {
            ClientRole::Student(
                StudentRoleState::Admitted { admission, .. }
                | StudentRoleState::SelectPosition { admission, .. },
            ) => admission,
            ClientRole::Instructor(_) | ClientRole::Student(StudentRoleState::JoinForm) => {
                return None;
            }
        };
        matches_sector(
            admission,
            self.sector.as_ref().map(|(_, sector)| &sector.identity),
        )
        .then_some(admission)
    }

    #[must_use]
    pub fn joined_student(&self) -> Option<&JoinStudentResponse> {
        let ClientRole::Student(StudentRoleState::Admitted { admission, .. }) = &self.role else {
            return None;
        };
        matches_sector(
            admission,
            self.sector.as_ref().map(|(_, sector)| &sector.identity),
        )
        .then_some(admission)
    }

    #[must_use]
    pub fn active_runways(&self) -> Option<&ActiveRunways> {
        static EMPTY: ActiveRunways = ActiveRunways::empty();
        self.joined_student()?;
        let interaction = self.role.student_interaction()?;
        if !interaction.runways_seeded {
            return None;
        }
        let airport = self.runway_picker_airport()?;
        Some(
            interaction
                .active_runways_for(&airport.id)
                .unwrap_or(&EMPTY),
        )
    }

    #[must_use]
    pub fn sid_candidates_for_aircraft(&self, aircraft: &AircraftState) -> Vec<&SidProcedure> {
        let airport_sids = self
            .runway_picker_airport()
            .or_else(|| self.airport())
            .map_or(&[][..], |airport| airport.sids.as_slice());
        match self.active_runways() {
            Some(active) => active.sid_candidates_for_aircraft(aircraft, airport_sids),
            None => ActiveRunways::empty().sid_candidates_for_aircraft(aircraft, airport_sids),
        }
    }

    #[must_use]
    pub fn airport(&self) -> Option<&Airport> {
        self.sector.as_ref()?.1.airports.get(self.selected)
    }

    pub(crate) fn runway_picker_airport(&self) -> Option<&Airport> {
        runway_picker_airport(self.sector.as_ref(), self.selected, self.session.as_deref())
    }

    pub(crate) fn traffic(&self) -> Option<TrafficSource> {
        if let Some(session) = &self.session {
            Some(TrafficSource::Session(Arc::clone(session)))
        } else {
            self.role
                .instructor()?
                .scenario
                .as_ref()
                .map(|scenario| TrafficSource::Scenario(Arc::clone(scenario)))
        }
    }

    #[must_use]
    pub const fn flight_plan_open(&self) -> bool {
        self.flight_plan_open
    }

    #[must_use]
    pub fn session(&self) -> Option<&CachedSession> {
        self.session.as_deref()
    }

    #[must_use]
    pub fn aircraft(&self) -> &[AircraftState] {
        aircraft(
            self.session.as_deref(),
            self.role
                .instructor()
                .and_then(|role| role.scenario.as_deref()),
        )
    }

    pub(crate) fn pushback_anchor_at(
        &self,
        cursor: Point<Pixels>,
        map: Bounds<Pixels>,
    ) -> Option<usize> {
        self.role.instructor()?.interaction.pushback_selection()?;
        let transform = self.camera.layout(self.airport_bounds?, viewport(map));
        map_anchor_at(
            airport_anchors(self.airport()),
            |position| project_map_point(transform, map.origin, position),
            cursor,
            map,
            AnchorFilter::PushbackOnly,
        )
    }

    pub(crate) fn tdz_anchor_at(
        &self,
        cursor: Point<Pixels>,
        map: Bounds<Pixels>,
    ) -> Option<usize> {
        self.role.instructor()?.interaction.landing_selection()?;
        let transform = self.camera.layout(self.airport_bounds?, viewport(map));
        map_anchor_at(
            airport_anchors(self.airport()),
            |position| project_map_point(transform, map.origin, position),
            cursor,
            map,
            AnchorFilter::TdzOnly,
        )
    }

    pub(crate) fn route_anchor_at(
        &self,
        cursor: Point<Pixels>,
        map: Bounds<Pixels>,
        filter: AnchorFilter,
    ) -> Option<usize> {
        if !self.role.instructor()?.interaction.picking_route() {
            return None;
        }
        let transform = self.camera.layout(self.airport_bounds?, viewport(map));
        map_anchor_at(
            airport_anchors(self.airport()),
            |position| project_map_point(transform, map.origin, position),
            cursor,
            map,
            filter,
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep the full intent dispatch visible in one match."
    )]
    pub fn apply(&mut self, intent: WorkspaceIntent) -> Transition {
        use WorkspaceEffect as Effect;
        use WorkspaceIntent as Intent;
        let mut transition = Transition::default();
        match intent {
            Intent::OpenSectorRequested if self.can_open() => {
                self.pending_op = Some(PendingOp::PickingSectorFile);
                transition.push(Effect::PromptSectorFile);
            }
            Intent::LoadScenarioRequested if self.can_join() && self.sector.is_some() => {
                self.pending_op = Some(PendingOp::PickingScenarioFile);
                transition.push(Effect::PromptScenarioFile);
            }
            Intent::StartSectorLoad(path) if self.can_open() => {
                self.start_file_load(FileKind::Sector, path, &mut transition);
            }
            Intent::FilePickerFinished { kind, result } => {
                self.finish_file_picker(kind, result, &mut transition);
            }
            Intent::SectorLoaded { file_name, result }
                if self.pending_op == Some(PendingOp::LoadingSector) =>
            {
                self.finish_sector_load(file_name, result, &mut transition);
            }
            Intent::ScenarioLoaded(result)
                if self.pending_op == Some(PendingOp::LoadingScenario) =>
            {
                self.finish_scenario_load(result, &mut transition);
            }
            Intent::ClearScenario if self.can_join() => {
                if let Some(instructor) = self.role.instructor_mut() {
                    instructor.scenario = None;
                    self.scenario_summary = None;
                    self.flight_plan_open = false;
                    instructor.interaction = InstructorInteraction::default();
                    self.error = None;
                    transition.push(Effect::ResetTrafficLayout);
                }
            }
            Intent::SelectAirport(index) if self.can_select_airport() => {
                self.select_airport(index, &mut transition);
            }
            Intent::NextAirport if self.can_select_airport() => {
                self.select_airport(self.selected + 1, &mut transition);
            }
            Intent::PreviousAirport if self.can_select_airport() && self.selected > 0 => {
                self.select_airport(self.selected - 1, &mut transition);
            }
            Intent::FitAirport(map) => {
                self.camera = SectorCamera::default();
                self.dismiss_offscreen_target(map);
                transition.push(Effect::CancelPointerGesture);
            }
            Intent::PanCamera { delta, map_bounds } if self.airport_bounds.is_some() => {
                self.camera.pan(delta);
                self.dismiss_offscreen_target(map_bounds);
                transition.changed = true;
            }
            Intent::ZoomCamera {
                factor,
                cursor,
                map_bounds,
            } if self.airport_bounds.is_some() => {
                self.camera.zoom(factor, cursor, viewport(map_bounds));
                self.dismiss_offscreen_target(map_bounds);
                transition.changed = true;
            }
            Intent::HostSessionRequested => self.start_host(&mut transition),
            Intent::HostStarted(result) => self.host_started(result, &mut transition),
            Intent::ShowJoinForm if self.can_join() => self.open_join_form(&mut transition),
            Intent::CloseJoinForm => self.close_join_form(&mut transition),
            Intent::SubmitJoin {
                address_result,
                raw_invitation,
            } => {
                self.submit_join(address_result, &raw_invitation, &mut transition);
            }
            Intent::JoinCompleted { address, result }
                if self.pending_op == Some(PendingOp::JoiningSession) =>
            {
                self.finish_join(address, result, &mut transition);
            }
            Intent::SelectLoginPosition(callsign) => {
                self.select_login_position(&callsign, &mut transition);
            }
            Intent::ConfirmPositionLogin => {
                self.confirm_position_login(&mut transition);
            }
            Intent::CopyHostAddress | Intent::CopyHostJoinString => {
                if let Some(InstructorRoleState {
                    hosting: HostingState::Hosting(invitation),
                    ..
                }) = self.role.instructor()
                {
                    let text = match intent {
                        Intent::CopyHostAddress => &invitation.address,
                        _ => &invitation.join_string,
                    };
                    transition
                        .effects
                        .push(Effect::CopyToClipboard(text.clone()));
                }
            }
            Intent::WebSocketConnected if self.stream == StreamState::Connecting => {
                self.set_stream(StreamState::Connected);
                transition.changed = true;
            }
            Intent::ServerEventReceived(event) => self.server_event(*event, &mut transition),
            Intent::WebSocketDisconnected { error } => {
                self.set_stream(StreamState::Disconnected);
                if let Some(instructor) = self.role.instructor_mut() {
                    instructor.interaction.clear_pending_route();
                } else if let ClientRole::Student(StudentRoleState::SelectPosition {
                    submitting,
                    ..
                }) = &mut self.role
                {
                    *submitting = false;
                }
                self.error = Some(
                    error
                        .unwrap_or_else(|| "Disconnected from the session stream.".into())
                        .into(),
                );
                transition.changed = true;
            }
            Intent::CommandSendFailed(error) => {
                if let Some(instructor) = self.role.instructor_mut() {
                    instructor.interaction.clear_pending_route();
                } else if let ClientRole::Student(StudentRoleState::SelectPosition {
                    submitting,
                    ..
                }) = &mut self.role
                {
                    *submitting = false;
                }
                self.error = Some(error.into());
                transition.changed = true;
            }
            Intent::ToggleRunwayPicker => {
                if self.joined_student().is_some()
                    && runway_picker_airport(
                        self.sector.as_ref(),
                        self.selected,
                        self.session.as_deref(),
                    )
                    .is_some()
                {
                    if let Some(student) = self.role.student_interaction_mut() {
                        if student.runways_seeded {
                            student.runway_picker_open = !student.runway_picker_open;
                            transition.changed = true;
                        }
                    }
                }
            }
            Intent::DismissRunwayPicker => {
                if let Some(student) = self.role.student_interaction_mut() {
                    if student.runway_picker_open {
                        student.runway_picker_open = false;
                        transition.changed = true;
                    }
                }
            }
            Intent::ToggleActiveRunway { runway, kind } => {
                if self.joined_student().is_some() {
                    if let Some(airport) = runway_picker_airport(
                        self.sector.as_ref(),
                        self.selected,
                        self.session.as_deref(),
                    ) {
                        if let Some(student) = self.role.student_interaction_mut() {
                            if student.runways_seeded {
                                transition.changed = student
                                    .active_runways_mut_for(&airport.id)
                                    .toggle(&runway, kind, &airport.runways);
                            }
                        }
                    }
                }
            }
            Intent::ToggleTrafficList(kind) => {
                if self.traffic().is_some() && self.airport().is_some() {
                    transition.changed = self.lists.toggle_open(kind);
                    if !self.lists.panel(kind).open {
                        self.close_list_editor_if_matching(Some(kind), &mut transition);
                    }
                }
            }
            Intent::CloseTrafficList(kind) => {
                transition.changed = self.lists.close(kind);
                if transition.changed {
                    self.close_list_editor_if_matching(Some(kind), &mut transition);
                }
            }
            Intent::ToggleTrafficListCollapsed(kind) => {
                transition.changed = self.lists.toggle_collapsed(kind);
                if self.lists.panel(kind).collapsed {
                    self.close_list_editor_if_matching(Some(kind), &mut transition);
                }
            }
            Intent::ToggleAirspaceMenu => {
                if self.airport().is_some() {
                    self.airspace_menu_open = !self.airspace_menu_open;
                    transition.changed = true;
                }
            }
            Intent::DismissAirspaceMenu => {
                if self.airspace_menu_open {
                    self.airspace_menu_open = false;
                    transition.changed = true;
                }
            }
            Intent::ToggleAirspaceLayer(layer) => {
                if self.airport().is_some() {
                    self.airspace.toggle(layer);
                    transition.changed = true;
                }
            }
            Intent::ToggleFlightPlan => {
                if self.traffic().is_some() && self.airport().is_some() {
                    self.flight_plan_open = !self.flight_plan_open;
                    transition.changed = true;
                }
            }
            Intent::OpenFlightPlan => {
                if self.traffic().is_some() && self.airport().is_some() && !self.flight_plan_open {
                    self.flight_plan_open = true;
                    transition.changed = true;
                }
            }
            Intent::CloseFlightPlan => {
                if self.flight_plan_open {
                    self.flight_plan_open = false;
                    transition.changed = true;
                }
            }
            Intent::SetTrafficListFilter { kind, filter } => {
                transition.changed = self.lists.set_filter(kind, filter);
            }
            Intent::OpenListCellEditor {
                list,
                aircraft_id,
                cell,
            } => {
                self.open_list_cell_editor(list, aircraft_id, cell, &mut transition);
            }
            Intent::DismissListCellEditor => {
                self.close_list_editor_if_matching(None, &mut transition);
            }
            Intent::ChooseListCellOption(value) => {
                self.choose_list_cell_option(value, &mut transition);
            }
            Intent::ChooseListStatusOption(status) => {
                self.choose_list_status_option(status, &mut transition);
            }
            Intent::SubmitListCellInput(raw) => {
                self.submit_list_cell_input(&raw, &mut transition);
            }
            Intent::ClearListCellValue => {
                self.submit_list_cell_input("", &mut transition);
            }
            Intent::ToggleAtcNeighbors => {
                if let Some(session) = self.session.as_deref() {
                    let catalog_len = effective_atc_positions(
                        &session.state.atc_positions,
                        session.state.airport_icao.as_deref(),
                    )
                    .len();
                    if let Some(instructor) = self.role.instructor_mut() {
                        instructor.atc_neighbors_open = !instructor.atc_neighbors_open;
                        instructor.atc_neighbors_filter.clear();
                        if instructor.atc_neighbors_open {
                            transition.push(Effect::OpenAtcNeighborsFilter {
                                placeholder: atc_neighbors_filter_placeholder(catalog_len),
                            });
                        } else {
                            transition.push(Effect::CloseAtcNeighborsFilter);
                            transition.push(Effect::FocusWorkspace);
                        }
                    }
                }
            }
            Intent::DismissAtcNeighbors => {
                if let Some(instructor) = self.role.instructor_mut() {
                    if instructor.atc_neighbors_open {
                        instructor.atc_neighbors_open = false;
                        instructor.atc_neighbors_filter.clear();
                        transition.push(Effect::CloseAtcNeighborsFilter);
                        transition.push(Effect::FocusWorkspace);
                    }
                }
            }
            Intent::SetAtcNeighborsFilter(query) => {
                if let Some(instructor) = self.role.instructor_mut() {
                    if instructor.atc_neighbors_open && instructor.atc_neighbors_filter != query {
                        instructor.atc_neighbors_filter = query;
                        transition.changed = true;
                    }
                }
            }
            Intent::ToggleEmulatedNeighbor(callsign) => {
                if self.role.instructor().is_some() {
                    if let Some(session) = self.session.as_deref() {
                        let student_callsign = session
                            .state
                            .student_position
                            .as_ref()
                            .and_then(|pos| pos.position_callsign.as_ref());
                        if let Some(command) = toggle_emulated_neighbor(
                            &session.state.emulated_neighbors,
                            &session.state.atc_positions,
                            session.state.airport_icao.as_deref(),
                            student_callsign,
                            &callsign,
                        ) {
                            transition.push(Effect::SendTrainerCommand(Box::new(command)));
                        }
                    }
                }
            }
            Intent::ToggleTransfersHud => {
                if self.session.is_some() {
                    if let Some(instructor) = self.role.instructor_mut() {
                        instructor.transfers_hud_open = !instructor.transfers_hud_open;
                        transition.changed = true;
                    }
                }
            }
            Intent::CloseTransfersHud => {
                if let Some(instructor) = self.role.instructor_mut() {
                    if instructor.transfers_hud_open {
                        instructor.transfers_hud_open = false;
                        transition.changed = true;
                    }
                }
            }
            Intent::TransferHudAction {
                aircraft_id,
                action,
            } => {
                if self.role.instructor().is_some() {
                    if let Some(command) = self
                        .session
                        .as_deref()
                        .and_then(|session| {
                            session
                                .state
                                .aircraft
                                .iter()
                                .find(|entry| entry.aircraft_id == aircraft_id)
                        })
                        .and_then(|aircraft| command_for_transfer_hud_action(aircraft, action))
                    {
                        transition.push(Effect::SendTrainerCommand(Box::new(command)));
                    }
                }
            }
            Intent::Key(key, map) => return self.apply_key(key, map),
            command => self.interact(command, &mut transition),
        }
        transition
    }

    fn finish_file_picker(
        &mut self,
        kind: FileKind,
        result: Result<Option<PathBuf>, String>,
        transition: &mut Transition,
    ) {
        let expected = match kind {
            FileKind::Sector => PendingOp::PickingSectorFile,
            FileKind::Scenario => PendingOp::PickingScenarioFile,
        };
        if self.pending_op == Some(expected) {
            self.pending_op = None;
            transition.changed = true;
            match result {
                Ok(Some(path)) => self.start_file_load(kind, path, transition),
                Ok(None) => {}
                Err(error) => self.error = Some(error.into()),
            }
        }
    }

    fn finish_sector_load(
        &mut self,
        file_name: SharedString,
        result: Result<Box<Sector>, String>,
        transition: &mut Transition,
    ) {
        self.pending_op = None;
        transition.changed = true;
        match result {
            Ok(sector) => {
                self.sector = Some((file_name, Arc::from(sector)));
                self.flight_plan_open = false;
                self.airspace_menu_open = false;
                if let Some(instructor) = self.role.instructor_mut() {
                    instructor.scenario = None;
                    self.scenario_summary = None;
                    instructor.interaction = InstructorInteraction::default();
                    if instructor.atc_neighbors_open {
                        instructor.atc_neighbors_open = false;
                        instructor.atc_neighbors_filter.clear();
                        transition.push(WorkspaceEffect::CloseAtcNeighborsFilter);
                    }
                }
                transition.push(WorkspaceEffect::ResetTrafficLayout);
                self.select_airport(0, transition);
                if let Some(instructor) = self.role.instructor_mut() {
                    if let Some(path) = instructor.pending_scenario.take() {
                        self.start_file_load(FileKind::Scenario, path, transition);
                    } else if self.auto_host {
                        self.start_host(transition);
                    }
                } else {
                    self.connect_student(transition);
                }
            }
            Err(error) => {
                self.error = Some(format!("Could not open sector. {error}").into());
            }
        }
    }

    fn finish_scenario_load(
        &mut self,
        result: Result<(usize, Box<ResolvedScenario>), String>,
        transition: &mut Transition,
    ) {
        self.pending_op = None;
        transition.changed = true;
        match result {
            Ok((airport, scenario)) => {
                if let Some(instructor) = self.role.instructor_mut() {
                    instructor.interaction = InstructorInteraction::default();
                    self.scenario_summary = Some(
                        format!(
                            "{} · {} · {} aircraft",
                            scenario.name,
                            scenario.airport_icao,
                            scenario.aircraft.len()
                        )
                        .into(),
                    );
                    instructor.scenario = Some(Arc::from(scenario));
                    self.select_airport(airport, transition);
                    if self.auto_host {
                        self.start_host(transition);
                    }
                }
            }
            Err(error) => {
                self.error = Some(format!("Could not load scenario. {error}").into());
            }
        }
    }

    fn finish_join(
        &mut self,
        address: String,
        result: Result<Box<JoinStudentResponse>, String>,
        transition: &mut Transition,
    ) {
        self.pending_op = None;
        transition.changed = true;
        match result {
            Ok(admission) => {
                self.suspended_scenario = None;
                self.scenario_summary = None;
                self.lists = TrafficListsState::student_default();
                self.flight_plan_open = false;
                self.airspace_menu_open = false;
                self.role = ClientRole::Student(StudentRoleState::Admitted {
                    address,
                    admission,
                    interaction: Box::default(),
                });
                transition.push(WorkspaceEffect::CloseJoinFormInputs);
                transition.push(WorkspaceEffect::CloseListCellInput);
                transition.push(WorkspaceEffect::FocusWorkspace);
                self.connect_student(transition);
            }
            Err(error) => self.error = Some(error.into()),
        }
    }

    fn start_file_load(&mut self, kind: FileKind, path: PathBuf, transition: &mut Transition) {
        let (pending, effect) = match kind {
            FileKind::Sector => (
                PendingOp::LoadingSector,
                WorkspaceEffect::LoadSector { path },
            ),
            FileKind::Scenario => {
                let Some((_, sector)) = &self.sector else {
                    return;
                };
                (
                    PendingOp::LoadingScenario,
                    WorkspaceEffect::LoadScenario {
                        path,
                        sector: Arc::clone(sector),
                    },
                )
            }
        };
        self.error = None;
        self.pending_op = Some(pending);
        transition.push(effect);
    }

    fn select_airport(&mut self, index: usize, transition: &mut Transition) {
        let Some(airport) = self
            .sector
            .as_ref()
            .and_then(|(_, sector)| sector.airports.get(index))
        else {
            return;
        };
        if self.selected != index {
            self.airspace_menu_open = false;
            if let Some(instructor) = self.role.instructor_mut() {
                instructor.interaction = InstructorInteraction::default();
            } else if let Some(student) = self.role.student_interaction_mut() {
                student.runway_picker_open = false;
                student.dismiss_menu();
                student.edit_hint = None;
                if student.active_cell_editor.take().is_some() {
                    transition.push(WorkspaceEffect::CloseListCellInput);
                }
            }
        }
        self.selected = index;
        self.anchor_error = airport
            .anchors
            .as_ref()
            .err()
            .map(|error| error.to_string().into());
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
        self.camera = SectorCamera::default();
        transition.push(WorkspaceEffect::ScrollAirportIntoView(index));
        transition.push(WorkspaceEffect::CancelPointerGesture);
    }

    fn start_host(&mut self, transition: &mut Transition) {
        if !self.can_join() {
            return;
        }
        let Some((_, sector)) = &self.sector else {
            return;
        };
        let Some(instructor) = self.role.instructor_mut() else {
            return;
        };
        let airport = match instructor.scenario.as_deref() {
            Some(scenario) => sector
                .find_airport(&scenario.airport_icao)
                .map(|(_, airport)| airport),
            None => sector.airports.get(self.selected),
        };
        let anchors = match airport.map(Airport::ground_anchors).transpose() {
            Ok(anchors) => anchors.unwrap_or_default(),
            Err(error) => {
                self.error =
                    Some(format!("Could not load the session anchor catalog. {error}").into());
                transition.changed = true;
                return;
            }
        };
        let traffic_patterns = airport
            .map(|airport| airport.traffic_patterns.clone())
            .unwrap_or_default();
        let vfr_points = airport
            .map(Airport::vfr_reporting_points)
            .unwrap_or_default();
        instructor.hosting = HostingState::Starting;
        self.error = None;
        transition.push(WorkspaceEffect::StartHost(Box::new(StartHostEffect {
            identity: sector.identity.clone(),
            scenario: instructor.scenario.clone(),
            catalog: SessionCatalog {
                anchors,
                atc_positions: sector.atc_positions.clone(),
                traffic_patterns,
                vfr_points,
            },
            session_log_dir: self.session_log_dir.clone(),
        })));
    }

    fn host_started(
        &mut self,
        result: Result<Box<HostStartedPayload>, String>,
        transition: &mut Transition,
    ) {
        let Some(instructor) = self.role.instructor_mut() else {
            return;
        };
        if !matches!(instructor.hosting, HostingState::Starting) {
            return;
        }
        match result {
            Ok(host) => {
                let HostStartedPayload {
                    address,
                    join_string,
                    session_id,
                    trainer_token,
                } = *host;
                instructor.hosting = HostingState::Hosting(HostedInvitation {
                    address: address.clone().into(),
                    join_string: join_string.into(),
                    session_id: session_id.clone(),
                });
                self.connect(address, trainer_token, session_id, transition);
            }
            Err(error) => {
                instructor.hosting = HostingState::Local;
                self.error = Some(error.into());
                transition.changed = true;
            }
        }
    }

    fn open_join_form(&mut self, transition: &mut Transition) {
        if let Some(instructor) = self.role.instructor_mut() {
            if instructor.atc_neighbors_open {
                instructor.atc_neighbors_open = false;
                instructor.atc_neighbors_filter.clear();
                transition.push(WorkspaceEffect::CloseAtcNeighborsFilter);
            }
            self.suspended_scenario = Some((
                instructor.pending_scenario.take(),
                instructor.scenario.take(),
            ));
        }
        self.role = ClientRole::Student(StudentRoleState::JoinForm);
        self.flight_plan_open = false;
        self.airspace_menu_open = false;
        self.error = None;
        transition.push(WorkspaceEffect::CancelPointerGesture);
        transition.push(WorkspaceEffect::OpenJoinFormInputs);
    }

    fn close_join_form(&mut self, transition: &mut Transition) {
        if self.pending_op.is_some()
            || !matches!(self.role, ClientRole::Student(StudentRoleState::JoinForm))
        {
            return;
        }
        let (pending_scenario, scenario) = self.suspended_scenario.take().unwrap_or_default();
        self.lists = TrafficListsState::default();
        self.flight_plan_open = false;
        self.airspace_menu_open = false;
        self.role = ClientRole::Instructor(Box::new(InstructorRoleState {
            pending_scenario,
            scenario,
            ..Default::default()
        }));
        self.error = None;
        transition.push(WorkspaceEffect::CloseJoinFormInputs);
        transition.push(WorkspaceEffect::FocusWorkspace);
    }

    fn submit_join(
        &mut self,
        address: Result<String, &'static str>,
        invitation: &str,
        transition: &mut Transition,
    ) {
        if self.pending_op.is_some()
            || !matches!(self.role, ClientRole::Student(StudentRoleState::JoinForm))
        {
            return;
        }
        transition.changed = true;
        let invitation = invitation.trim();
        match address {
            Ok(address) if !invitation.is_empty() => {
                self.pending_op = Some(PendingOp::JoiningSession);
                self.error = None;
                transition.push(WorkspaceEffect::JoinStudent {
                    address,
                    invitation: invitation.to_owned(),
                });
            }
            Ok(_) => self.error = Some("Enter the student invitation.".into()),
            Err(error) => self.error = Some(error.into()),
        }
    }

    fn connect_student(&mut self, transition: &mut Transition) {
        if self.stream != StreamState::Disconnected || self.admitted_student().is_none() {
            return;
        }
        if let ClientRole::Student(
            StudentRoleState::Admitted {
                address, admission, ..
            }
            | StudentRoleState::SelectPosition {
                address, admission, ..
            },
        ) = &self.role
        {
            self.connect(
                address.clone(),
                admission.student_token.as_str().to_owned(),
                admission.session_id.clone(),
                transition,
            );
        }
    }

    fn select_login_position(&mut self, callsign: &AtcCallsign, transition: &mut Transition) {
        let Some(session) = self.session.as_deref() else {
            return;
        };
        let ClientRole::Student(StudentRoleState::SelectPosition {
            selected_callsign,
            submitting,
            ..
        }) = &mut self.role
        else {
            return;
        };
        if *submitting {
            return;
        }
        let catalog = effective_atc_positions(
            &session.state.atc_positions,
            session.state.airport_icao.as_deref(),
        );
        let Some(canonical) = catalog
            .iter()
            .find(|pos| pos.callsign.as_str().eq_ignore_ascii_case(callsign.as_str()))
            .map(|pos| pos.callsign.clone())
        else {
            return;
        };
        if selected_callsign.as_ref() != Some(&canonical) {
            *selected_callsign = Some(canonical);
            self.error = None;
            transition.changed = true;
        }
    }

    fn confirm_position_login(&mut self, transition: &mut Transition) {
        let Some(session) = self.session.as_deref() else {
            return;
        };
        let catalog = effective_atc_positions(
            &session.state.atc_positions,
            session.state.airport_icao.as_deref(),
        );
        let ClientRole::Student(StudentRoleState::SelectPosition {
            selected_callsign,
            submitting,
            ..
        }) = &mut self.role
        else {
            return;
        };
        if *submitting {
            return;
        }
        let Some(callsign) = selected_callsign.as_ref().and_then(|chosen| {
            catalog
                .iter()
                .find(|pos| pos.callsign.as_str().eq_ignore_ascii_case(chosen.as_str()))
                .map(|pos| pos.callsign.clone())
        }) else {
            return;
        };
        *submitting = true;
        self.error = None;
        transition.push(WorkspaceEffect::SendStudentCommand(Box::new(
            StudentCommand::SelectPosition { callsign },
        )));
    }

    fn sync_student_position_state(&mut self, transition: &mut Transition) {
        let Some(session) = self.session.as_deref() else {
            return;
        };
        let Some(student_position) = session.state.student_position.as_ref() else {
            return;
        };
        let airport_icao = session.state.airport_icao.as_deref();
        let atc_positions = &session.state.atc_positions;

        if student_position.position_callsign.is_none() {
            let catalog = effective_atc_positions(atc_positions, airport_icao);
            if catalog.is_empty() {
                return;
            }
            let position_type = student_position.position_type;
            match &mut self.role {
                ClientRole::Student(StudentRoleState::SelectPosition {
                    selected_callsign,
                    submitting,
                    ..
                }) => {
                    *submitting = false;
                    let still_valid = selected_callsign.as_ref().is_some_and(|chosen| {
                        catalog
                            .iter()
                            .any(|pos| pos.callsign.as_str().eq_ignore_ascii_case(chosen.as_str()))
                    });
                    if !still_valid {
                        *selected_callsign =
                            preselect_login_position(&catalog, airport_icao, position_type);
                    }
                }
                ClientRole::Student(StudentRoleState::Admitted { .. }) => {
                    let prev = std::mem::replace(
                        &mut self.role,
                        ClientRole::Student(StudentRoleState::JoinForm),
                    );
                    if let ClientRole::Student(StudentRoleState::Admitted {
                        address,
                        admission,
                        mut interaction,
                    }) = prev
                    {
                        interaction.dismiss_menu();
                        interaction.runway_picker_open = false;
                        if interaction.active_cell_editor.take().is_some() {
                            transition.push(WorkspaceEffect::CloseListCellInput);
                        }
                        self.role = ClientRole::Student(StudentRoleState::SelectPosition {
                            address,
                            admission,
                            selected_callsign: preselect_login_position(
                                &catalog,
                                airport_icao,
                                position_type,
                            ),
                            submitting: false,
                            interaction,
                        });
                        transition.changed = true;
                    }
                }
                ClientRole::Instructor(_) | ClientRole::Student(StudentRoleState::JoinForm) => {}
            }
        } else if matches!(
            self.role,
            ClientRole::Student(StudentRoleState::SelectPosition { .. })
        ) {
            let prev = std::mem::replace(
                &mut self.role,
                ClientRole::Student(StudentRoleState::JoinForm),
            );
            if let ClientRole::Student(StudentRoleState::SelectPosition {
                address,
                admission,
                interaction,
                ..
            }) = prev
            {
                self.role = ClientRole::Student(StudentRoleState::Admitted {
                    address,
                    admission,
                    interaction,
                });
                self.error = None;
                transition.push(WorkspaceEffect::FocusWorkspace);
            }
        }
    }

    fn connect(
        &mut self,
        address: String,
        token: String,
        session_id: SessionId,
        transition: &mut Transition,
    ) {
        self.session = None;
        self.set_stream(StreamState::Connecting);
        if let Some(instructor) = self.role.instructor_mut() {
            instructor.interaction = InstructorInteraction::default();
            if instructor.atc_neighbors_open {
                instructor.atc_neighbors_open = false;
                instructor.atc_neighbors_filter.clear();
                transition.push(WorkspaceEffect::CloseAtcNeighborsFilter);
            }
        }
        transition.push(WorkspaceEffect::ResetTrafficLayout);
        transition.push(WorkspaceEffect::ConnectWebSocket(Box::new(
            ConnectWebSocketEffect {
                address,
                token,
                session_id,
            },
        )));
    }

    fn set_stream(&mut self, state: StreamState) {
        self.stream = state;
    }

    fn server_event(&mut self, event: ServerEvent, transition: &mut Transition) {
        match event {
            ServerEvent::SessionState(snapshot) => {
                let airport = snapshot.airport_icao.clone();
                let active_runway = snapshot.active_runway.clone();
                if let Some(instructor) = self.role.instructor_mut() {
                    instructor.interaction.clear_pending_route();
                    if instructor.interaction.retain_selection(&snapshot.aircraft) {
                        transition.push(WorkspaceEffect::CloseAirborneInput);
                    }
                } else if let Some(student) = self.role.student_interaction_any_mut() {
                    if student.retain_selection(&snapshot.aircraft) {
                        transition.push(WorkspaceEffect::CloseListCellInput);
                    }
                }
                self.session = Some(Arc::new(CachedSession::from_snapshot(*snapshot)));
                self.sync_student_position_state(transition);
                if let Some(icao) = airport {
                    if let Some((_, sector)) = &self.sector {
                        if let Some((index, _)) = sector.find_airport(&icao) {
                            if index != self.selected {
                                self.select_airport(index, transition);
                            }
                        } else {
                            self.error = Some(
                                format!(
                                    "Session requires airport {icao}, which is not in sector {}.",
                                    sector.identity.name
                                )
                                .into(),
                            );
                        }
                    }
                }
                if let Some(picker_airport) = runway_picker_airport(
                    self.sector.as_ref(),
                    self.selected,
                    self.session.as_deref(),
                ) {
                    if let Some(student) = self.role.student_interaction_any_mut() {
                        if !student.runways_seeded {
                            student.seed_runways(
                                &picker_airport.id,
                                ActiveRunways::from_session_runway(
                                    &active_runway,
                                    &picker_airport.runways,
                                ),
                            );
                        }
                    }
                }
                transition.changed = true;
            }
            ServerEvent::CommandRejected(rejected) => {
                if let Some(instructor) = self.role.instructor_mut() {
                    instructor.interaction.clear_pending_route();
                } else if let ClientRole::Student(StudentRoleState::SelectPosition {
                    submitting,
                    ..
                }) = &mut self.role
                {
                    *submitting = false;
                }
                self.error = Some(format!("Command rejected: {}", rejected.message).into());
                transition.changed = true;
            }
            ServerEvent::Hello(_) | ServerEvent::SystemNotice(_) => {}
            other => {
                let Some(session) = self.session.as_mut() else {
                    return;
                };
                let session = Arc::make_mut(session);
                transition.changed = session.apply_event(&other);
                if transition.changed {
                    match &other {
                        ServerEvent::SessionUpdated(payload) => {
                            if let Some(neighbors) = payload.emulated_neighbors.as_ref() {
                                if neighbors.is_empty() {
                                    if let Some(student) = self.role.student_interaction_mut() {
                                        student.transfer_submenu_open = false;
                                    }
                                }
                                if neighbors.len() < 2 {
                                    if let Some(instructor) = self.role.instructor_mut() {
                                        instructor.interaction.transfer_submenu_open = false;
                                    }
                                }
                            }
                            if payload.student_position.is_some() {
                                self.sync_student_position_state(transition);
                            }
                        }
                        ServerEvent::AircraftUpdated(payload) => {
                            if let Some(instructor) = self.role.instructor_mut() {
                                instructor.interaction.reconcile_pending_route(&payload.aircraft);
                                if instructor
                                    .interaction
                                    .retain_selection(&session.state.aircraft)
                                {
                                    transition.push(WorkspaceEffect::CloseAirborneInput);
                                }
                            } else if let Some(student) = self.role.student_interaction_any_mut() {
                                if student.retain_selection(&session.state.aircraft) {
                                    transition.push(WorkspaceEffect::CloseListCellInput);
                                }
                            }
                        }
                        ServerEvent::AircraftRemoved(_) => {
                            if let Some(instructor) = self.role.instructor_mut() {
                                if instructor
                                    .interaction
                                    .retain_selection(&session.state.aircraft)
                                {
                                    transition.push(WorkspaceEffect::CloseAirborneInput);
                                }
                            } else if let Some(student) = self.role.student_interaction_any_mut() {
                                if student.retain_selection(&session.state.aircraft) {
                                    transition.push(WorkspaceEffect::CloseListCellInput);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn dismiss_offscreen_target(&mut self, map: Bounds<Pixels>) {
        let Some(target) = self
            .role
            .instructor()
            .and_then(|instructor| instructor.interaction.pushback_target_index())
        else {
            return;
        };
        let visible = self
            .airport_bounds
            .zip(airport_anchors(self.airport()).get(target))
            .is_some_and(|(bounds, anchor)| {
                let transform = self.camera.layout(bounds, viewport(map));
                map.contains(&project_map_point(transform, map.origin, anchor.position))
            });
        if !visible {
            if let Some(instructor) = self.role.instructor_mut() {
                instructor.interaction.dismiss_pushback_target();
            }
        }
    }

    fn close_list_editor_if_matching(
        &mut self,
        list: Option<TrafficListKind>,
        transition: &mut Transition,
    ) {
        let Some(student) = self.role.student_interaction_mut() else {
            return;
        };
        let should_close = student
            .active_cell_editor
            .as_ref()
            .is_some_and(|editor| {
                list.is_none_or(|kind| editor.host == MarkEditorHost::List(kind))
            });
        if should_close {
            student.active_cell_editor = None;
            transition.push(WorkspaceEffect::CloseListCellInput);
            transition.push(WorkspaceEffect::FocusWorkspace);
        }
    }

    fn open_list_cell_editor(
        &mut self,
        list: TrafficListKind,
        aircraft_id: AircraftId,
        cell: EditableListCell,
        transition: &mut Transition,
    ) {
        if self.joined_student().is_none() || !cell.allowed_in_list(list) {
            return;
        }
        let visibility = self.visibility_policy();
        let Some(airport) = self.runway_picker_airport().or_else(|| self.airport()) else {
            return;
        };
        let Some(target) = self
            .aircraft()
            .iter()
            .find(|entry| entry.aircraft_id == aircraft_id && visibility.is_visible(entry))
        else {
            return;
        };
        let is_assumed = target.student.label_control == LabelControlState::Assumed;
        let is_vfr = target.flight_plan.flight_rules == FlightRuleType::Vfr;
        let uses_text = cell_uses_text_input(cell, airport);
        let initial_value = if is_assumed && uses_text {
            cell_initial_text(cell, target)
        } else {
            String::new()
        };

        let Some(student) = self.role.student_interaction_mut() else {
            return;
        };
        let had_editor = student.active_cell_editor.is_some();
        student.selected_aircraft = Some(aircraft_id.clone());
        student.runway_picker_open = false;
        student.dismiss_menu();

        if is_vfr && matches!(cell, EditableListCell::Sid | EditableListCell::Climb) {
            student.active_cell_editor = None;
            student.edit_hint = None;
            transition.changed = true;
            if had_editor {
                transition.push(WorkspaceEffect::CloseListCellInput);
            }
            return;
        }

        if !is_assumed {
            student.active_cell_editor = None;
            student.edit_hint = Some((list, ASSUME_TO_EDIT_HINT.into()));
            transition.changed = true;
            if had_editor {
                transition.push(WorkspaceEffect::CloseListCellInput);
            }
            return;
        }

        student.edit_hint = None;
        student.active_cell_editor = Some(ActiveCellEditor {
            host: MarkEditorHost::List(list),
            aircraft_id,
            cell,
            error: None,
        });
        if uses_text {
            transition.push(WorkspaceEffect::OpenListCellInput {
                initial_value,
                placeholder: cell.placeholder(),
            });
        } else {
            transition.changed = true;
            if had_editor {
                transition.push(WorkspaceEffect::CloseListCellInput);
            }
        }
    }

    fn choose_list_cell_option(&mut self, value: Option<String>, transition: &mut Transition) {
        if self.joined_student().is_none() {
            return;
        }
        let Some((host, aircraft_id, cell)) = self
            .role
            .student_interaction()
            .and_then(|student| student.active_cell_editor.as_ref())
            .map(|editor| (editor.host, editor.aircraft_id.clone(), editor.cell))
        else {
            return;
        };
        let is_assumed = self.aircraft().iter().any(|entry| {
            entry.aircraft_id == aircraft_id
                && entry.student.label_control == LabelControlState::Assumed
        });
        let Some(student) = self.role.student_interaction_mut() else {
            return;
        };
        student.active_cell_editor = None;
        if host == MarkEditorHost::MapMenu {
            student.dismiss_menu();
        }
        transition.push(WorkspaceEffect::CloseListCellInput);
        transition.push(WorkspaceEffect::FocusWorkspace);
        if !is_assumed {
            if let MarkEditorHost::List(list) = host {
                student.edit_hint = Some((list, ASSUME_TO_EDIT_HINT.into()));
            }
            return;
        }
        if let Some(changes) = build_cell_option_changes(cell, value) {
            transition.push(WorkspaceEffect::SendStudentCommand(Box::new(
                StudentCommand::UpdateAircraft {
                    aircraft_id,
                    changes,
                },
            )));
        }
    }

    fn choose_list_status_option(&mut self, status: StudentStatus, transition: &mut Transition) {
        if self.joined_student().is_none() {
            return;
        }
        let Some((host, aircraft_id)) = self
            .role
            .student_interaction()
            .and_then(|student| student.active_cell_editor.as_ref())
            .filter(|editor| editor.cell == EditableListCell::Status)
            .map(|editor| (editor.host, editor.aircraft_id.clone()))
        else {
            return;
        };
        let is_assumed = self.aircraft().iter().any(|entry| {
            entry.aircraft_id == aircraft_id
                && entry.student.label_control == LabelControlState::Assumed
        });
        let Some(student) = self.role.student_interaction_mut() else {
            return;
        };
        student.active_cell_editor = None;
        if host == MarkEditorHost::MapMenu {
            student.dismiss_menu();
        }
        transition.push(WorkspaceEffect::CloseListCellInput);
        transition.push(WorkspaceEffect::FocusWorkspace);
        if !is_assumed {
            if let MarkEditorHost::List(list) = host {
                student.edit_hint = Some((list, ASSUME_TO_EDIT_HINT.into()));
            }
            return;
        }
        let changes = build_status_changes(status);
        transition.push(WorkspaceEffect::SendStudentCommand(Box::new(
            StudentCommand::UpdateAircraft {
                aircraft_id,
                changes,
            },
        )));
    }

    fn submit_list_cell_input(&mut self, raw: &str, transition: &mut Transition) {
        if self.joined_student().is_none() {
            return;
        }
        let Some((host, aircraft_id, cell)) = self
            .role
            .student_interaction()
            .and_then(|student| student.active_cell_editor.as_ref())
            .map(|editor| (editor.host, editor.aircraft_id.clone(), editor.cell))
        else {
            return;
        };
        let is_assumed = self.aircraft().iter().any(|entry| {
            entry.aircraft_id == aircraft_id
                && entry.student.label_control == LabelControlState::Assumed
        });
        if !is_assumed {
            if let Some(student) = self.role.student_interaction_mut() {
                student.active_cell_editor = None;
                match host {
                    MarkEditorHost::List(list) => {
                        student.edit_hint = Some((list, ASSUME_TO_EDIT_HINT.into()));
                    }
                    MarkEditorHost::MapMenu => {
                        student.dismiss_menu();
                    }
                }
            }
            transition.push(WorkspaceEffect::CloseListCellInput);
            transition.push(WorkspaceEffect::FocusWorkspace);
            return;
        }
        match build_cell_text_changes(cell, raw) {
            Ok(changes) => {
                if let Some(student) = self.role.student_interaction_mut() {
                    student.active_cell_editor = None;
                    student.edit_hint = None;
                    if host == MarkEditorHost::MapMenu {
                        student.dismiss_menu();
                    }
                }
                transition.push(WorkspaceEffect::CloseListCellInput);
                transition.push(WorkspaceEffect::FocusWorkspace);
                transition.push(WorkspaceEffect::SendStudentCommand(Box::new(
                    StudentCommand::UpdateAircraft {
                        aircraft_id,
                        changes,
                    },
                )));
            }
            Err(message) => {
                if let Some(editor) = self
                    .role
                    .student_interaction_mut()
                    .and_then(|student| student.active_cell_editor.as_mut())
                {
                    editor.error = Some(message.into());
                    transition.changed = true;
                }
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Legacy interaction dispatcher; scheduled for split in post-Phase 5 cleanup (#144)."
    )]
    fn interact(&mut self, intent: WorkspaceIntent, transition: &mut Transition) {
        use WorkspaceIntent as Intent;
        if self.joined_student().is_some() {
            match intent {
                Intent::SelectAircraft(id) => {
                    let visibility = self.visibility_policy();
                    let valid = id.as_ref().is_none_or(|id| {
                        self.aircraft()
                            .iter()
                            .any(|entry| &entry.aircraft_id == id && visibility.is_visible(entry))
                    });
                    if valid {
                        if let Some(student) = self.role.student_interaction_mut() {
                            let had_editor = student.active_cell_editor.is_some();
                            transition.changed = student.select(id);
                            if had_editor {
                                transition.push(WorkspaceEffect::CloseListCellInput);
                            }
                        }
                    }
                }
                Intent::OpenAircraftMenu {
                    aircraft_id,
                    anchor,
                } => {
                    let visibility = self.visibility_policy();
                    let valid_id = aircraft_id.filter(|id| {
                        self.aircraft()
                            .iter()
                            .any(|entry| &entry.aircraft_id == id && visibility.is_visible(entry))
                    });
                    if let Some(student) = self.role.student_interaction_mut() {
                        if let Some(id) = valid_id {
                            let had_editor = student.active_cell_editor.is_some();
                            student.selected_aircraft = Some(id);
                            student.runway_picker_open = false;
                            student.active_cell_editor = None;
                            student.edit_hint = None;
                            student.menu_anchor = Some(anchor);
                            student.transfer_submenu_open = false;
                            if had_editor {
                                transition.push(WorkspaceEffect::CloseListCellInput);
                            }
                            transition.push(WorkspaceEffect::FocusWorkspace);
                            transition.push(WorkspaceEffect::CancelPointerGesture);
                        } else {
                            let had_map_editor = student.has_map_menu_editor();
                            transition.changed = student.dismiss_menu();
                            if had_map_editor {
                                transition.push(WorkspaceEffect::CloseListCellInput);
                                transition.push(WorkspaceEffect::FocusWorkspace);
                            }
                        }
                    }
                }
                Intent::DismissAircraftMenu => {
                    if let Some(student) = self.role.student_interaction_mut() {
                        let had_map_editor = student.has_map_menu_editor();
                        transition.changed = student.dismiss_menu();
                        if had_map_editor {
                            transition.push(WorkspaceEffect::CloseListCellInput);
                            transition.push(WorkspaceEffect::FocusWorkspace);
                        }
                    }
                }
                Intent::ChooseStudentMenuAction(action) => {
                    let visibility = self.visibility_policy();
                    let editor_airport = runway_picker_airport(
                        self.sector.as_ref(),
                        self.selected,
                        self.session.as_deref(),
                    )
                    .or_else(|| {
                        self.sector
                            .as_ref()
                            .and_then(|(_, sector)| sector.airports.get(self.selected))
                    });
                    let session = self.session.as_deref();
                    let emulated_neighbors = session
                        .map_or(&[][..], |session| session.state.emulated_neighbors.as_slice());
                    let selected_id = self
                        .role
                        .student_interaction()
                        .and_then(|student| student.selected_aircraft.clone());
                    let selected = selected_id.as_ref().and_then(|id| {
                        session.and_then(|session| {
                            session
                                .state
                                .aircraft
                                .iter()
                                .find(|entry| &entry.aircraft_id == id && visibility.is_visible(entry))
                        })
                    });
                    let toggle_info = match (&action, selected) {
                        (StudentMenuAction::ToggleMarkEditor(cell), Some(target)) => {
                            let uses_text = match editor_airport {
                                Some(airport) => cell_uses_text_input(*cell, airport),
                                None => !matches!(cell, EditableListCell::Status),
                            };
                            let initial_value = if uses_text {
                                cell_initial_text(*cell, target)
                            } else {
                                String::new()
                            };
                            Some((target.aircraft_id.clone(), uses_text, initial_value))
                        }
                        _ => None,
                    };
                    if let Some(student) = self.role.student_interaction_mut() {
                        let had_map_editor = student.has_map_menu_editor();
                        let outcome = student.choose_menu_action(
                            action,
                            selected,
                            editor_airport,
                            emulated_neighbors,
                        );
                        match outcome {
                            StudentMenuOutcome::Ignored => {}
                            StudentMenuOutcome::Dismissed | StudentMenuOutcome::SubmenuToggled => {
                                transition.changed = true;
                                if had_map_editor {
                                    transition.push(WorkspaceEffect::CloseListCellInput);
                                    transition.push(WorkspaceEffect::FocusWorkspace);
                                }
                            }
                            StudentMenuOutcome::ToggleMarkEditor(cell) => {
                                if let Some((aircraft_id, uses_text, initial_value)) = toggle_info {
                                    let already_open = student.active_cell_editor.as_ref().is_some_and(
                                        |editor| {
                                            editor.host == MarkEditorHost::MapMenu
                                                && editor.aircraft_id == aircraft_id
                                                && editor.cell == cell
                                        },
                                    );
                                    if already_open {
                                        student.active_cell_editor = None;
                                        transition.changed = true;
                                        if had_map_editor {
                                            transition.push(WorkspaceEffect::CloseListCellInput);
                                            transition.push(WorkspaceEffect::FocusWorkspace);
                                        }
                                    } else {
                                        student.active_cell_editor = Some(ActiveCellEditor {
                                            host: MarkEditorHost::MapMenu,
                                            aircraft_id,
                                            cell,
                                            error: None,
                                        });
                                        if uses_text {
                                            transition.push(WorkspaceEffect::OpenListCellInput {
                                                initial_value,
                                                placeholder: cell.placeholder(),
                                            });
                                        } else {
                                            transition.changed = true;
                                            if had_map_editor {
                                                transition.push(WorkspaceEffect::CloseListCellInput);
                                                transition.push(WorkspaceEffect::FocusWorkspace);
                                            }
                                        }
                                    }
                                }
                            }
                            StudentMenuOutcome::OpenFlightPlan => {
                                if had_map_editor {
                                    transition.push(WorkspaceEffect::CloseListCellInput);
                                    transition.push(WorkspaceEffect::FocusWorkspace);
                                }
                                self.flight_plan_open = true;
                                transition.changed = true;
                            }
                            StudentMenuOutcome::DispatchCommand(command) => {
                                if had_map_editor {
                                    transition.push(WorkspaceEffect::CloseListCellInput);
                                }
                                transition.push(WorkspaceEffect::SendStudentCommand(Box::new(command)));
                            }
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        let airport = self
            .sector
            .as_ref()
            .and_then(|(_, sector)| sector.airports.get(self.selected));
        let Some(instructor) = self.role.instructor_mut() else {
            return;
        };
        let in_session = self.session.is_some();
        let emulated_neighbors = self
            .session
            .as_deref()
            .map_or(&[][..], |session| session.state.emulated_neighbors.as_slice());
        let aircraft = aircraft(self.session.as_deref(), instructor.scenario.as_deref());
        let find = |id: &AircraftId| aircraft.iter().find(|entry| &entry.aircraft_id == id);
        let selected = instructor
            .interaction
            .selected_aircraft
            .as_ref()
            .and_then(find);
        let anchors = airport_anchors(airport);
        let interaction = &mut instructor.interaction;
        let camera = self.camera;
        let airport_bounds = self.airport_bounds;
        match intent {
            Intent::SelectAircraft(id) if id.as_ref().is_none_or(|id| find(id).is_some()) => {
                let had_editor = interaction.airborne_editor.is_some();
                let selecting = id.is_some();
                transition.changed = interaction.select(id);
                if had_editor && interaction.airborne_editor.is_none() {
                    transition.push(WorkspaceEffect::CloseAirborneInput);
                }
                if selecting {
                    transition.push(WorkspaceEffect::FocusWorkspace);
                }
            }
            Intent::OpenAircraftMenu {
                aircraft_id,
                anchor,
            } => {
                if interaction.vector_trigger().is_some() {
                    interaction.mode = InteractionMode::Idle;
                    transition.changed = true;
                    return;
                }
                transition.changed = interaction.cancel_pushback() || interaction.cancel_landing();
                if let Some(id) = aircraft_id.filter(|id| find(id).is_some()) {
                    let had_editor = interaction.airborne_editor.is_some();
                    interaction.select(Some(id));
                    if had_editor && interaction.airborne_editor.is_none() {
                        transition.push(WorkspaceEffect::CloseAirborneInput);
                    }
                    interaction.menu_anchor = Some(anchor);
                    interaction.transfer_submenu_open = false;
                    interaction.pattern_submenu_open = false;
                    interaction.airborne_submenu = None;
                    transition.push(WorkspaceEffect::FocusWorkspace);
                    transition.push(WorkspaceEffect::CancelPointerGesture);
                }
            }
            Intent::DismissAircraftMenu => {
                transition.changed = interaction.dismiss_menu();
            }
            Intent::ChooseAircraftMenuAction(action) => {
                let outcome = interaction.choose_menu_action(
                    action,
                    selected,
                    anchors,
                    in_session,
                    emulated_neighbors,
                );
                transition.changed = !matches!(outcome, ContextMenuOutcome::Ignored);
                match outcome {
                    ContextMenuOutcome::DispatchCommand(command) => {
                        transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                    }
                    ContextMenuOutcome::OpenFlightPlan => {
                        self.flight_plan_open = true;
                    }
                    ContextMenuOutcome::ModeChanged => {
                        transition.push(WorkspaceEffect::FocusWorkspace);
                    }
                    ContextMenuOutcome::Ignored
                    | ContextMenuOutcome::Dismissed
                    | ContextMenuOutcome::SubmenuToggled => {}
                }
            }
            Intent::ControlPanelAction(ControlPanelAction::PickLanding(option)) => {
                transition.changed = interaction.toggle_landing_pick(selected, anchors, option);
            }
            Intent::ControlPanelAction(ControlPanelAction::ToggleVectorHeading) => {
                if interaction.vector_trigger().is_some() {
                    interaction.mode = InteractionMode::Idle;
                    transition.changed = true;
                } else if selected.is_some_and(is_vectorable) {
                    if interaction.airborne_editor.take().is_some() {
                        interaction.airborne_edit_hint = None;
                        transition.push(WorkspaceEffect::CloseAirborneInput);
                    }
                    interaction.dismiss_menu();
                    interaction.mode = InteractionMode::VectorHeading {
                        trigger: VectorTrigger::Manual,
                    };
                    transition.push(WorkspaceEffect::FocusWorkspace);
                }
            }
            Intent::ControlPanelAction(ControlPanelAction::SetVectorTurnDirection(direction)) => {
                if interaction.vector_turn_direction != direction {
                    interaction.vector_turn_direction = direction;
                    transition.changed = true;
                }
            }
            Intent::ControlPanelAction(ControlPanelAction::OpenAirborneEditor(field)) => {
                if let Some(aircraft) = selected.filter(|ac| is_vectorable(ac)) {
                    if interaction.vector_trigger().is_some() {
                        interaction.mode = InteractionMode::Idle;
                    }
                    interaction.airborne_editor = Some(field);
                    interaction.airborne_edit_hint = None;
                    let targets = aircraft.physical.airborne_targets;
                    let (initial_value, placeholder) = match field {
                        AirborneEditField::Heading => {
                            let hdg = targets
                                .and_then(|t| t.heading_deg)
                                .unwrap_or_else(|| current_heading_u16(aircraft));
                            (format!("{hdg:03}"), "001–360")
                        }
                        AirborneEditField::Altitude => {
                            #[expect(
                                clippy::cast_possible_truncation,
                                reason = "sanitized finite altitude_ft fits in i32"
                            )]
                            let alt = targets.and_then(|t| t.altitude_ft).unwrap_or_else(|| {
                                if aircraft.physical.altitude_ft.is_finite() {
                                    (aircraft.physical.altitude_ft.max(0.0) / 100.0).round() as i32
                                        * 100
                                } else {
                                    0
                                }
                            });
                            (alt.to_string(), "ft or FL050")
                        }
                        AirborneEditField::Speed => {
                            #[expect(
                                clippy::cast_possible_truncation,
                                clippy::cast_sign_loss,
                                reason = "sanitized ground_speed_kt fits in u16"
                            )]
                            let spd = targets.and_then(|t| t.speed_kt).unwrap_or_else(|| {
                                if aircraft.physical.ground_speed_kt.is_finite() {
                                    aircraft.physical.ground_speed_kt.max(0.0).round() as u16
                                } else {
                                    0
                                }
                            });
                            (spd.to_string(), "kt TAS")
                        }
                    };
                    transition.push(WorkspaceEffect::OpenAirborneInput {
                        initial_value,
                        placeholder,
                    });
                }
            }
            Intent::ControlPanelAction(ControlPanelAction::DismissAirborneEditor) => {
                if interaction.airborne_editor.take().is_some()
                    || interaction.airborne_edit_hint.take().is_some()
                {
                    transition.push(WorkspaceEffect::CloseAirborneInput);
                    transition.push(WorkspaceEffect::FocusWorkspace);
                }
            }
            Intent::SubmitAirborneInput(raw) => {
                if let (Some(field), Some(aircraft)) = (
                    interaction.airborne_editor,
                    selected.filter(|ac| is_vectorable(ac)),
                ) {
                    let perf = AircraftPerformance::for_model(aircraft.model());
                    let result = match field {
                        AirborneEditField::Heading => parse_heading_input(&raw)
                            .map_err(str::to_owned)
                            .and_then(|hdg| {
                                build_assign_heading_command(
                                    aircraft,
                                    hdg,
                                    interaction.vector_turn_direction,
                                )
                                .ok_or_else(|| "Heading out of range".to_owned())
                            }),
                        AirborneEditField::Altitude => {
                            parse_altitude_input(&raw, perf.max_altitude_i32()).and_then(|alt| {
                                build_assign_altitude_command(aircraft, alt)
                                    .ok_or_else(|| "Altitude out of range".to_owned())
                            })
                        }
                        AirborneEditField::Speed => {
                            parse_speed_input(&raw, perf).and_then(|spd| {
                                build_assign_speed_command(aircraft, Some(spd))
                                    .ok_or_else(|| "Speed out of range".to_owned())
                            })
                        }
                    };
                    match result {
                        Ok(command) => {
                            interaction.airborne_editor = None;
                            interaction.airborne_edit_hint = None;
                            transition.push(WorkspaceEffect::CloseAirborneInput);
                            transition.push(WorkspaceEffect::FocusWorkspace);
                            transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                        }
                        Err(hint) => {
                            interaction.airborne_edit_hint = Some(hint.into());
                            transition.changed = true;
                        }
                    }
                }
            }
            Intent::ControlKeyChanged { pressed, cursor } => {
                if let Some(pos) = cursor {
                    interaction.vector_cursor = Some(pos);
                }
                if pressed {
                    if interaction.mode == InteractionMode::Idle
                        && interaction.menu_anchor.is_none()
                        && interaction.airborne_editor.is_none()
                        && selected.is_some_and(is_vectorable)
                    {
                        interaction.mode = InteractionMode::VectorHeading {
                            trigger: VectorTrigger::ControlHold,
                        };
                        transition.changed = true;
                    }
                } else if interaction.vector_trigger() == Some(VectorTrigger::ControlHold) {
                    interaction.mode = InteractionMode::Idle;
                    transition.changed = true;
                }
            }
            Intent::UpdateVectorCursor { cursor } => {
                if interaction.vector_cursor != cursor {
                    interaction.vector_cursor = cursor;
                    if interaction.vector_trigger().is_some() {
                        transition.changed = true;
                    }
                }
            }
            Intent::ClickVectorMap { cursor, map_bounds }
                if interaction.vector_trigger().is_some() =>
            {
                interaction.vector_cursor = Some(cursor);
                transition.stop_propagation = true;
                if let (Some(aircraft), Some(airport), Some(airport_bounds)) =
                    (selected, airport, airport_bounds)
                {
                    if let Some(overlay) = compute_cursor_vector(
                        aircraft,
                        airport,
                        camera,
                        airport_bounds,
                        map_bounds,
                        cursor,
                        interaction.vector_turn_direction,
                    ) {
                        if let Some(command) = build_assign_heading_command(
                            aircraft,
                            overlay.target_heading_deg,
                            interaction.vector_turn_direction,
                        ) {
                            interaction.mode = InteractionMode::Idle;
                            transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                        }
                    }
                }
            }
            Intent::CancelVectoring => {
                if interaction.vector_trigger().is_some() {
                    interaction.mode = InteractionMode::Idle;
                    transition.changed = true;
                }
            }
            Intent::ControlPanelAction(ControlPanelAction::SelectPatternJoinRunway(runway)) => {
                let changed = interaction.pattern_join_runway.as_deref() != Some(runway.as_str())
                    || interaction.pattern_join_direction.is_some();
                interaction.pattern_join_runway = Some(runway);
                interaction.pattern_join_direction = None;
                transition.changed = changed;
            }
            Intent::ControlPanelAction(ControlPanelAction::SelectPatternViaLeg(leg)) => {
                transition.changed = interaction.pattern_via_leg != Some(leg);
                interaction.pattern_via_leg = Some(leg);
            }
            Intent::ControlPanelAction(ControlPanelAction::SelectPatternJoinDirection(direction)) => {
                let changed = interaction.pattern_join_direction != Some(direction);
                interaction.pattern_join_direction = Some(direction);
                transition.changed = changed;
            }
            Intent::ControlPanelAction(action) => {
                let is_transfer_action = matches!(
                    action,
                    ControlPanelAction::AcceptOutboundTransfer
                        | ControlPanelAction::RejectOutboundTransfer
                        | ControlPanelAction::CancelInboundTransfer
                        | ControlPanelAction::InitiateInboundTransfer(_)
                );
                if !is_transfer_action || in_session {
                    if let Some(command) = selected.and_then(|aircraft| {
                        control_panel::command_for_action_in_session(
                            aircraft,
                            action,
                            anchors,
                            emulated_neighbors,
                        )
                    }) {
                        transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                    }
                }
            }
            Intent::ClickPushbackMap { hit_anchor }
                if interaction.pushback_selection().is_some() =>
            {
                transition.changed = true;
                if let Some((index, anchor)) = hit_anchor
                    .and_then(|index| anchors.get(index).map(|anchor| (index, anchor)))
                {
                    if let Some(command) = interaction.pick_pushback_target(index, anchor) {
                        transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                    }
                } else {
                    interaction.cancel_pushback();
                }
            }
            Intent::ChoosePushbackHeading {
                target_index,
                heading,
            } if interaction.pushback_target_index() == Some(target_index) => {
                if let Some(anchor) = anchors.get(target_index) {
                    if let Some(command) = interaction.choose_pushback_heading(anchor, heading) {
                        transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                    }
                }
            }
            Intent::PushbackPopoverOutsideClick {
                in_map,
                button,
                hit_pushback_anchor,
            } => {
                let outcome = interaction.handle_pushback_popover_outside_click(
                    in_map,
                    button,
                    hit_pushback_anchor,
                );
                transition.changed = outcome.changed;
                transition.stop_propagation = outcome.stop_propagation;
            }
            Intent::CancelPushback => transition.changed = interaction.cancel_pushback(),
            Intent::ClickLandingMap { hit_tdz_anchor } if interaction.picking_landing() => {
                transition.changed = true;
                if let Some(command) = hit_tdz_anchor
                    .and_then(|index| anchors.get(index))
                    .and_then(|anchor| interaction.pick_landing_target(selected, anchor))
                {
                    transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                } else {
                    interaction.cancel_landing();
                }
            }
            Intent::CancelLanding => transition.changed = interaction.cancel_landing(),
            Intent::ToggleRoutePicking => {
                transition.changed = interaction.toggle_route_picking(selected);
            }
            Intent::UndoRouteAnchor => {
                if let Some(command) = interaction.undo_route_anchor(selected) {
                    transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                }
            }
            Intent::ClearRoute => {
                if let Some(command) = interaction.clear_route(selected) {
                    transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                }
            }
            Intent::ClickRouteMap {
                hit_taxi_anchor,
                hit_aircraft,
            } if interaction.picking_route() => {
                if let Some(anchor) =
                    hit_taxi_anchor.and_then(|index| airport_anchors(airport).get(index))
                {
                    if let Some(command) = interaction.append_route_anchor(selected, anchor) {
                        transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                    }
                } else if let Some(id) = hit_aircraft.filter(|id| {
                    find(id).is_some() && interaction.selected_aircraft.as_ref() != Some(id)
                }) {
                    transition.changed = interaction.select(Some(id));
                }
            }
            _ => {}
        }
    }

    fn apply_key(&mut self, key: KeyCommand, map: Bounds<Pixels>) -> Transition {
        let mut transition = Transition::default();
        if matches!(key, KeyCommand::Enter) {
            if matches!(self.role, ClientRole::Student(StudentRoleState::JoinForm)) {
                transition.effects.push(WorkspaceEffect::SubmitJoinForm);
            } else if matches!(
                self.role,
                ClientRole::Student(StudentRoleState::SelectPosition { .. })
            ) {
                self.confirm_position_login(&mut transition);
            } else if self
                .role
                .instructor()
                .is_some_and(|role| role.interaction.airborne_editor.is_some())
            {
                transition.stop_propagation = true;
                transition.effects.push(WorkspaceEffect::SubmitAirborneInput);
            } else if self.joined_student().is_some() {
                let is_text_editor = self
                    .role
                    .student_interaction()
                    .and_then(|student| student.active_cell_editor.as_ref())
                    .zip(self.runway_picker_airport().or_else(|| self.airport()))
                    .is_some_and(|(editor, airport)| cell_uses_text_input(editor.cell, airport));
                if is_text_editor {
                    transition.stop_propagation = true;
                    transition
                        .effects
                        .push(WorkspaceEffect::SubmitListCellInput);
                }
            }
            return transition;
        }
        if matches!(key, KeyCommand::Escape) {
            if self.airspace_menu_open {
                self.airspace_menu_open = false;
                transition.changed = true;
                return transition;
            }
            if let Some(instructor) = self.role.instructor_mut() {
                if instructor.atc_neighbors_open {
                    instructor.atc_neighbors_open = false;
                    instructor.atc_neighbors_filter.clear();
                    transition.push(WorkspaceEffect::CloseAtcNeighborsFilter);
                    transition.push(WorkspaceEffect::FocusWorkspace);
                    return transition;
                }
                transition
                    .effects
                    .push(WorkspaceEffect::CancelPointerGesture);
                let interaction = &mut instructor.interaction;
                if interaction.airborne_editor.take().is_some() {
                    interaction.airborne_edit_hint = None;
                    transition.push(WorkspaceEffect::CloseAirborneInput);
                    transition.push(WorkspaceEffect::FocusWorkspace);
                    return transition;
                }
                if interaction.vector_trigger().is_some() {
                    interaction.mode = InteractionMode::Idle;
                    transition.changed = true;
                    return transition;
                }
                transition.changed = interaction.dismiss_pushback_target()
                    || interaction.cancel_pushback()
                    || interaction.cancel_landing()
                    || interaction.cancel_route_picking()
                    || interaction.dismiss_menu()
                    || interaction.select(None);
            } else if let Some(student) = self.role.student_interaction_mut() {
                if student.active_cell_editor.take().is_some() {
                    transition.push(WorkspaceEffect::CloseListCellInput);
                    transition.push(WorkspaceEffect::FocusWorkspace);
                } else if student.dismiss_menu() {
                    transition.changed = true;
                } else if student.runway_picker_open {
                    student.runway_picker_open = false;
                    transition.changed = true;
                } else if student.edit_hint.take().is_some()
                    || student.selected_aircraft.take().is_some()
                {
                    transition.changed = true;
                }
            } else {
                self.close_join_form(&mut transition);
            }
            return transition;
        }
        if self.role.instructor().is_none() && self.joined_student().is_none() {
            return transition;
        }
        match key {
            KeyCommand::Pan(delta) => self.apply(WorkspaceIntent::PanCamera {
                delta,
                map_bounds: map,
            }),
            KeyCommand::Zoom(factor) => self.apply(WorkspaceIntent::ZoomCamera {
                factor,
                cursor: viewport(map).map(|axis| axis / 2.0),
                map_bounds: map,
            }),
            KeyCommand::VectorTurn(direction) => {
                if let Some(instructor) = self.role.instructor_mut() {
                    if instructor.interaction.vector_trigger().is_some()
                        && instructor.interaction.vector_turn_direction != direction
                    {
                        instructor.interaction.vector_turn_direction = direction;
                        transition.changed = true;
                    }
                }
                transition
            }
            KeyCommand::Enter | KeyCommand::Escape => transition,
        }
    }
}

impl Transition {
    fn push(&mut self, effect: WorkspaceEffect) {
        self.changed = true;
        self.effects.push(effect);
    }
}

fn runway_picker_airport<'a>(
    sector: Option<&'a (SharedString, Arc<Sector>)>,
    selected: usize,
    session: Option<&CachedSession>,
) -> Option<&'a Airport> {
    let (_, sector) = sector?;
    if let Some(icao) = session.and_then(|session| session.state.airport_icao.as_deref()) {
        sector.find_airport(icao).map(|(_, airport)| airport)
    } else {
        sector.airports.get(selected)
    }
}

fn aircraft<'a>(
    session: Option<&'a CachedSession>,
    scenario: Option<&'a ResolvedScenario>,
) -> &'a [AircraftState] {
    if let Some(session) = session {
        &session.state.aircraft
    } else {
        scenario.map_or(&[], |scenario| &scenario.aircraft)
    }
}
