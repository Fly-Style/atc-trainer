use atc_shared::ids::AircraftId;

use crate::core::{
    instructor::{
        transfer::{atc_neighbors_filter_placeholder, effective_atc_positions},
        vectoring::{airborne_input_spec, AirborneEditField},
    },
    role::{ClientRole, StudentRoleState},
    student::marks::{cell_initial_text, cell_uses_text_input, EditableListCell, MarkEditorHost},
};

use super::{Transition, WorkspaceEffect, WorkspaceState};

/// Snapshot of text-input widgets that should be open for the current [`WorkspaceState`].
///
/// Diffing `open_inputs()` before and after each intent in [`WorkspaceState::apply`] derives all
/// open/close/focus input effects in one place instead of mirroring them at every state mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OpenInputs {
    join_form: bool,
    atc_neighbors_filter: bool,
    airborne_editor: Option<(AircraftId, AirborneEditField)>,
    list_cell_text: Option<(MarkEditorHost, AircraftId, EditableListCell)>,
}

impl WorkspaceState {
    pub(super) fn open_inputs(&self) -> OpenInputs {
        let join_form = matches!(
            self.role,
            ClientRole::Student(StudentRoleState::JoinForm { .. })
        );
        let atc_neighbors_filter = self
            .role
            .instructor()
            .is_some_and(|instructor| instructor.atc_neighbors_open);

        let airborne_editor = self.role.instructor().and_then(|instructor| {
            let aircraft_id = instructor.interaction.selected_aircraft.as_ref()?;
            let editor = instructor.interaction.airborne_editor.as_ref()?;
            self.aircraft()
                .iter()
                .any(|entry| &entry.aircraft_id == aircraft_id)
                .then(|| (aircraft_id.clone(), editor.field))
        });

        let list_cell_text = self
            .joined_student()
            .and_then(|_| self.role.student_interaction())
            .and_then(|student| student.active_cell_editor.as_ref())
            .and_then(|editor| {
                let airport = self.runway_picker_airport().or_else(|| self.airport());
                if !cell_uses_text_input(editor.cell, airport) {
                    return None;
                }
                self.aircraft()
                    .iter()
                    .any(|entry| entry.aircraft_id == editor.aircraft_id)
                    .then(|| (editor.host, editor.aircraft_id.clone(), editor.cell))
            });

        OpenInputs {
            join_form,
            atc_neighbors_filter,
            airborne_editor,
            list_cell_text,
        }
    }

    pub(super) fn sync_input_effects(
        &self,
        before: &OpenInputs,
        after: &OpenInputs,
        transition: &mut Transition,
    ) {
        let mut any_opened = false;
        let mut any_closed = false;

        if before.join_form != after.join_form {
            if after.join_form {
                any_opened = true;
                transition.push(WorkspaceEffect::OpenJoinFormInputs);
            } else {
                any_closed = true;
                transition.push(WorkspaceEffect::CloseJoinFormInputs);
            }
        }

        if before.atc_neighbors_filter != after.atc_neighbors_filter {
            if after.atc_neighbors_filter {
                any_opened = true;
                let catalog_len = self.session.as_deref().map_or(0, |session| {
                    effective_atc_positions(
                        &session.state.atc_positions,
                        session.state.airport_icao.as_deref(),
                    )
                    .len()
                });
                transition.push(WorkspaceEffect::OpenAtcNeighborsFilter {
                    placeholder: atc_neighbors_filter_placeholder(catalog_len),
                });
            } else {
                any_closed = true;
                transition.push(WorkspaceEffect::CloseAtcNeighborsFilter);
            }
        }

        if before.airborne_editor != after.airborne_editor {
            if let Some((aircraft_id, field)) = &after.airborne_editor {
                if let Some(aircraft) = self
                    .aircraft()
                    .iter()
                    .find(|entry| &entry.aircraft_id == aircraft_id)
                {
                    any_opened = true;
                    let (initial_value, placeholder) = airborne_input_spec(*field, aircraft);
                    transition.push(WorkspaceEffect::OpenAirborneInput {
                        initial_value,
                        placeholder,
                    });
                }
            } else {
                any_closed = true;
                transition.push(WorkspaceEffect::CloseAirborneInput);
            }
        }

        if before.list_cell_text != after.list_cell_text {
            if let Some((_, aircraft_id, cell)) = &after.list_cell_text {
                if let Some(aircraft) = self
                    .aircraft()
                    .iter()
                    .find(|entry| &entry.aircraft_id == aircraft_id)
                {
                    any_opened = true;
                    transition.push(WorkspaceEffect::OpenListCellInput {
                        initial_value: cell_initial_text(*cell, aircraft),
                        placeholder: cell.placeholder(),
                    });
                }
            } else {
                any_closed = true;
                transition.push(WorkspaceEffect::CloseListCellInput);
            }
        }

        if any_closed
            && !any_opened
            && !transition
                .effects
                .iter()
                .any(|effect| matches!(effect, WorkspaceEffect::FocusWorkspace))
        {
            transition.push(WorkspaceEffect::FocusWorkspace);
        }
    }
}
