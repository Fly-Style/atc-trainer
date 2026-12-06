use std::sync::Arc;

use atc_shared::ids::AircraftId;
use gpui::{Bounds, Pixels, SharedString};

use crate::sector::{Airport, Sector};

use super::{
    anchors::{supports_pushback, supports_taxi, visible_anchors, AnchorPaintMode},
    camera::{project_map_point, viewport, MapBounds, SectorCamera},
    context_menu::{context_menu_props, ContextMenuProps},
    control_panel::{control_panel_props, ControlPanelProps},
    pushback::{pushback_popover, PushbackPopoverProps},
    role::{ClientRole, HostingState, InteractionMode, StudentRoleState},
    route::{build_route_overlay, RouteOverlayModel},
    runways::{runway_button_props, runway_picker_props, RunwayButtonProps, RunwayPickerProps},
    traffic::TrafficSource,
    visibility::AircraftVisibilityPolicy,
    workspace::WorkspaceState,
};

pub(crate) struct ToolbarProps<'a> {
    pub open: Option<bool>,
    pub file_name: Option<&'a SharedString>,
    pub runway_button: Option<RunwayButtonProps>,
    pub runway_picker: Option<RunwayPickerProps>,
    pub host: Option<HostButtonProps>,
    pub join: bool,
}

pub(crate) struct HostButtonProps {
    pub label: &'static str,
    pub enabled: bool,
}

pub(crate) struct ScenarioBarProps<'a> {
    pub summary: Option<&'a SharedString>,
    pub enabled: bool,
}

pub(crate) struct HostBannerProps<'a> {
    pub address: &'a SharedString,
    pub join_string: &'a SharedString,
    pub summary: &'a SharedString,
}

pub(crate) struct StudentBannerProps<'a> {
    pub summary: &'a SharedString,
}

pub(crate) struct StatusBarProps {
    pub hint: &'static str,
    pub prompt: Option<&'static str>,
}

pub(crate) enum JoinScreenProps {
    Form {
        busy: bool,
    },
    SectorMismatch {
        title: SharedString,
        id: SharedString,
        description: SharedString,
        busy: bool,
    },
}

pub(crate) struct MapChromeProps<'a> {
    pub airport: Option<&'a Airport>,
    pub anchors_visible: bool,
    pub allow_aircraft_menu: bool,
    pub picking_pushback: bool,
}

pub(crate) struct MapWorkspaceViewModel<'a> {
    pub toolbar: ToolbarProps<'a>,
    pub scenario: Option<ScenarioBarProps<'a>>,
    pub host: Option<HostBannerProps<'a>>,
    pub student: Option<StudentBannerProps<'a>>,
    pub status: Option<StatusBarProps>,
    pub chrome: MapChromeProps<'a>,
    pub sector: Option<&'a Arc<Sector>>,
    pub selected: usize,
    pub airport_bounds: Option<MapBounds>,
    pub camera: SectorCamera,
    pub anchor_paint: Option<AnchorPaintMode>,
    pub traffic: Option<TrafficSource>,
    pub visibility: AircraftVisibilityPolicy,
    pub selected_aircraft: Option<&'a AircraftId>,
    pub selected_route: Option<RouteOverlayModel>,
    pub control_panel: Option<ControlPanelProps>,
    pub menu: Option<ContextMenuProps>,
    pub has_overlay: bool,
    pub pushback: Option<PushbackPopoverProps<'a>>,
}

#[expect(
    clippy::large_enum_variant,
    reason = "The per-frame projection keeps overlay rows inline and avoids heap allocation."
)]
pub(crate) enum ScreenViewModel<'a> {
    Join(JoinScreenProps),
    Workspace(MapWorkspaceViewModel<'a>),
}

pub(crate) struct WorkspaceViewModel<'a> {
    pub screen: ScreenViewModel<'a>,
    pub error: Option<SharedString>,
}

