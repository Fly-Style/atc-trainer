use gpui::{Bounds, Pixels};

use crate::core::{
    camera::viewport,
    lists::cell_uses_text_input,
    role::{ClientRole, InteractionMode, StudentRoleState},
};

use super::{KeyCommand, Transition, WorkspaceEffect, WorkspaceIntent, WorkspaceState};

impl WorkspaceState {
    pub(super) fn apply_key(&mut self, key: KeyCommand, map: Bounds<Pixels>) -> Transition {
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
