use gpui::{Bounds, Pixels};

use crate::core::{
    map::camera::viewport,
    role::{ClientRole, StudentRoleState},
    student::marks::cell_uses_text_input,
};

use super::{KeyCommand, Transition, WorkspaceEffect, WorkspaceState};

impl WorkspaceState {
    pub(super) fn apply_key(
        &mut self,
        key: KeyCommand,
        map: Bounds<Pixels>,
        transition: &mut Transition,
    ) {
        if matches!(key, KeyCommand::Enter) {
            if matches!(
                self.role,
                ClientRole::Student(StudentRoleState::JoinForm { .. })
            ) {
                transition.effects.push(WorkspaceEffect::SubmitJoinForm);
            } else if matches!(
                self.role,
                ClientRole::Student(StudentRoleState::SelectPosition { .. })
            ) {
                self.confirm_position_login(transition);
            } else if self
                .role
                .instructor()
                .is_some_and(|role| role.interaction.airborne_editor.is_some())
            {
                transition.stop_propagation = true;
                transition
                    .effects
                    .push(WorkspaceEffect::SubmitAirborneInput);
            } else if self.joined_student().is_some() {
                let airport = self.runway_picker_airport().or_else(|| self.airport());
                let is_text_editor = self
                    .role
                    .student_interaction()
                    .and_then(|student| student.active_cell_editor.as_ref())
                    .is_some_and(|editor| cell_uses_text_input(editor.cell, airport));
                if is_text_editor {
                    transition.stop_propagation = true;
                    transition
                        .effects
                        .push(WorkspaceEffect::SubmitListCellInput);
                }
            }
            return;
        }

        if matches!(key, KeyCommand::Escape) {
            if self.airspace_menu_open {
                self.airspace_menu_open = false;
                transition.changed = true;
                return;
            }
            if let Some(instructor) = self.role.instructor_mut() {
                if instructor.atc_neighbors_open {
                    instructor.atc_neighbors_open = false;
                    instructor.atc_neighbors_filter.clear();
                    transition.changed = true;
                    return;
                }
                transition
                    .effects
                    .push(WorkspaceEffect::CancelPointerGesture);
                let interaction = &mut instructor.interaction;
                transition.changed = interaction.dismiss_airborne_editor()
                    || interaction.stop_vector()
                    || interaction.dismiss_pushback_target()
                    || interaction.cancel_pushback()
                    || interaction.cancel_landing()
                    || interaction.cancel_route_picking()
                    || interaction.dismiss_menu()
                    || interaction.select(None);
            } else if let Some(student) = self.role.student_interaction_mut() {
                transition.changed = student.active_cell_editor.take().is_some()
                    || student.dismiss_menu()
                    || std::mem::take(&mut student.runway_picker_open)
                    || student.edit_hint.take().is_some()
                    || student.selected_aircraft.take().is_some();
            } else {
                self.close_join_form(transition);
            }
            return;
        }

        if self.role.instructor().is_none() && self.joined_student().is_none() {
            return;
        }
        match key {
            KeyCommand::Pan(delta) if self.airport_bounds.is_some() => {
                self.camera.pan(delta);
                self.dismiss_offscreen_target(map);
                transition.changed = true;
            }
            KeyCommand::Zoom(factor) if self.airport_bounds.is_some() => {
                self.camera
                    .zoom(factor, viewport(map).map(|axis| axis / 2.0), viewport(map));
                self.dismiss_offscreen_target(map);
                transition.changed = true;
            }
            KeyCommand::VectorTurn(direction) => {
                if let Some(instructor) = self.role.instructor_mut() {
                    if !instructor.atc_neighbors_open
                        && instructor.interaction.airborne_editor.is_none()
                        && instructor.interaction.vector_trigger().is_some()
                    {
                        transition.changed =
                            instructor.interaction.set_vector_turn_direction(direction);
                    }
                }
            }
            KeyCommand::Pan(_) | KeyCommand::Zoom(_) | KeyCommand::Enter | KeyCommand::Escape => {}
        }
    }
}