impl<'a> WorkspaceViewModel<'a> {
    pub(crate) fn project(state: &'a WorkspaceState, map: Bounds<Pixels>) -> Self {
        let error = state.error().cloned();
        let file_name = state.sector.as_ref().map(|(name, _)| name);
        let student = state.joined_student();
        let busy = state.pending_op().is_some();
        if let Some(screen) = join_screen(state, file_name, student.is_some(), busy) {
            return Self {
                screen: ScreenViewModel::Join(screen),
                error,
            };
        }
        let instructor = state.role().instructor();
        let interaction = instructor.map(|role| &role.interaction);
        let local = instructor.is_some_and(|role| matches!(role.hosting, HostingState::Local));
        let selected_aircraft =
            interaction.and_then(|interaction| interaction.selected_aircraft.as_ref());
        let airport = state.airport();
        let anchors = visible_anchors(airport, state.role());
        let picking_pushback =
            interaction.is_some_and(|interaction| interaction.pushback_selection().is_some());
        let picking_route = interaction.is_some_and(super::role::InstructorInteraction::picking_route);
        let target =
            interaction.and_then(super::role::InstructorInteraction::pushback_target_index);
        let selected_aircraft_state = selected_aircraft.and_then(|id| {
            state
                .aircraft()
                .iter()
                .find(|aircraft| &aircraft.aircraft_id == id)
        });
        let menu = interaction.and_then(|interaction| {
            interaction.menu_anchor?;
            context_menu_props(interaction, selected_aircraft_state?, map)
        });
        let traffic = state.traffic();
        let student_position_type = state
            .session
            .as_deref()
            .and_then(|session| session.state.student_position.as_ref())
            .map(|position| position.position_type)
            .or_else(|| student.map(|admission| admission.position_type));
        let visibility = AircraftVisibilityPolicy::for_role(state.role(), student_position_type);
        let required_airport = traffic.as_ref().and_then(TrafficSource::required_airport);
        let selected_route = interaction.and_then(|interaction| {
            build_route_overlay(
                interaction,
                selected_aircraft_state?,
                airport?,
                required_airport,
            )
        });
        let control_panel = control_panel_props(state.role(), selected_aircraft_state, anchors, map);
        let pushback = interaction.and_then(|interaction| {
            let anchor = anchors.get(target?)?;
            let transform = state.camera.layout(state.airport_bounds?, viewport(map));
            let center = project_map_point(transform, map.origin, anchor.position);
            pushback_popover(interaction, center, map)
        });
        let error = error.or_else(|| {
            instructor?;
            state.anchor_error.clone()
        });
        let can_join = state.can_join();
        let student_interaction = student
            .and_then(|_| state.role().student_interaction())
            .filter(|interaction| interaction.runways_seeded);
        let picker_airport = state.runway_picker_airport();
        let active_runways = state.active_runways();
        let runway_button = student_interaction
            .zip(active_runways)
            .map(|(interaction, active)| {
                runway_button_props(active, interaction.runway_picker_open)
            });
        let runway_picker = student_interaction
            .filter(|interaction| interaction.runway_picker_open)
            .zip(picker_airport.zip(active_runways))
            .map(|(_, (picker_airport, active))| runway_picker_props(picker_airport, active));
        Self {
            error,
            screen: ScreenViewModel::Workspace(MapWorkspaceViewModel {
                toolbar: ToolbarProps {
                    open: local.then_some(state.can_open()),
                    file_name,
                    runway_button,
                    runway_picker,
                    host: host_button(instructor, file_name.is_some(), can_join),
                    join: can_join,
                },
                scenario: (local && file_name.is_some()).then_some(ScenarioBarProps {
                    enabled: state.can_open(),
                    summary: state.scenario_summary.as_ref(),
                }),
                host: instructor.and_then(|role| {
                    let HostingState::Hosting(host) = &role.hosting else {
                        return None;
                    };
                    Some(HostBannerProps {
                        address: &host.address,
                        join_string: &host.join_string,
                        summary: &state.summary,
                    })
                }),
                student: student.map(|_| StudentBannerProps {
                    summary: &state.summary,
                }),
                status: file_name.map(|_| StatusBarProps {
                    hint: status_bar_hint(state.role()),
                    prompt: picking_prompt(
                        state.role(),
                        anchors.iter().any(supports_pushback),
                        anchors.iter().any(supports_taxi),
                    ),
                }),
                chrome: MapChromeProps {
                    airport,
                    anchors_visible: !anchors.is_empty(),
                    allow_aircraft_menu: instructor.is_some(),
                    picking_pushback,
                },
                sector: state.sector.as_ref().map(|(_, sector)| sector),
                selected: state.selected,
                airport_bounds: state.airport_bounds,
                camera: state.camera,
                anchor_paint: instructor.map(|_| {
                    if picking_pushback {
                        AnchorPaintMode::PickingPushback {
                            selected_target: target,
                        }
                    } else if picking_route {
                        AnchorPaintMode::PickingRoute
                    } else {
                        AnchorPaintMode::Normal
                    }
                }),
                traffic,
                visibility,
                selected_aircraft,
                selected_route,
                has_overlay: control_panel.is_some()
                    || interaction.is_some_and(|interaction| {
                        interaction.menu_anchor.is_some() || target.is_some()
                    }),
                control_panel,
                menu,
                pushback,
            }),
        }
    }
}

