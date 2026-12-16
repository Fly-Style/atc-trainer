use std::{path::PathBuf, sync::Arc};

use atc_shared::{
    aircraft::{AircraftState, LandingOption, TurnDirection},
    ground::GroundState,
    ids::{AircraftId, AtcCallsign, SessionId},
    pattern::{PatternDirection, PatternLeg},
    protocol::JoinStudentResponse,
    scenario::ResolvedScenario,
};
use gpui::{Pixels, Point, SharedString};

use super::{
    lists::{ActiveCellEditor, MarkEditorHost, TrafficListKind},
    pushback::PushbackTarget,
    route::PendingRouteEdit,
    runways::ActiveRunways,
    vectoring::{is_vectorable, AirborneEditField, AirborneMenuSubmenu, VectorTrigger},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingOp {
    PickingSectorFile,
    LoadingSector,
    PickingScenarioFile,
    LoadingScenario,
    JoiningSession,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedInvitation {
    pub address: SharedString,
    pub join_string: SharedString,
    pub session_id: SessionId,
}

#[derive(Debug, Default)]
pub enum HostingState {
    #[default]
    Local,
    Starting,
    Hosting(HostedInvitation),
}

#[derive(Debug, Default)]
pub struct InstructorRoleState {
    pub interaction: InstructorInteraction,
    pub hosting: HostingState,
    pub pending_scenario: Option<PathBuf>,
    pub scenario: Option<Arc<ResolvedScenario>>,
    pub atc_neighbors_open: bool,
    pub atc_neighbors_filter: String,
    pub transfers_hud_open: bool,
}

#[derive(Debug, Default)]
pub struct StudentInteraction {
    active_runways_by_airport: Vec<(String, ActiveRunways)>,
    pub runways_seeded: bool,
    pub runway_picker_open: bool,
    pub selected_aircraft: Option<AircraftId>,
    pub menu_anchor: Option<Point<Pixels>>,
    pub transfer_submenu_open: bool,
    pub active_cell_editor: Option<ActiveCellEditor>,
    pub edit_hint: Option<(TrafficListKind, SharedString)>,
}

impl StudentInteraction {
    #[must_use]
    pub fn active_runways_for(&self, airport_id: &str) -> Option<&ActiveRunways> {
        self.active_runways_by_airport
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(airport_id))
            .map(|(_, runways)| runways)
    }

    pub fn active_runways_mut_for(&mut self, airport_id: &str) -> &mut ActiveRunways {
        if let Some(index) = self
            .active_runways_by_airport
            .iter()
            .position(|(id, _)| id.eq_ignore_ascii_case(airport_id))
        {
            return &mut self.active_runways_by_airport[index].1;
        }
        self.active_runways_by_airport
            .push((airport_id.to_owned(), ActiveRunways::empty()));
        let last = self.active_runways_by_airport.len() - 1;
        &mut self.active_runways_by_airport[last].1
    }

    pub fn seed_runways(&mut self, airport_id: &str, runways: ActiveRunways) {
        *self.active_runways_mut_for(airport_id) = runways;
        self.runways_seeded = true;
    }

    pub fn select(&mut self, aircraft: Option<AircraftId>) -> bool {
        let changed = self.selected_aircraft != aircraft
            || self.menu_anchor.is_some()
            || self.transfer_submenu_open
            || self.active_cell_editor.is_some()
            || self.edit_hint.is_some();
        self.selected_aircraft = aircraft;
        self.menu_anchor = None;
        self.transfer_submenu_open = false;
        self.active_cell_editor = None;
        self.edit_hint = None;
        changed
    }

    #[must_use]
    pub const fn has_map_menu_editor(&self) -> bool {
        matches!(
            self.active_cell_editor,
            Some(ActiveCellEditor {
                host: MarkEditorHost::MapMenu,
                ..
            })
        )
    }

    pub fn dismiss_menu(&mut self) -> bool {
        let closed_map_editor = if self.has_map_menu_editor() {
            self.active_cell_editor = None;
            true
        } else {
            false
        };
        let changed =
            self.menu_anchor.take().is_some() || self.transfer_submenu_open || closed_map_editor;
        self.transfer_submenu_open = false;
        changed
    }

    /// Reconciles student selection and active inline editor against the latest aircraft list.
    ///
    /// Returns `true` if an open inline cell editor had to be closed (so the shell can drop its
    /// text input handle).
    pub fn retain_selection(&mut self, aircraft: &[AircraftState]) -> bool {
        if let Some(selected_id) = self.selected_aircraft.as_ref() {
            if !aircraft
                .iter()
                .any(|entry| &entry.aircraft_id == selected_id)
            {
                self.selected_aircraft = None;
                self.menu_anchor = None;
                self.transfer_submenu_open = false;
            }
        }
        let close_editor = self.active_cell_editor.as_ref().is_some_and(|editor| {
            !aircraft.iter().any(|entry| {
                entry.aircraft_id == editor.aircraft_id
                    && entry.student.label_control
                        == atc_shared::aircraft::LabelControlState::Assumed
            })
        });
        if close_editor {
            self.active_cell_editor = None;
            return true;
        }
        false
    }
}

#[derive(Debug)]
pub enum StudentRoleState {
    JoinForm,
    SelectPosition {
        address: String,
        admission: Box<JoinStudentResponse>,
        selected_callsign: Option<AtcCallsign>,
        submitting: bool,
        interaction: Box<StudentInteraction>,
    },
    Admitted {
        address: String,
        admission: Box<JoinStudentResponse>,
        interaction: Box<StudentInteraction>,
    },
}

#[derive(Debug)]
pub enum ClientRole {
    Instructor(Box<InstructorRoleState>),
    Student(StudentRoleState),
}

impl ClientRole {
    pub(crate) fn instructor(&self) -> Option<&InstructorRoleState> {
        match self {
            Self::Instructor(instructor) => Some(instructor),
            Self::Student(_) => None,
        }
    }

    pub(crate) fn instructor_mut(&mut self) -> Option<&mut InstructorRoleState> {
        match self {
            Self::Instructor(instructor) => Some(instructor),
            Self::Student(_) => None,
        }
    }

    pub(crate) fn student_interaction(&self) -> Option<&StudentInteraction> {
        match self {
            Self::Student(StudentRoleState::Admitted { interaction, .. }) => Some(interaction),
            Self::Instructor(_)
            | Self::Student(StudentRoleState::JoinForm | StudentRoleState::SelectPosition { .. }) => {
                None
            }
        }
    }

    pub(crate) fn student_interaction_mut(&mut self) -> Option<&mut StudentInteraction> {
        match self {
            Self::Student(StudentRoleState::Admitted { interaction, .. }) => Some(interaction),
            Self::Instructor(_)
            | Self::Student(StudentRoleState::JoinForm | StudentRoleState::SelectPosition { .. }) => {
                None
            }
        }
    }

    /// Returns the student's interaction state in either `SelectPosition` or `Admitted` so
    /// incoming session snapshots can seed runway/selection state before position login finishes.
    pub(crate) fn student_interaction_any_mut(&mut self) -> Option<&mut StudentInteraction> {
        match self {
            Self::Student(
                StudentRoleState::SelectPosition { interaction, .. }
                | StudentRoleState::Admitted { interaction, .. },
            ) => Some(interaction),
            Self::Instructor(_) | Self::Student(StudentRoleState::JoinForm) => None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub enum InteractionMode {
    #[default]
    Idle,
    PickPushback {
        with_startup: bool,
        target: Option<Box<PushbackTarget>>,
    },
    PickRoute,
    PickLanding {
        option: LandingOption,
    },
    VectorHeading {
        trigger: VectorTrigger,
    },
}

impl InteractionMode {
    pub(crate) const fn pick_pushback(with_startup: bool) -> Self {
        Self::PickPushback {
            with_startup,
            target: None,
        }
    }

    #[must_use]
    pub(crate) const fn vector_trigger(&self) -> Option<VectorTrigger> {
        match self {
            Self::VectorHeading { trigger } => Some(*trigger),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct InstructorInteraction {
    pub selected_aircraft: Option<AircraftId>,
    pub mode: InteractionMode,
    pub menu_anchor: Option<Point<Pixels>>,
    pub transfer_submenu_open: bool,
    pub pattern_submenu_open: bool,
    pub airborne_submenu: Option<AirborneMenuSubmenu>,
    pub pattern_join_runway: Option<String>,
    pub pattern_join_direction: Option<PatternDirection>,
    /// Leg entered after a join via a VFR point; `None` means `DOWNWIND`.
    pub pattern_via_leg: Option<PatternLeg>,
    pub vector_turn_direction: TurnDirection,
    pub vector_cursor: Option<Point<Pixels>>,
    pub airborne_editor: Option<AirborneEditField>,
    pub airborne_edit_hint: Option<SharedString>,
    pub(crate) pending_route: Option<PendingRouteEdit>,
}

impl InstructorInteraction {
    #[must_use]
    pub(crate) const fn vector_trigger(&self) -> Option<VectorTrigger> {
        self.mode.vector_trigger()
    }

    pub(crate) const fn dismiss_menu(&mut self) -> bool {
        let changed = self.menu_anchor.take().is_some()
            || self.transfer_submenu_open
            || self.pattern_submenu_open
            || self.airborne_submenu.take().is_some();
        self.transfer_submenu_open = false;
        self.pattern_submenu_open = false;
        changed
    }

    pub(crate) fn select(&mut self, aircraft: Option<AircraftId>) -> bool {
        if aircraft.is_some() && self.selected_aircraft == aircraft {
            return false;
        }
        let changed = self.selected_aircraft != aircraft
            || self.mode != InteractionMode::Idle
            || self.menu_anchor.is_some()
            || self.transfer_submenu_open
            || self.pattern_submenu_open
            || self.airborne_submenu.is_some()
            || self.pattern_join_runway.is_some()
            || self.pattern_join_direction.is_some()
            || self.pattern_via_leg.is_some()
            || self.airborne_editor.is_some()
            || self.airborne_edit_hint.is_some()
            || self.pending_route.is_some();
        let cursor = self.vector_cursor;
        *self = Self {
            selected_aircraft: aircraft,
            vector_cursor: cursor,
            ..Self::default()
        };
        changed
    }

    pub(crate) fn retain_selection(&mut self, aircraft: &[AircraftState]) -> bool {
        let Some(selected_id) = self.selected_aircraft.as_ref() else {
            self.pending_route = None;
            return false;
        };
        let Some(selected) = aircraft.iter().find(|entry| &entry.aircraft_id == selected_id) else {
            let had_editor = self.airborne_editor.is_some();
            let cursor = self.vector_cursor;
            *self = Self {
                vector_cursor: cursor,
                ..Self::default()
            };
            return had_editor;
        };
        if !super::route::can_edit_ground_route(selected.physical.ground_state) {
            self.pending_route = None;
            if matches!(self.mode, InteractionMode::PickRoute) {
                self.mode = InteractionMode::Idle;
            }
        }
        let landing_blocked = selected.physical.ground_state != GroundState::Flight
            || selected
                .physical
                .traffic_pattern
                .as_ref()
                .is_some_and(|pattern| !pattern.can_accept_landing());
        if landing_blocked && matches!(self.mode, InteractionMode::PickLanding { .. }) {
            self.mode = InteractionMode::Idle;
        }
        if !is_vectorable(selected) {
            if matches!(self.mode, InteractionMode::VectorHeading { .. }) {
                self.mode = InteractionMode::Idle;
            }
            self.airborne_submenu = None;
            if self.airborne_editor.take().is_some() {
                self.airborne_edit_hint = None;
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sector::Anchor;
    use atc_shared::{AnchorCapability, AnchorSpeedClass};
    #[test]
    fn selecting_and_deselecting_aircraft_resets_mode() {
        let first = AircraftId::new("ac_1");
        let second = AircraftId::new("ac_2");
        let mut interaction = InstructorInteraction::default();

        assert!(interaction.select(Some(first.clone())));
        assert_eq!(interaction.selected_aircraft.as_ref(), Some(&first));

        interaction.mode = InteractionMode::PickRoute;
        assert!(!interaction.select(Some(first)));
        assert_eq!(interaction.mode, InteractionMode::PickRoute);
        assert!(interaction.select(Some(second)));
        assert_eq!(interaction.mode, InteractionMode::Idle);

        interaction.mode = InteractionMode::pick_pushback(true);
        let multi = Anchor {
            ground: atc_shared::GroundAnchor {
                id: "PB-100".into(),
                lat_deg: 0.0,
                lon_deg: 0.0,
                speed_class: AnchorSpeedClass::Standard,
                capabilities: vec![
                    AnchorCapability::PushbackFacing(90),
                    AnchorCapability::PushbackFacing(270),
                ],
            },
            position: [0.0; 2],
        };
        assert!(interaction.pick_pushback_target(0, &multi).is_none());
        assert!(interaction.has_pushback_target());
        assert!(interaction.select(None));
        assert_eq!(interaction.selected_aircraft, None);
        assert_eq!(interaction.mode, InteractionMode::Idle);
        assert!(!interaction.has_pushback_target());
    }
}
