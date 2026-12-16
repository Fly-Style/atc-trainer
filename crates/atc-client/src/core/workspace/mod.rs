mod connection;
mod exercise;
mod inputs;
mod intent;
mod keys;

use std::{path::PathBuf, sync::Arc};

use atc_shared::{
    aircraft::AircraftState,
    ids::AircraftId,
    protocol::JoinStudentResponse,
    scenario::ResolvedScenario,
    session::DEFAULT_TRANSITION_ALTITUDE_FT,
    GroundState,
};
use gpui::{Bounds, Pixels, Point, SharedString};

pub use intent::{
    ConnectWebSocketEffect, FileKind, HostStartedPayload, KeyCommand, StartHostEffect,
    WorkspaceEffect, WorkspaceIntent,
};

use super::{
    instructor::{
        context::OpsContext,
        menu::ContextMenuOutcome,
        panel::ControlPanelAction,
        transfer::toggle_emulated_neighbor,
        vectoring::{is_vectorable, AirborneSubmitOutcome, VectorTrigger},
    },
    lists::TrafficListsState,
    map::{
        airspace::AirspaceOverlayState,
        anchors::{airport_anchors, map_anchor_at, AnchorFilter},
        camera::{project_map_point, viewport, MapBounds, SectorCamera},
        traffic::TrafficSource,
    },
    role::{
        ClientRole, HostingState, InstructorInteraction, InstructorRoleState, PendingOp,
        StudentRoleState,
    },
    session::{matches_sector, CachedSession, StreamState},
    student::{
        marks::{MarkEditorOutcome, MarkValue},
        menu::StudentMenuOutcome,
        runways::ActiveRunways,
    },
    visibility::AircraftVisibilityPolicy,
};
use crate::sector::{Airport, Anchor, Sector, SidProcedure};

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
    pub(crate) lists: TrafficListsState,
    pub(crate) flight_plan_open: bool,
    pub(crate) airspace: AirspaceOverlayState,
    pub(crate) airspace_menu_open: bool,
    session_log_dir: Option<PathBuf>,
    auto_host: bool,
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
            .map(Airport::aerodrome_origin_lon_lat);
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
                StudentRoleState::JoinForm { .. } | StudentRoleState::SelectPosition { .. },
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
                ClientRole::Student(StudentRoleState::JoinForm { .. }) => false,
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
            ClientRole::Instructor(_) | ClientRole::Student(StudentRoleState::JoinForm { .. }) => {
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

    /// Builds a borrowed [`OpsContext`] for `target` from current airport and session state and
    /// passes it to `f` without allocating when session VFR points are already available.
    pub(crate) fn with_ops_context<R>(
        &self,
        target: &AircraftState,
        f: impl FnOnce(&OpsContext<'_>) -> R,
    ) -> R {
        let active_runway_fallback = self.active_runways().and_then(|active| {
            active
                .arr_runways()
                .first()
                .or_else(|| active.dep_runways().first())
                .map(String::as_str)
        });
        let transition_altitude_fallback = self
            .role
            .instructor()
            .and_then(|role| role.scenario.as_ref())
            .map_or(DEFAULT_TRANSITION_ALTITUDE_FT, |scenario| {
                scenario.transition_altitude_ft
            });
        with_ops_context_parts(
            self.airport(),
            self.session.as_deref(),
            active_runway_fallback,
            transition_altitude_fallback,
            target,
            f,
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

    pub(super) fn close_popovers(&mut self) {
        self.flight_plan_open = false;
        self.airspace_menu_open = false;
        if let Some(instructor) = self.role.instructor_mut() {
            instructor.atc_neighbors_open = false;
            instructor.atc_neighbors_filter.clear();
        }
    }

    pub(super) fn command_failed(
        &mut self,
        message: impl Into<SharedString>,
        transition: &mut Transition,
    ) {
        if let Some(instructor) = self.role.instructor_mut() {
            instructor.interaction.clear_pending_route();
        } else if let ClientRole::Student(StudentRoleState::SelectPosition { submitting, .. }) =
            &mut self.role
        {
            *submitting = false;
        }
        self.error = Some(message.into());
        transition.changed = true;
    }

    pub(super) fn reconcile_selection(&mut self, aircraft: &[AircraftState]) {
        if let Some(instructor) = self.role.instructor_mut() {
            instructor.interaction.retain_selection(aircraft);
        } else if let Some(student) = self.role.student_interaction_any_mut() {
            student.retain_selection(aircraft);
        }
    }

    pub(super) fn reconcile_session_selection(&mut self) {
        let aircraft = self
            .session
            .as_deref()
            .map_or(&[][..], |session| session.state.aircraft.as_slice());
        if let Some(instructor) = self.role.instructor_mut() {
            instructor.interaction.retain_selection(aircraft);
        } else if let Some(student) = self.role.student_interaction_any_mut() {
            student.retain_selection(aircraft);
        }
    }

    pub fn apply(&mut self, intent: WorkspaceIntent) -> Transition {
        let before = self.open_inputs();
        let mut transition = Transition::default();
        self.dispatch_intent(intent, &mut transition);
        let after = self.open_inputs();
        self.sync_input_effects(&before, &after, &mut transition);
        transition
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep the full intent dispatch visible in one match."
    )]
    fn dispatch_intent(&mut self, intent: WorkspaceIntent, transition: &mut Transition) {
        use WorkspaceEffect as Effect;
        use WorkspaceIntent as Intent;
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
                self.start_file_load(FileKind::Sector, path, transition);
            }
            Intent::FilePickerFinished { kind, result } => {
                self.finish_file_picker(kind, result, transition);
            }
            Intent::SectorLoaded { file_name, result }
                if self.pending_op == Some(PendingOp::LoadingSector) =>
            {
                self.finish_sector_load(file_name, result, transition);
            }
            Intent::ScenarioLoaded(result)
                if self.pending_op == Some(PendingOp::LoadingScenario) =>
            {
                self.finish_scenario_load(result, transition);
            }
            Intent::ClearScenario if self.can_join() => {
                if let Some(instructor) = self.role.instructor_mut() {
                    instructor.scenario = None;
                    self.flight_plan_open = false;
                    instructor.interaction = InstructorInteraction::default();
                    self.error = None;
                    transition.push(Effect::ResetTrafficLayout);
                }
            }
            Intent::SelectAirport(index) if self.can_select_airport() => {
                self.select_airport(index, transition);
            }
            Intent::NextAirport if self.can_select_airport() => {
                self.select_airport(self.selected + 1, transition);
            }
            Intent::PreviousAirport if self.can_select_airport() && self.selected > 0 => {
                self.select_airport(self.selected - 1, transition);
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
            Intent::HostSessionRequested => self.start_host(transition),
            Intent::HostStarted(result) => self.host_started(result, transition),
            Intent::ShowJoinForm if self.can_join() => self.open_join_form(transition),
            Intent::CloseJoinForm => self.close_join_form(transition),
            Intent::SubmitJoin {
                address_result,
                raw_invitation,
            } => {
                self.submit_join(address_result, &raw_invitation, transition);
            }
            Intent::JoinCompleted { address, result }
                if self.pending_op == Some(PendingOp::JoiningSession) =>
            {
                self.finish_join(address, result, transition);
            }
            Intent::SelectLoginPosition(callsign) => {
                self.select_login_position(&callsign, transition);
            }
            Intent::ConfirmPositionLogin => {
                self.confirm_position_login(transition);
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
            Intent::ServerEventReceived(event) => self.server_event(*event, transition),
            Intent::WebSocketDisconnected { error } => {
                self.set_stream(StreamState::Disconnected);
                let message = error.unwrap_or_else(|| "Disconnected from the session stream.".into());
                self.command_failed(message, transition);
            }
            Intent::CommandSendFailed(error) => {
                self.command_failed(error, transition);
            }
            Intent::ToggleRunwayPicker => {
                if self.joined_student().is_some() && self.runway_picker_airport().is_some() {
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
                    if let Some(airport) = self.runway_picker_airport() {
                        let airport_id = airport.id.clone();
                        let runways = airport.runways.clone();
                        if let Some(student) = self.role.student_interaction_mut() {
                            if student.runways_seeded {
                                transition.changed = student
                                    .active_runways_mut_for(&airport_id)
                                    .toggle(&runway, kind, &runways);
                            }
                        }
                    }
                }
            }
            Intent::ToggleTrafficList(kind) => {
                if self.traffic().is_some() && self.airport().is_some() {
                    transition.changed = self.lists.toggle_open(kind);
                    if !self.lists.panel(kind).open {
                        if let Some(student) = self.role.student_interaction_mut() {
                            student.close_mark_editor_if_matching(Some(kind));
                        }
                    }
                }
            }
            Intent::CloseTrafficList(kind) => {
                transition.changed = self.lists.close(kind);
                if transition.changed {
                    if let Some(student) = self.role.student_interaction_mut() {
                        student.close_mark_editor_if_matching(Some(kind));
                    }
                }
            }
            Intent::ToggleTrafficListCollapsed(kind) => {
                transition.changed = self.lists.toggle_collapsed(kind);
                if self.lists.panel(kind).collapsed {
                    if let Some(student) = self.role.student_interaction_mut() {
                        student.close_mark_editor_if_matching(Some(kind));
                    }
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
                if self.joined_student().is_some() && self.runway_picker_airport().or_else(|| self.airport()).is_some() {
                    let visibility = self.visibility_policy();
                    let target = self
                        .aircraft()
                        .iter()
                        .find(|entry| entry.aircraft_id == aircraft_id && visibility.is_visible(entry))
                        .cloned();
                    if let (Some(target), Some(student)) =
                        (target, self.role.student_interaction_mut())
                    {
                        transition.changed = student.open_list_mark_editor(list, &target, cell);
                    }
                }
            }
            Intent::DismissListCellEditor => {
                if let Some(student) = self.role.student_interaction_mut() {
                    transition.changed = student.close_mark_editor_if_matching(None);
                }
            }
            Intent::ChooseListCellOption(value) => {
                self.submit_student_mark(MarkValue::Option(value), transition);
            }
            Intent::ChooseListStatusOption(status) => {
                self.submit_student_mark(MarkValue::Status(status), transition);
            }
            Intent::SubmitListCellInput(raw) => {
                self.submit_student_mark(MarkValue::Text(&raw), transition);
            }
            Intent::ClearListCellValue => {
                self.submit_student_mark(MarkValue::Text(""), transition);
            }
            Intent::ToggleAtcNeighbors => {
                if self.session.is_some() {
                    if let Some(instructor) = self.role.instructor_mut() {
                        instructor.atc_neighbors_open = !instructor.atc_neighbors_open;
                        instructor.atc_neighbors_filter.clear();
                        transition.changed = true;
                    }
                }
            }
            Intent::DismissAtcNeighbors => {
                if let Some(instructor) = self.role.instructor_mut() {
                    if instructor.atc_neighbors_open {
                        instructor.atc_neighbors_open = false;
                        instructor.atc_neighbors_filter.clear();
                        transition.changed = true;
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
                    let target = self
                        .session
                        .as_deref()
                        .and_then(|session| {
                            session
                                .state
                                .aircraft
                                .iter()
                                .find(|entry| entry.aircraft_id == aircraft_id)
                        });
                    if let Some(command) =
                        target.and_then(|ac| self.with_ops_context(ac, |ctx| action.command(ctx)))
                    {
                        transition.push(Effect::SendTrainerCommand(Box::new(command)));
                    }
                }
            }
            Intent::Key(key, map) => self.apply_key(key, map, transition),
            command => self.interact(command, transition),
        }
    }

    fn submit_student_mark(&mut self, value: MarkValue<'_>, transition: &mut Transition) {
        if self.joined_student().is_none() {
            return;
        }
        let aircraft = self
            .session
            .as_deref()
            .map_or(&[][..], |session| session.state.aircraft.as_slice());
        let Some(student) = self.role.student_interaction_mut() else {
            return;
        };
        match student.submit_mark(value, aircraft) {
            MarkEditorOutcome::Ignored => {}
            MarkEditorOutcome::Changed => transition.changed = true,
            MarkEditorOutcome::DispatchCommand(command) => {
                transition.push(WorkspaceEffect::SendStudentCommand(Box::new(command)));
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

    fn interact_student(&mut self, intent: WorkspaceIntent, transition: &mut Transition) {
        use WorkspaceIntent as Intent;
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
                        transition.changed = student.select(id);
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
                        student.open_menu(id, anchor);
                        transition.push(WorkspaceEffect::FocusWorkspace);
                        transition.push(WorkspaceEffect::CancelPointerGesture);
                    } else {
                        transition.changed = student.dismiss_menu();
                    }
                }
            }
            Intent::DismissAircraftMenu => {
                if let Some(student) = self.role.student_interaction_mut() {
                    transition.changed = student.dismiss_menu();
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
                let selected = self
                    .role
                    .student_interaction()
                    .and_then(|student| student.selected_aircraft.as_ref())
                    .and_then(|id| {
                        session.and_then(|session| {
                            session
                                .state
                                .aircraft
                                .iter()
                                .find(|entry| &entry.aircraft_id == id && visibility.is_visible(entry))
                        })
                    });
                let Some(student) = self.role.student_interaction_mut() else {
                    return;
                };
                let outcome =
                    student.choose_menu_action(action, selected, editor_airport, emulated_neighbors);
                match outcome {
                    StudentMenuOutcome::Ignored => {}
                    StudentMenuOutcome::Dismissed | StudentMenuOutcome::SubmenuToggled => {
                        transition.changed = true;
                    }
                    StudentMenuOutcome::ToggleMarkEditor(cell) => {
                        if let Some(target) = selected {
                            transition.changed = student.toggle_map_mark_editor(target, cell);
                        }
                    }
                    StudentMenuOutcome::OpenFlightPlan => {
                        self.flight_plan_open = true;
                        transition.changed = true;
                    }
                    StudentMenuOutcome::DispatchCommand(command) => {
                        transition.push(WorkspaceEffect::SendStudentCommand(Box::new(command)));
                    }
                }
            }
            _ => {}
        }
    }

    fn interact(&mut self, intent: WorkspaceIntent, transition: &mut Transition) {
        if self.joined_student().is_some() {
            self.interact_student(intent, transition);
            return;
        }
        if self.role.instructor().is_none() {
            return;
        }
        use WorkspaceIntent as Intent;
        match intent {
            Intent::ChooseAircraftMenuAction(action) => {
                let selected = self.selected_instructor_aircraft().cloned();
                let airport = self
                    .sector
                    .as_ref()
                    .and_then(|(_, sector)| sector.airports.get(self.selected));
                let session = self.session.as_deref();
                let Some(instructor) = self.role.instructor_mut() else {
                    return;
                };
                let transition_alt = instructor
                    .scenario
                    .as_ref()
                    .map_or(DEFAULT_TRANSITION_ALTITUDE_FT, |scenario| {
                        scenario.transition_altitude_ft
                    });
                let outcome = match selected.as_ref() {
                    Some(target) => with_ops_context_parts(
                        airport,
                        session,
                        None,
                        transition_alt,
                        target,
                        |ctx| instructor.interaction.choose_menu_action(action, Some(ctx)),
                    ),
                    None => instructor.interaction.choose_menu_action(action, None),
                };
                transition.changed = !matches!(outcome, ContextMenuOutcome::Ignored);
                match outcome {
                    ContextMenuOutcome::DispatchCommand(command) => {
                        transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                    }
                    ContextMenuOutcome::OpenFlightPlan => self.flight_plan_open = true,
                    ContextMenuOutcome::ModeChanged => {
                        transition.push(WorkspaceEffect::FocusWorkspace);
                    }
                    ContextMenuOutcome::Ignored
                    | ContextMenuOutcome::Dismissed
                    | ContextMenuOutcome::SubmenuToggled => {}
                }
            }
            Intent::ControlPanelAction(ControlPanelAction::Run(action)) => {
                if let Some(target) = self.selected_instructor_aircraft() {
                    if let Some(command) = self.with_ops_context(target, |ctx| action.command(ctx)) {
                        transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                    }
                }
            }
            other => self.interact_instructor(other, transition),
        }
    }

    fn selected_instructor_aircraft(&self) -> Option<&AircraftState> {
        let selected_id = self
            .role
            .instructor()?
            .interaction
            .selected_aircraft
            .as_ref()?;
        self.aircraft()
            .iter()
            .find(|entry| &entry.aircraft_id == selected_id)
    }

    fn interact_instructor(&mut self, intent: WorkspaceIntent, transition: &mut Transition) {
        use WorkspaceIntent as Intent;
        let airport = self
            .sector
            .as_ref()
            .and_then(|(_, sector)| sector.airports.get(self.selected));
        let Some(instructor) = self.role.instructor_mut() else {
            return;
        };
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
                let selecting = id.is_some();
                transition.changed = interaction.select(id);
                if selecting {
                    transition.push(WorkspaceEffect::FocusWorkspace);
                }
            }
            Intent::OpenAircraftMenu {
                aircraft_id,
                anchor,
            } => {
                if interaction.stop_vector() {
                    transition.changed = true;
                    return;
                }
                transition.changed = interaction.cancel_pushback() || interaction.cancel_landing();
                if let Some(id) = aircraft_id.filter(|id| find(id).is_some()) {
                    interaction.select(Some(id));
                    interaction.open_menu(anchor);
                    transition.push(WorkspaceEffect::FocusWorkspace);
                    transition.push(WorkspaceEffect::CancelPointerGesture);
                }
            }
            Intent::DismissAircraftMenu => {
                transition.changed = interaction.dismiss_menu();
            }
            Intent::ControlPanelAction(action) => {
                apply_control_panel_surface_action(interaction, selected, anchors, action, transition);
            }
            Intent::SubmitAirborneInput(raw) => {
                match interaction.submit_airborne_input(selected, &raw) {
                    AirborneSubmitOutcome::Ignored => {}
                    AirborneSubmitOutcome::InvalidHint => transition.changed = true,
                    AirborneSubmitOutcome::DispatchCommand(command) => {
                        transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                    }
                }
            }
            Intent::ControlKeyChanged { pressed, cursor } => {
                if let Some(pos) = cursor {
                    interaction.vector_cursor = Some(pos);
                }
                transition.changed = if pressed {
                    interaction.start_vector(selected, VectorTrigger::ControlHold)
                } else {
                    interaction.stop_ctrl_hold_vector()
                };
            }
            Intent::UpdateVectorCursor { cursor } => {
                transition.changed = interaction.update_vector_cursor(cursor);
            }
            Intent::ClickVectorMap { cursor, map_bounds }
                if interaction.vector_trigger().is_some() =>
            {
                transition.stop_propagation = true;
                if let Some(command) = interaction.commit_vector(
                    selected,
                    airport,
                    camera,
                    airport_bounds,
                    map_bounds,
                    cursor,
                ) {
                    transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                }
            }
            Intent::CancelVectoring => {
                transition.changed = interaction.stop_vector();
            }
            Intent::ClickPushbackMap { .. }
            | Intent::ChoosePushbackHeading { .. }
            | Intent::PushbackPopoverOutsideClick { .. }
            | Intent::CancelPushback
            | Intent::ClickLandingMap { .. }
            | Intent::CancelLanding
            | Intent::ToggleRoutePicking
            | Intent::UndoRouteAnchor
            | Intent::ClearRoute
            | Intent::ClickRouteMap { .. } => {
                apply_map_pick_intent(interaction, selected, aircraft, anchors, intent, transition);
            }
            _ => {}
        }
    }
}

fn apply_map_pick_intent(
    interaction: &mut InstructorInteraction,
    selected: Option<&AircraftState>,
    aircraft: &[AircraftState],
    anchors: &[Anchor],
    intent: WorkspaceIntent,
    transition: &mut Transition,
) {
    use WorkspaceIntent as Intent;
    match intent {
        Intent::ClickPushbackMap { hit_anchor } if interaction.pushback_selection().is_some() => {
            transition.changed = true;
            if let Some((index, anchor)) =
                hit_anchor.and_then(|index| anchors.get(index).map(|anchor| (index, anchor)))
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
            if let Some(anchor) = hit_taxi_anchor.and_then(|index| anchors.get(index)) {
                if let Some(command) = interaction.append_route_anchor(selected, anchor) {
                    transition.push(WorkspaceEffect::SendTrainerCommand(Box::new(command)));
                }
            } else if let Some(id) = hit_aircraft.filter(|id| {
                aircraft.iter().any(|entry| &entry.aircraft_id == id)
                    && interaction.selected_aircraft.as_ref() != Some(id)
            }) {
                transition.changed = interaction.select(Some(id));
            }
        }
        _ => {}
    }
}

fn apply_control_panel_surface_action(
    interaction: &mut InstructorInteraction,
    selected: Option<&AircraftState>,
    anchors: &[Anchor],
    action: ControlPanelAction,
    transition: &mut Transition,
) {
    match action {
        ControlPanelAction::PickLanding(option) => {
            transition.changed = interaction.toggle_landing_pick(selected, anchors, option);
        }
        ControlPanelAction::ToggleVectorHeading => {
            if interaction.stop_vector() {
                transition.changed = true;
            } else if interaction.start_vector(selected, VectorTrigger::Manual) {
                transition.push(WorkspaceEffect::FocusWorkspace);
            }
        }
        ControlPanelAction::SetVectorTurnDirection(direction) => {
            transition.changed = interaction.set_vector_turn_direction(direction);
        }
        ControlPanelAction::OpenAirborneEditor(field) => {
            transition.changed = interaction.open_airborne_editor(selected, field);
        }
        ControlPanelAction::DismissAirborneEditor => {
            transition.changed = interaction.dismiss_airborne_editor();
        }
        ControlPanelAction::SelectPatternJoinRunway(runway) => {
            let changed = interaction.pattern_join.runway.as_deref() != Some(runway.as_str())
                || interaction.pattern_join.direction.is_some();
            interaction.pattern_join.runway = Some(runway);
            interaction.pattern_join.direction = None;
            transition.changed = changed;
        }
        ControlPanelAction::SelectPatternViaLeg(leg) => {
            transition.changed = interaction.pattern_join.via_leg != Some(leg);
            interaction.pattern_join.via_leg = Some(leg);
        }
        ControlPanelAction::SelectPatternJoinDirection(direction) => {
            transition.changed = interaction.pattern_join.direction != Some(direction);
            interaction.pattern_join.direction = Some(direction);
        }
        ControlPanelAction::Run(_) => {}
    }
}

impl Transition {
    pub(super) fn push(&mut self, effect: WorkspaceEffect) {
        self.changed = true;
        self.effects.push(effect);
    }
}

pub(super) fn runway_picker_airport<'a>(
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

fn with_ops_context_parts<R>(
    airport: Option<&Airport>,
    session: Option<&CachedSession>,
    active_runway_fallback: Option<&str>,
    transition_altitude_fallback: i32,
    target: &AircraftState,
    f: impl FnOnce(&OpsContext<'_>) -> R,
) -> R {
    let anchors = airport_anchors(airport);
    let published_patterns = session
        .map(|session| session.state.traffic_patterns.as_slice())
        .filter(|list| !list.is_empty())
        .or_else(|| airport.map(|airport| airport.traffic_patterns.as_slice()))
        .unwrap_or(&[]);
    let active_runway = session
        .map(|session| session.state.active_runway.as_str())
        .filter(|rwy| !rwy.trim().is_empty())
        .or(active_runway_fallback);
    let local_vfr_points;
    let vfr_points = match session
        .map(|session| session.state.vfr_points.as_slice())
        .filter(|points| !points.is_empty())
    {
        Some(points) => points,
        None if target.physical.ground_state == GroundState::Flight => {
            local_vfr_points = airport
                .map(Airport::vfr_reporting_points)
                .unwrap_or_default();
            local_vfr_points.as_slice()
        }
        None => &[],
    };
    let transition_altitude_ft = session
        .map(|session| session.state.transition_altitude_ft)
        .unwrap_or(transition_altitude_fallback);
    let ctx = OpsContext {
        aircraft: target,
        anchors,
        published_patterns,
        vfr_points,
        active_runway,
        in_session: session.is_some(),
        emulated_neighbors: session
            .map_or(&[][..], |session| session.state.emulated_neighbors.as_slice()),
        atc_positions: session.map_or(&[][..], |session| session.state.atc_positions.as_slice()),
        transition_altitude_ft,
    };
    f(&ctx)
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