fn host_button(
    instructor: Option<&super::role::InstructorRoleState>,
    has_sector: bool,
    enabled: bool,
) -> Option<HostButtonProps> {
    let instructor = instructor.filter(|_| has_sector)?;
    let label = match instructor.hosting {
        HostingState::Local => "Host Session",
        HostingState::Starting => "Starting…",
        HostingState::Hosting(_) => "Hosting",
    };
    Some(HostButtonProps { label, enabled })
}

fn join_screen(
    state: &WorkspaceState,
    file_name: Option<&SharedString>,
    matching_sector: bool,
    busy: bool,
) -> Option<JoinScreenProps> {
    match state.role() {
        ClientRole::Student(StudentRoleState::JoinForm) => Some(JoinScreenProps::Form { busy }),
        ClientRole::Student(StudentRoleState::Admitted { admission, .. }) if !matching_sector => {
            let description = file_name.map_or_else(
                || "Choose the matching sector .isc file to open the session.".into(),
                |name| format!("{name} does not match the host’s sector. Choose the matching sector .isc file.").into(),
            );
            Some(JoinScreenProps::SectorMismatch {
                title: format!("Required sector · {}", admission.sector_name).into(),
                id: admission.sector_id.to_string().into(),
                description,
                busy,
            })
        }
        _ => None,
    }
}

const fn status_bar_hint(role: &ClientRole) -> &'static str {
    if matches!(role, ClientRole::Student(_)) {
        "Drag labels to reposition · Drag to pan · Scroll to zoom"
    } else {
        "Left-click aircraft to select · Right-click aircraft for actions · Drag labels to reposition · Click anchors to append route · Drag to pan · Scroll to zoom"
    }
}

