use std::sync::Arc;

use atc_shared::ids::AircraftId;
use gpui::{Bounds, Pixels, SharedString};

use crate::sector::{Airport, Sector};

use super::{
    anchors::{supports_pushback, supports_taxi, visible_anchors, AnchorPaintMode},
    camera::{project_map_point, viewport, MapBounds, SectorCamera},
    context_menu::{context_menu_props, ContextMenuProps},
    control_panel::{control_panel_props, ControlPanelProps},
    lists::{
        build_lists, cell_editor_props, list_toggle_buttons, traffic_lists_overlay_props,
        ListToggleButtonProps, TrafficListsOverlayProps,
    },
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
    pub list_buttons: Option<[ListToggleButtonProps; 2]>,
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
    pub traffic_lists: Option<TrafficListsOverlayProps>,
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
        let selected_aircraft = state.selected_aircraft();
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
        let visibility = state.visibility_policy();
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
        let admitted_student = student.and_then(|_| state.role().student_interaction());
        let student_interaction = admitted_student.filter(|interaction| interaction.runways_seeded);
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
        let (list_buttons, traffic_lists) = if let (Some(_), Some(viewed_airport)) =
            (traffic.as_ref(), airport)
        {
            let lists_state = state.lists();
            let projection = build_lists(
                required_airport,
                viewed_airport,
                state.aircraft(),
                visibility,
                lists_state.departures.filter,
                lists_state.arrivals.filter,
                selected_aircraft,
            );
            let buttons = list_toggle_buttons(lists_state, &projection);
            let read_only = admitted_student.is_none();
            let edit_hint = admitted_student.and_then(|student| student.edit_hint.clone());
            let active_editor = admitted_student
                .and_then(|student| student.active_cell_editor.as_ref())
                .and_then(|editor| {
                    let target = state
                        .aircraft()
                        .iter()
                        .find(|entry| entry.aircraft_id == editor.aircraft_id)?;
                    let editor_airport = picker_airport.unwrap_or(viewed_airport);
                    let sid_candidates = state.sid_candidates_for_aircraft(target);
                    cell_editor_props(editor, target, editor_airport, active_runways, &sid_candidates)
                });
            let overlay = traffic_lists_overlay_props(
                &viewed_airport.id,
                lists_state,
                projection,
                read_only,
                edit_hint,
                active_editor,
            );
            (Some(buttons), overlay)
        } else {
            (None, None)
        };
        Self {
            error,
            screen: ScreenViewModel::Workspace(MapWorkspaceViewModel {
                toolbar: ToolbarProps {
                    open: local.then_some(state.can_open()),
                    file_name,
                    runway_button,
                    runway_picker,
                    list_buttons,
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
                traffic_lists,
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
        "Left-click aircraft or list row to select · Click DEP/ARR cells to edit (Assumed only) · Drag labels to reposition · Drag to pan · Scroll to zoom"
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
            "Left-click aircraft or list row to select · Click DEP/ARR cells to edit (Assumed only) · Drag labels to reposition · Drag to pan · Scroll to zoom"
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
                atc_positions: Vec::new(),
                emulated_neighbors: Vec::new(),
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

    #[test]
    fn projects_dep_arr_lists_read_only_for_instructor_and_live_sid_editor_for_student() {
        use crate::{
            core::{
                lists::{CellEditorBodyProps, EditableListCell, TrafficListKind},
                runways::RunwayUse,
                workspace::{WorkspaceConfig, WorkspaceIntent, WorkspaceState},
            },
            sector,
        };
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
                MovementMode, PhysicalAircraftState, SquawkMode, StudentAircraftState,
                WakeTurbulenceCategory,
            },
            ground::GroundState,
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
            concat!(
                "[GEO]\n",
                "F;ukbb.geo\n",
                "[RUNWAY]\n",
                "UKBB;18L;36R;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\n",
                "UKBB;18R;36L;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\n",
            ),
        )
        .unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.34;30.89;50.35;30.90;RUNWAY;\n",
        )
        .unwrap();
        std::fs::write(
            include.join("ukbb.sid"),
            "UKBB;36R;BASO1R;BASOR;BASOR;\nUKBB;36L;BASO1S;BASOR;BASOR;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let sector_id = sector.identity.sector_id.clone();

        let dep = AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: "BASOR L984".into(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                lat_deg: 50.34,
                lon_deg: 30.89,
                heading_deg: 180.0,
                altitude_ft: 400.0,
                ground_speed_kt: 0.0,
                air_speed_kt: None,
                movement_mode: MovementMode::Parked,
                squawk_mode: SquawkMode::Standby,
                squawk_code: None,
                stand_label: None,
                ground_state: GroundState::New,
                active_ground_route: Vec::new(),
                draft_ground_route: Vec::new(),
                active_pushback: None,
                active_ground_leg_speed_kt: None,
                auto_stopped_for_occupancy: false,
            },
            student: StudentAircraftState {
                label_control: LabelControlState::Assumed,
                scratchpad: Some("HP B".into()),
                ..StudentAircraftState::default()
            },
            draft_path: None,
            active_path: None,
            revision: 1,
        };
        let snapshot = SessionState {
            session_id: SessionId::new("sess_1"),
            name: "Test".into(),
            session_hash: SessionHash::new("join-X"),
            status: SessionStatus::Running,
            sector_id: sector_id.clone(),
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
            atc_positions: Vec::new(),
            emulated_neighbors: Vec::new(),
            student_position: None,
            trainers: Vec::new(),
            aircraft: vec![dep],
            active_runway: "36R".into(),
            metar: String::new(),
            server_time: OffsetDateTime::now_utc(),
            revision: 1,
        };

        // Instructor view: read-only lists with toolbar toggles.
        let mut instructor_ws = WorkspaceState::new(WorkspaceConfig::default());
        instructor_ws.apply(WorkspaceIntent::StartSectorLoad(manifest.clone()));
        instructor_ws.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector::load(&manifest).unwrap())),
        });
        instructor_ws.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot.clone())),
        )));
        instructor_ws.apply(WorkspaceIntent::ToggleTrafficList(
            TrafficListKind::Departures,
        ));
        let inst_vm = WorkspaceViewModel::project(&instructor_ws, Bounds::default());
        let ScreenViewModel::Workspace(inst) = inst_vm.screen else {
            panic!("expected instructor workspace");
        };
        assert_eq!(inst.toolbar.list_buttons.as_ref().unwrap()[0].label, "DEP (1)");
        let inst_lists = inst.traffic_lists.unwrap();
        assert!(inst_lists.read_only);
        assert!(inst_lists.active_editor.is_none());
        assert_eq!(
            inst_lists.departures.unwrap().rows[0].scratchpad.as_deref(),
            Some("HP B")
        );

        // Student view: SID editor live-filters candidates from active DEP runways.
        let mut student_ws = WorkspaceState::new(WorkspaceConfig::default());
        student_ws.apply(WorkspaceIntent::StartSectorLoad(manifest));
        student_ws.apply(WorkspaceIntent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });
        student_ws.apply(WorkspaceIntent::ShowJoinForm);
        student_ws.apply(WorkspaceIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        student_ws.apply(WorkspaceIntent::JoinCompleted {
            address: "http://127.0.0.1:8080".into(),
            result: Ok(Box::new(JoinStudentResponse {
                student_token: StudentToken::new("stu_1"),
                session_id: SessionId::new("sess_1"),
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
            })),
        });
        student_ws.apply(WorkspaceIntent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot)),
        )));
        student_ws.apply(WorkspaceIntent::OpenListCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_1"),
            cell: EditableListCell::Sid,
        });

        let stu_vm = WorkspaceViewModel::project(&student_ws, Bounds::default());
        let ScreenViewModel::Workspace(stu) = stu_vm.screen else {
            panic!("expected student workspace");
        };
        let editor = stu.traffic_lists.unwrap().active_editor.unwrap();
        let CellEditorBodyProps::Options { options, .. } = editor.body else {
            panic!("expected SID options");
        };
        assert_eq!(
            options
                .iter()
                .filter_map(|opt| opt.value.as_deref())
                .collect::<Vec<_>>(),
            vec!["BASO1R"]
        );

        // Enabling 36L DEP live-expands the SID picker candidates.
        student_ws.apply(WorkspaceIntent::ToggleActiveRunway {
            runway: "36L".into(),
            kind: RunwayUse::Dep,
        });
        let stu_vm_multi = WorkspaceViewModel::project(&student_ws, Bounds::default());
        let ScreenViewModel::Workspace(stu_multi) = stu_vm_multi.screen else {
            panic!("expected student workspace");
        };
        let editor = stu_multi.traffic_lists.unwrap().active_editor.unwrap();
        let CellEditorBodyProps::Options { options, .. } = editor.body else {
            panic!("expected SID options");
        };
        assert_eq!(
            options
                .iter()
                .filter_map(|opt| opt.value.as_deref())
                .collect::<Vec<_>>(),
            vec!["BASO1R", "BASO1S"]
        );
    }
}
