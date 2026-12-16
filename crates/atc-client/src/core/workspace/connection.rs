use std::sync::Arc;

use atc_shared::{
    ids::{AtcCallsign, SessionId},
    protocol::{JoinStudentResponse, ServerEvent, StudentCommand},
};

use crate::core::{
    lists::TrafficListsState,
    role::{ClientRole, InstructorInteraction, InstructorRoleState, PendingOp, StudentRoleState},
    runways::ActiveRunways,
    session::{CachedSession, StreamState},
    transfers::{effective_atc_positions, preselect_login_position},
};

use super::{
    runway_picker_airport, ConnectWebSocketEffect, Transition, WorkspaceEffect, WorkspaceState,
};

impl WorkspaceState {
    pub(super) fn finish_join(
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

    pub(super) fn open_join_form(&mut self, transition: &mut Transition) {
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

    pub(super) fn close_join_form(&mut self, transition: &mut Transition) {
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

    pub(super) fn submit_join(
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

    pub(super) fn connect_student(&mut self, transition: &mut Transition) {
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

    pub(super) fn select_login_position(
        &mut self,
        callsign: &AtcCallsign,
        transition: &mut Transition,
    ) {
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

    pub(super) fn confirm_position_login(&mut self, transition: &mut Transition) {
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

    pub(super) fn connect(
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

    pub(super) fn set_stream(&mut self, state: StreamState) {
        self.stream = state;
    }

    pub(super) fn server_event(&mut self, event: ServerEvent, transition: &mut Transition) {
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
}