#[must_use]
const fn picking_prompt(
    role: &ClientRole,
    has_pushback_anchors: bool,
    has_taxi_anchors: bool,
) -> Option<&'static str> {
    let ClientRole::Instructor(instructor) = role else {
        return None;
    };
    match &instructor.interaction.mode {
        InteractionMode::Idle => None,
        InteractionMode::PickPushback {
            target: Some(_), ..
        } => Some("Choose a pushback heading · Esc to cancel"),
        InteractionMode::PickPushback { .. } if !has_pushback_anchors => {
            Some("No pushback anchors for this airport · Esc to cancel")
        }
        InteractionMode::PickPushback {
            with_startup: false,
            ..
        } => Some("Click a pushback anchor · Esc to cancel"),
        InteractionMode::PickPushback {
            with_startup: true, ..
        } => Some("Click a pushback anchor for pushback and startup · Esc to cancel"),
        InteractionMode::PickRoute if !has_taxi_anchors => {
            Some("No taxi anchors for this airport · Esc to cancel")
        }
        InteractionMode::PickRoute => Some("Click anchors to append route · Esc to cancel"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{core::role::InstructorInteraction, sector::Anchor};
    use atc_shared::{AnchorCapability, AnchorSpeedClass};
    #[test]
    fn footer_only_shows_instructor_actions_and_picking_prompts_to_instructors() {
        let student = ClientRole::Student(StudentRoleState::JoinForm);
        let mut instructor =
            ClientRole::Instructor(crate::core::role::InstructorRoleState::default());
        assert_eq!(
            status_bar_hint(&student),
            "Drag labels to reposition · Drag to pan · Scroll to zoom"
        );
        assert_eq!(
            status_bar_hint(&instructor),
            "Left-click aircraft to select · Right-click aircraft for actions · Drag labels to reposition · Click anchors to append route · Drag to pan · Scroll to zoom"
        );
        assert_eq!(picking_prompt(&student, true, true), None);
        assert_eq!(picking_prompt(&instructor, true, true), None);
        for (mode, pushback_available, taxi_available, expected) in [
            (
                InteractionMode::PickRoute,
                true,
                true,
                "Click anchors to append route · Esc to cancel",
            ),
            (
                InteractionMode::PickRoute,
                true,
                false,
                "No taxi anchors for this airport · Esc to cancel",
            ),
            (
                InteractionMode::pick_pushback(false),
                true,
                true,
                "Click a pushback anchor · Esc to cancel",
            ),
            (
                InteractionMode::pick_pushback(true),
                true,
                true,
                "Click a pushback anchor for pushback and startup · Esc to cancel",
            ),
            (
                InteractionMode::pick_pushback(false),
                false,
                true,
                "No pushback anchors for this airport · Esc to cancel",
            ),
        ] {
            instructor.instructor_mut().unwrap().interaction.mode = mode;
            assert_eq!(
                picking_prompt(&instructor, pushback_available, taxi_available),
                Some(expected)
            );
        }
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(AircraftId::new("ac_1")),
            mode: InteractionMode::pick_pushback(false),
            menu_anchor: None,
            ..Default::default()
        };
        let multi = Anchor {
            id: "PB-100".into(),
            lat_deg: 0.0,
            lon_deg: 0.0,
            position: [0.0; 2],
            speed_class: AnchorSpeedClass::Standard,
            capabilities: vec![
                AnchorCapability::PushbackFacing(90),
                AnchorCapability::PushbackFacing(270),
            ],
        };
        assert!(interaction.pick_pushback_target(0, &multi).is_none());
        instructor.instructor_mut().unwrap().interaction = interaction;
        assert_eq!(
            picking_prompt(&instructor, true, true),
            Some("Choose a pushback heading · Esc to cancel")
        );
        assert_eq!(picking_prompt(&student, true, true), None);
    }

    #[test]
    fn projects_runway_button_and_popover_only_for_joined_student() {
        use crate::{
            core::{
                runways::RunwayUse,
                workspace::{WorkspaceConfig, WorkspaceIntent, WorkspaceState},
            },
            sector,
        };
        use atc_shared::{
            ids::{PositionId, SessionHash, SessionId, StudentToken},
            protocol::{JoinStudentResponse, ServerEvent},
            role::StudentPositionType,
            session::{SessionState, SessionStatus},
        };
        use time::OffsetDateTime;

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("UKBU.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(
            &manifest,
            "[GEO]\nF;ukbb.geo\n[RUNWAY]\nUKBB;18L;36R;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\n",
        )
        .unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.34;30.89;50.35;30.90;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let sector_id = sector.identity.sector_id.clone();

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(WorkspaceIntent::StartSectorLoad(manifest));
        workspace.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });

        let instructor_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(instructor_ws) = instructor_vm.screen else {
            panic!("expected instructor workspace");
        };
        assert!(instructor_ws.toolbar.runway_button.is_none());
        assert!(instructor_ws.toolbar.runway_picker.is_none());

        workspace.apply(WorkspaceIntent::ShowJoinForm);
        workspace.apply(WorkspaceIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        workspace.apply(WorkspaceIntent::JoinCompleted {
            address: "http://127.0.0.1:8080".into(),
            result: Ok(Box::new(JoinStudentResponse {
                student_token: StudentToken::new("stu_1"),
                session_id: SessionId::new("sess_1"),
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                sector_id: sector_id.clone(),
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
            })),
        });

        // Before the initial WebSocket snapshot seeds active runways, the picker stays hidden
        // and pre-snapshot edits cannot be accepted and then overwritten.
        let pre_seed_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(pre_seed_ws) = pre_seed_vm.screen else {
            panic!("expected student workspace");
        };
        assert!(pre_seed_ws.toolbar.runway_button.is_none());
        assert!(pre_seed_ws.toolbar.runway_picker.is_none());
        assert!(!workspace.apply(WorkspaceIntent::ToggleRunwayPicker).changed);
        assert!(
            !workspace
                .apply(WorkspaceIntent::ToggleActiveRunway {
                    runway: "18L".into(),
                    kind: RunwayUse::Dep,
                })
                .changed
        );

        workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(SessionState {
                session_id: SessionId::new("sess_1"),
                name: "Test".into(),
                session_hash: SessionHash::new("join-X"),
                status: SessionStatus::Running,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
                student_position: None,
                trainers: Vec::new(),
                aircraft: Vec::new(),
                active_runway: "36R".into(),
                metar: String::new(),
                server_time: OffsetDateTime::now_utc(),
                revision: 1,
            })),
        )));

        let closed_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(closed_ws) = closed_vm.screen else {
            panic!("expected student workspace");
        };
        let button = closed_ws.toolbar.runway_button.unwrap();
        assert_eq!(button.label.as_ref(), "RWY: 36R ▾");
        assert!(!button.open);
        assert!(button.has_active);
        assert!(closed_ws.toolbar.runway_picker.is_none());

        workspace.apply(WorkspaceIntent::ToggleRunwayPicker);
        workspace.apply(WorkspaceIntent::ToggleActiveRunway {
            runway: "36R".into(),
            kind: RunwayUse::Arr,
        });
        let open_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(open_ws) = open_vm.screen else {
            panic!("expected student workspace");
        };
        let button = open_ws.toolbar.runway_button.unwrap();
        assert_eq!(button.label.as_ref(), "RWY: D 36R ▾");
        assert!(button.open);
        assert!(button.has_active);
        let picker = open_ws.toolbar.runway_picker.unwrap();
        assert_eq!(picker.header.as_ref(), "UKBB · RUNWAYS IN USE");
        assert_eq!(picker.rows.len(), 2);
        assert!(picker.rows[1].dep_active && !picker.rows[1].arr_active);
    }
}
