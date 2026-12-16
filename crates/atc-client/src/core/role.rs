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
    instructor::{
        pushback::PushbackTarget,
        route::PendingRouteEdit,
        vectoring::{is_vectorable, AirborneEditField, AirborneMenuSubmenu, VectorTrigger},
    },
    lists::TrafficListKind,
    student::{
        marks::{ActiveCellEditor, MarkEditorHost},
        runways::ActiveRunways,
    },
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

/// Preserved local instructor exercise while the student join form is open.
#[derive(Debug, Default)]
pub struct SuspendedScenario {
    pub pending_scenario: Option<PathBuf>,
    pub scenario: Option<Arc<ResolvedScenario>>,
}

/// Open student context menu anchor plus its optional transfer submenu state.
#[derive(Debug, Clone, PartialEq)]
pub struct StudentOpenMenu {
    pub anchor: Point<Pixels>,
    pub transfer_submenu_open: bool,
}

#[derive(Debug, Default)]
pub struct StudentInteraction {
    active_runways_by_airport: Vec<(String, ActiveRunways)>,
    pub runways_seeded: bool,
    pub runway_picker_open: bool,
    pub selected_aircraft: Option<AircraftId>,
    pub menu: Option<StudentOpenMenu>,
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

    #[must_use]
    pub fn menu_anchor(&self) -> Option<Point<Pixels>> {
        self.menu.as_ref().map(|menu| menu.anchor)
    }

    pub fn open_menu(&mut self, aircraft: AircraftId, anchor: Point<Pixels>) {
        self.selected_aircraft = Some(aircraft);
        self.runway_picker_open = false;
        self.active_cell_editor = None;
        self.edit_hint = None;
        self.menu = Some(StudentOpenMenu {
            anchor,
            transfer_submenu_open: false,
        });
    }

    pub fn select(&mut self, aircraft: Option<AircraftId>) -> bool {
        let changed = self.selected_aircraft != aircraft
            || self.menu.is_some()
            || self.active_cell_editor.is_some()
            || self.edit_hint.is_some();
        self.selected_aircraft = aircraft;
        self.menu = None;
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
        let closed_menu = self.menu.take().is_some();
        closed_menu || closed_map_editor
    }

    /// Reconciles student selection and active inline editor against the latest aircraft list.
    pub fn retain_selection(&mut self, aircraft: &[AircraftState]) {
        if let Some(selected_id) = self.selected_aircraft.as_ref() {
            if !aircraft
                .iter()
                .any(|entry| &entry.aircraft_id == selected_id)
            {
                self.selected_aircraft = None;
                self.menu = None;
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
        }
    }
}

#[derive(Debug)]
pub enum StudentRoleState {
    JoinForm {
        suspended: Option<SuspendedScenario>,
    },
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
            | Self::Student(
                StudentRoleState::JoinForm { .. } | StudentRoleState::SelectPosition { .. },
            ) => None,
        }
    }

    pub(crate) fn student_interaction_mut(&mut self) -> Option<&mut StudentInteraction> {
        match self {
            Self::Student(StudentRoleState::Admitted { interaction, .. }) => Some(interaction),
            Self::Instructor(_)
            | Self::Student(
                StudentRoleState::JoinForm { .. } | StudentRoleState::SelectPosition { .. },
            ) => None,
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
            Self::Instructor(_) | Self::Student(StudentRoleState::JoinForm { .. }) => None,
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

/// Active submenu inside an open instructor aircraft context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstructorSubmenu {
    Transfer,
    Pattern,
    Airborne(AirborneMenuSubmenu),
}

/// Open instructor aircraft context menu anchor and optional expanded submenu.
///
/// Encoding the submenu inside `OpenMenu` makes a submenu without a menu or two simultaneous
/// submenus unrepresentable.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenMenu {
    pub anchor: Point<Pixels>,
    pub submenu: Option<InstructorSubmenu>,
}

impl OpenMenu {
    #[must_use]
    pub const fn new(anchor: Point<Pixels>) -> Self {
        Self {
            anchor,
            submenu: None,
        }
    }
}

/// Active inline numeric editor inside the `AIRBORNE` section of `AIRCRAFT CONTROL`.
///
/// Coupling `hint` to `AirborneEditor` ensures dismissing the editor always drops its validation
/// hint (preventing stale hints).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AirborneEditor {
    pub field: AirborneEditField,
    pub hint: Option<SharedString>,
}

impl AirborneEditor {
    #[must_use]
    pub const fn new(field: AirborneEditField) -> Self {
        Self { field, hint: None }
    }
}

/// Instructor's in-progress traffic pattern join selection shared between panel and menu.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PatternJoinDraft {
    pub runway: Option<String>,
    pub direction: Option<PatternDirection>,
    /// Leg entered after a join via a VFR point; `None` means `DOWNWIND`.
    pub via_leg: Option<PatternLeg>,
}

impl PatternJoinDraft {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.runway.is_none() && self.direction.is_none() && self.via_leg.is_none()
    }
}

#[derive(Debug, Default)]
pub struct InstructorInteraction {
    pub selected_aircraft: Option<AircraftId>,
    pub mode: InteractionMode,
    pub menu: Option<OpenMenu>,
    pub pattern_join: PatternJoinDraft,
    pub vector_turn_direction: TurnDirection,
    pub vector_cursor: Option<Point<Pixels>>,
    pub airborne_editor: Option<AirborneEditor>,
    pub(crate) pending_route: Option<PendingRouteEdit>,
}

impl InstructorInteraction {
    #[must_use]
    pub(crate) const fn vector_trigger(&self) -> Option<VectorTrigger> {
        self.mode.vector_trigger()
    }

    #[must_use]
    pub fn menu_anchor(&self) -> Option<Point<Pixels>> {
        self.menu.as_ref().map(|menu| menu.anchor)
    }

    pub(crate) fn open_menu(&mut self, anchor: Point<Pixels>) {
        self.menu = Some(OpenMenu::new(anchor));
    }

    pub(crate) const fn dismiss_menu(&mut self) -> bool {
        self.menu.take().is_some()
    }

    pub(crate) fn select(&mut self, aircraft: Option<AircraftId>) -> bool {
        if aircraft.is_some() && self.selected_aircraft == aircraft {
            return false;
        }
        let changed = self.selected_aircraft != aircraft
            || self.mode != InteractionMode::Idle
            || self.menu.is_some()
            || !self.pattern_join.is_empty()
            || self.airborne_editor.is_some()
            || self.pending_route.is_some();
        let cursor = self.vector_cursor;
        *self = Self {
            selected_aircraft: aircraft,
            vector_cursor: cursor,
            ..Self::default()
        };
        changed
    }

    pub(crate) fn retain_selection(&mut self, aircraft: &[AircraftState]) {
        let Some(selected_id) = self.selected_aircraft.as_ref() else {
            self.pending_route = None;
            return;
        };
        let Some(selected) = aircraft
            .iter()
            .find(|entry| &entry.aircraft_id == selected_id)
        else {
            let cursor = self.vector_cursor;
            *self = Self {
                vector_cursor: cursor,
                ..Self::default()
            };
            return;
        };
        if !super::instructor::route::can_edit_ground_route(selected.physical.ground_state) {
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
            if let Some(menu) = self.menu.as_mut() {
                if matches!(menu.submenu, Some(InstructorSubmenu::Airborne(_))) {
                    menu.submenu = None;
                }
            }
            self.airborne_editor = None;
        }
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
