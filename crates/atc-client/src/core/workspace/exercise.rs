use std::{path::PathBuf, sync::Arc};

use atc_shared::{scenario::ResolvedScenario, session::SessionCatalog};
use gpui::SharedString;

use crate::{
    core::{
        camera::{MapBounds, SectorCamera},
        role::{HostedInvitation, HostingState, InstructorInteraction, PendingOp},
    },
    sector::{Airport, Sector},
};

use super::{
    FileKind, HostStartedPayload, StartHostEffect, Transition, WorkspaceEffect, WorkspaceState,
};

impl WorkspaceState {
    pub(super) fn finish_file_picker(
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

    pub(super) fn finish_sector_load(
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

    pub(super) fn finish_scenario_load(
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

    pub(super) fn start_file_load(
        &mut self,
        kind: FileKind,
        path: PathBuf,
        transition: &mut Transition,
    ) {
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

    pub(super) fn select_airport(&mut self, index: usize, transition: &mut Transition) {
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

    pub(super) fn start_host(&mut self, transition: &mut Transition) {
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

    pub(super) fn host_started(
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
}
