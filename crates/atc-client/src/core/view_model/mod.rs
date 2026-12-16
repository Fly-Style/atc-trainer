mod map;
mod overlays;
mod toolbar;

use std::sync::Arc;

use atc_shared::{aircraft::AircraftState, ids::AircraftId};
use gpui::{Bounds, Pixels, SharedString};

use crate::sector::{Airport, Sector};

use super::{
    flight_plan::FlightPlanOverlayProps,
    instructor::{
        panel::ControlPanelProps, pushback::PushbackPopoverProps, route::RouteOverlayModel,
        transfer::TransfersHudProps, vectoring::VectorOverlayModel,
    },
    lists::TrafficListsOverlayProps,
    map::{
        airspace::AirspacePaint,
        anchors::{visible_anchors, AnchorPaintMode},
        approach_gate::ApproachGate,
        camera::{MapBounds, SectorCamera},
        pattern_overlay::PatternCircuitOverlay,
        traffic::{TrafficRenderItem, TrafficSource},
    },
    role::{HostingState, InstructorInteraction, InstructorRoleState, StudentInteraction},
    session::CachedSession,
    student::{login::PositionLoginProps, runways::ActiveRunways},
    visibility::AircraftVisibilityPolicy,
    workspace::WorkspaceState,
};

pub(crate) use self::{
    map::MapChromeProps,
    overlays::AircraftMenuProps,
    toolbar::{
        HostBannerProps, JoinScreenProps, RoleBadgeProps, ScenarioBarProps, SidebarProps,
        StatusBarProps, StudentBannerProps, ToolbarProps,
    },
};

use self::{
    map::project_map,
    overlays::project_overlays,
    toolbar::{
        join_screen, position_login_screen, project_host_banner, project_scenario_bar,
        project_sidebar, project_status_bar, project_student_banner, project_toolbar,
        session_metar, ToolbarControls,
    },
};

pub(super) struct ProjectionContext<'a> {
    pub state: &'a WorkspaceState,
    pub map: Bounds<Pixels>,
    pub airport: Option<&'a Airport>,
    pub session: Option<&'a CachedSession>,
    pub selected_aircraft: Option<&'a AircraftId>,
    pub selected_aircraft_state: Option<&'a AircraftState>,
    pub instructor: Option<&'a InstructorRoleState>,
    pub interaction: Option<&'a InstructorInteraction>,
    pub local: bool,
    pub student: Option<&'a atc_shared::protocol::JoinStudentResponse>,
    pub admitted_student: Option<&'a StudentInteraction>,
    pub picker_airport: Option<&'a Airport>,
    pub active_runways: Option<&'a ActiveRunways>,
    pub traffic_source: Option<TrafficSource>,
    pub visibility: AircraftVisibilityPolicy,
}

impl<'a> ProjectionContext<'a> {
    fn new(state: &'a WorkspaceState, map: Bounds<Pixels>) -> Self {
        let instructor = state.role().instructor();
        let interaction = instructor.map(|role| &role.interaction);
        let local = instructor.is_some_and(|role| matches!(role.hosting, HostingState::Local));
        let student = state.joined_student();
        let admitted_student = student.and_then(|_| state.role().student_interaction());
        let selected_aircraft = state.selected_aircraft();
        let selected_aircraft_state = selected_aircraft.and_then(|id| {
            state
                .aircraft()
                .iter()
                .find(|aircraft| &aircraft.aircraft_id == id)
        });
        Self {
            state,
            map,
            airport: state.airport(),
            session: state.session.as_deref(),
            selected_aircraft,
            selected_aircraft_state,
            instructor,
            interaction,
            local,
            student,
            admitted_student,
            picker_airport: state.runway_picker_airport(),
            active_runways: state.active_runways(),
            traffic_source: state.traffic(),
            visibility: state.visibility_policy(),
        }
    }

    pub(super) fn required_airport(&self) -> Option<&str> {
        self.traffic_source
            .as_ref()
            .and_then(TrafficSource::required_airport)
    }
}

pub(crate) struct MapWorkspaceViewModel<'a> {
    pub toolbar: ToolbarProps<'a>,
    pub scenario: Option<ScenarioBarProps>,
    pub host: Option<HostBannerProps<'a>>,
    pub student: Option<StudentBannerProps>,
    pub status: Option<StatusBarProps>,
    pub sidebar: Option<SidebarProps<'a>>,
    pub chrome: MapChromeProps<'a>,
    pub sector: Option<&'a Arc<Sector>>,
    pub selected: usize,
    pub airport_bounds: Option<MapBounds>,
    pub camera: SectorCamera,
    pub airspace: AirspacePaint,
    pub pattern_overlays: Vec<PatternCircuitOverlay>,
    pub approach_gates: Vec<ApproachGate>,
    pub anchor_paint: Option<AnchorPaintMode>,
    pub traffic: Vec<TrafficRenderItem>,
    pub selected_aircraft: Option<&'a AircraftId>,
    pub selected_route: Option<RouteOverlayModel>,
    pub vector_overlay: Option<VectorOverlayModel>,
    pub control_panel: Option<ControlPanelProps>,
    pub traffic_lists: Option<TrafficListsOverlayProps>,
    pub transfers_hud: Option<TransfersHudProps>,
    pub flight_plan: Option<FlightPlanOverlayProps>,
    pub menu: Option<AircraftMenuProps>,
    pub has_overlay: bool,
    pub pushback: Option<PushbackPopoverProps<'a>>,
}

#[expect(
    clippy::large_enum_variant,
    reason = "The per-frame projection keeps overlay rows inline and avoids heap allocation."
)]
pub(crate) enum ScreenViewModel<'a> {
    Join(JoinScreenProps),
    PositionLogin(PositionLoginProps),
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
        let busy = state.pending_op().is_some();
        if let Some(screen) =
            join_screen(state, file_name, state.admitted_student().is_some(), busy)
        {
            return Self {
                screen: ScreenViewModel::Join(screen),
                error,
            };
        }
        if let Some(login) = position_login_screen(state) {
            return Self {
                screen: ScreenViewModel::PositionLogin(login),
                error,
            };
        }

        let ctx = ProjectionContext::new(state, map);
        let anchors = visible_anchors(ctx.airport, state.role());
        let map_proj = project_map(&ctx);
        let overlays = project_overlays(&ctx, anchors);
        let metar = session_metar(ctx.session);
        let error = error.or_else(|| {
            ctx.instructor?;
            ctx.airport
                .and_then(|airport| airport.anchors.as_ref().err())
                .map(|err| err.to_string().into())
        });

        let toolbar = project_toolbar(
            &ctx,
            file_name,
            ToolbarControls {
                runway_button: overlays.runway_button,
                runway_picker: overlays.runway_picker,
                atc_neighbors_button: overlays.atc_neighbors_button,
                atc_neighbors_popover: overlays.atc_neighbors_popover,
                transfers_button: overlays.transfers_button,
                list_buttons: overlays.list_buttons,
                flight_plan_button: overlays.flight_plan_button,
                airspace_button: map_proj.airspace_button,
                airspace_popover: map_proj.airspace_popover,
            },
        );

        Self {
            error,
            screen: ScreenViewModel::Workspace(MapWorkspaceViewModel {
                toolbar,
                scenario: project_scenario_bar(&ctx, file_name.is_some()),
                host: project_host_banner(&ctx, metar.clone()),
                student: project_student_banner(&ctx, metar),
                status: project_status_bar(state, anchors, file_name.is_some()),
                sidebar: project_sidebar(state),
                chrome: map_proj.chrome,
                sector: state.sector.as_ref().map(|(_, sector)| sector),
                selected: state.selected,
                airport_bounds: state.airport_bounds,
                camera: state.camera,
                airspace: map_proj.airspace,
                pattern_overlays: map_proj.pattern_overlays,
                approach_gates: map_proj.approach_gates,
                anchor_paint: map_proj.anchor_paint,
                traffic: map_proj.traffic,
                selected_aircraft: ctx.selected_aircraft,
                selected_route: map_proj.selected_route,
                vector_overlay: map_proj.vector_overlay,
                has_overlay: overlays.has_overlay,
                control_panel: overlays.control_panel,
                traffic_lists: overlays.traffic_lists,
                transfers_hud: overlays.transfers_hud,
                flight_plan: overlays.flight_plan,
                menu: overlays.menu,
                pushback: overlays.pushback,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::toolbar::{picking_prompt, status_bar_hint};
    use super::*;
    use crate::{
        core::role::{ClientRole, InstructorInteraction, InteractionMode, StudentRoleState},
        sector::Anchor,
    };
    use atc_shared::{AnchorCapability, AnchorSpeedClass};
    #[test]
    fn footer_only_shows_instructor_actions_and_picking_prompts_to_instructors() {
        let student = ClientRole::Student(StudentRoleState::JoinForm { suspended: None });
        let mut instructor = ClientRole::Instructor(Box::default());
        assert_eq!(
            status_bar_hint(&student),
            "Left-click aircraft or list row to select · Right-click for Assume / Transfer / Marks · Click DEP/ARR cells to edit (Assumed only) · Drag labels to reposition · Drag to pan · Scroll to zoom"
        );
        assert!(!status_bar_hint(&student).contains("anchor"));
        assert!(!status_bar_hint(&student).contains("route"));
        assert_eq!(
            status_bar_hint(&instructor),
            "Left-click aircraft or list row to select · Right-click aircraft for ground/transfer actions · Click anchors to append route · Drag labels to reposition · Drag to pan · Scroll to zoom"
        );
        assert_eq!(picking_prompt(&student, true, true, true), None);
        assert_eq!(picking_prompt(&instructor, true, true, true), None);
        for (mode, pushback_available, taxi_available, tdz_available, expected) in [
            (
                InteractionMode::PickRoute,
                true,
                true,
                true,
                "Click anchors to append route · Esc to cancel",
            ),
            (
                InteractionMode::PickRoute,
                true,
                false,
                true,
                "No taxi anchors for this airport · Esc to cancel",
            ),
            (
                InteractionMode::pick_pushback(false),
                true,
                true,
                true,
                "Click a pushback anchor · Esc to cancel",
            ),
            (
                InteractionMode::pick_pushback(true),
                true,
                true,
                true,
                "Click a pushback anchor for pushback and startup · Esc to cancel",
            ),
            (
                InteractionMode::pick_pushback(false),
                false,
                true,
                true,
                "No pushback anchors for this airport · Esc to cancel",
            ),
            (
                InteractionMode::PickLanding {
                    option: atc_shared::aircraft::LandingOption::FullStop,
                },
                true,
                true,
                true,
                "Click a TDZ anchor for Full Stop · Esc to cancel",
            ),
            (
                InteractionMode::PickLanding {
                    option: atc_shared::aircraft::LandingOption::TouchAndGo,
                },
                true,
                true,
                false,
                "No TDZ anchors for this airport · Esc to cancel",
            ),
        ] {
            instructor.instructor_mut().unwrap().interaction.mode = mode;
            assert_eq!(
                picking_prompt(
                    &instructor,
                    pushback_available,
                    taxi_available,
                    tdz_available
                ),
                Some(expected)
            );
        }
        let mut interaction = InstructorInteraction {
            selected_aircraft: Some(AircraftId::new("ac_1")),
            mode: InteractionMode::pick_pushback(false),
            ..Default::default()
        };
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
        instructor.instructor_mut().unwrap().interaction = interaction;
        assert_eq!(
            picking_prompt(&instructor, true, true, true),
            Some("Choose a pushback heading · Esc to cancel")
        );
        assert_eq!(picking_prompt(&student, true, true, true), None);
    }

    #[test]
    fn projects_runway_button_and_popover_only_for_joined_student() {
        use crate::{
            core::{
                student::runways::RunwayUse,
                workspace::{RuntimeEvent, UserIntent, WorkspaceConfig, WorkspaceState},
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
        workspace.apply(RuntimeEvent::StartSectorLoad(manifest));
        workspace.apply(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });

        let instructor_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(instructor_ws) = instructor_vm.screen else {
            panic!("expected instructor workspace");
        };
        assert!(instructor_ws.toolbar.runway_button.is_none());
        assert!(instructor_ws.toolbar.runway_picker.is_none());

        workspace.apply(UserIntent::ShowJoinForm);
        workspace.apply(UserIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        workspace.apply(RuntimeEvent::JoinCompleted {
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
        assert!(!workspace.apply(UserIntent::ToggleRunwayPicker).changed);
        assert!(
            !workspace
                .apply(UserIntent::ToggleActiveRunway {
                    runway: "18L".into(),
                    kind: RunwayUse::Dep,
                })
                .changed
        );

        workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(SessionState {
                session_id: SessionId::new("sess_1"),
                name: "Test".into(),
                session_hash: SessionHash::new("join-X"),
                status: SessionStatus::Running,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
                atc_positions: Vec::new(),
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
                emulated_neighbors: Vec::new(),
                student_position: None,
                trainers: Vec::new(),
                aircraft: Vec::new(),
                active_runway: "36R".into(),
                metar: String::new(),
                transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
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

        workspace.apply(UserIntent::ToggleRunwayPicker);
        workspace.apply(UserIntent::ToggleActiveRunway {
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
                lists::TrafficListKind,
                student::{
                    marks::{CellEditorBodyProps, EditableListCell},
                    runways::RunwayUse,
                },
                workspace::{ListIntent, RuntimeEvent, UserIntent, WorkspaceConfig, WorkspaceState},
            },
            sector,
        };
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
                PhysicalAircraftState, StudentAircraftState, WakeTurbulenceCategory,
            },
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
                altitude_ft: 400.0,
                ..PhysicalAircraftState::parked_at(50.34, 30.89, 180.0)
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
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
            emulated_neighbors: Vec::new(),
            student_position: None,
            trainers: Vec::new(),
            aircraft: vec![dep],
            active_runway: "36R".into(),
            metar: String::new(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            server_time: OffsetDateTime::now_utc(),
            revision: 1,
        };

        // Instructor view: read-only lists with toolbar toggles.
        let mut instructor_ws = WorkspaceState::new(WorkspaceConfig::default());
        instructor_ws.apply(RuntimeEvent::StartSectorLoad(manifest.clone()));
        instructor_ws.apply(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector::load(&manifest).unwrap())),
        });
        instructor_ws.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot.clone())),
        )));
        instructor_ws.apply(UserIntent::List(ListIntent::Toggle(
            TrafficListKind::Departures,
        )));
        let inst_vm = WorkspaceViewModel::project(&instructor_ws, Bounds::default());
        let ScreenViewModel::Workspace(inst) = inst_vm.screen else {
            panic!("expected instructor workspace");
        };
        assert_eq!(inst.toolbar.list_buttons.as_ref().unwrap()[0].label, "DEP (1)");
        let inst_lists = inst.traffic_lists.unwrap();
        assert!(inst_lists.read_only);
        let inst_dep = inst_lists.departures.unwrap();
        assert!(inst_dep.active_editor.is_none());
        let rmk_cell = inst_dep.rows[0]
            .cells
            .iter()
            .find(|c| c.column == crate::core::lists::ListColumnId::Remarks)
            .unwrap();
        assert_eq!(rmk_cell.text.as_ref(), "HP B");
        assert_eq!(rmk_cell.edit, None);

        // Student view: SID editor live-filters candidates from active DEP runways.
        let mut student_ws = WorkspaceState::new(WorkspaceConfig::default());
        student_ws.apply(RuntimeEvent::StartSectorLoad(manifest));
        student_ws.apply(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });
        student_ws.apply(UserIntent::ShowJoinForm);
        student_ws.apply(UserIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        student_ws.apply(RuntimeEvent::JoinCompleted {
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
        student_ws.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot)),
        )));
        student_ws.apply(UserIntent::List(ListIntent::OpenCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_1"),
            cell: EditableListCell::Sid,
        }));

        let stu_vm = WorkspaceViewModel::project(&student_ws, Bounds::default());
        let ScreenViewModel::Workspace(stu) = stu_vm.screen else {
            panic!("expected student workspace");
        };
        let editor = stu
            .traffic_lists
            .unwrap()
            .departures
            .unwrap()
            .active_editor
            .unwrap()
            .editor;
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
        student_ws.apply(UserIntent::ToggleActiveRunway {
            runway: "36L".into(),
            kind: RunwayUse::Dep,
        });
        let stu_vm_multi = WorkspaceViewModel::project(&student_ws, Bounds::default());
        let ScreenViewModel::Workspace(stu_multi) = stu_vm_multi.screen else {
            panic!("expected student workspace");
        };
        let editor = stu_multi
            .traffic_lists
            .unwrap()
            .departures
            .unwrap()
            .active_editor
            .unwrap()
            .editor;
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

    #[test]
    fn projects_position_login_then_transitions_to_workspace_with_student_transfer_menu() {
        use crate::{
            core::{
                student::menu::StudentMenuAction,
                visibility::AircraftVisibilityPolicy,
                workspace::{
                    RuntimeEvent, UserIntent, WorkspaceConfig, WorkspaceEffect, WorkspaceState,
                },
            },
            sector,
        };
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
                PendingTransfer, PhysicalAircraftState, StudentAircraftState,
                WakeTurbulenceCategory,
            },
            ground::GroundState,
            ids::{AtcCallsign, PositionId, SessionHash, SessionId, StudentToken},
            protocol::{
                CommandRejectedPayload, JoinStudentResponse, ServerEvent, SessionUpdatedPayload,
                StudentCommand,
            },
            role::StudentPositionType,
            session::{AtcPosition, ConnectionState, SessionState, SessionStatus, StudentPosition},
        };
        use gpui::{point, px, size};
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
            ),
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
        workspace.apply(RuntimeEvent::StartSectorLoad(manifest));
        workspace.apply(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });
        workspace.apply(UserIntent::ShowJoinForm);
        workspace.apply(UserIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        workspace.apply(RuntimeEvent::JoinCompleted {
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
                route: "BASOR".into(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                altitude_ft: 400.0,
                ground_state: GroundState::Cleared,
                ..PhysicalAircraftState::parked_at(50.34, 30.89, 180.0)
            },
            student: StudentAircraftState {
                label_control: LabelControlState::Free,
                pending_transfer: Some(PendingTransfer::Inbound {
                    from_position: AtcCallsign::new("UKBB_DEL"),
                }),
                ..StudentAircraftState::default()
            },
            draft_path: None,
            active_path: None,
            revision: 1,
        };

        // Snapshot arrives with position_callsign == None -> PositionLogin screen appears.
        workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(SessionState {
                session_id: SessionId::new("sess_1"),
                name: "Test".into(),
                session_hash: SessionHash::new("join-X"),
                status: SessionStatus::Running,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
                atc_positions: vec![
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBV_CTR"),
                        frequency_mhz: "135.150".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_DEL"),
                        frequency_mhz: "130.275".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_GND"),
                        frequency_mhz: "118.050".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_1_TWR"),
                        frequency_mhz: "119.300".into(),
                    },
                ],
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
                emulated_neighbors: vec![AtcCallsign::new("UKBB_1_TWR")],
                student_position: Some(StudentPosition {
                    position_id: PositionId::new("pos_1"),
                    position_type: StudentPositionType::Gnd,
                    position_callsign: None,
                    frequency_mhz: None,
                    occupied: true,
                    connection_state: ConnectionState::Connected,
                }),
                trainers: Vec::new(),
                aircraft: vec![dep],
                active_runway: "36R".into(),
                metar: String::new(),
                transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
                server_time: OffsetDateTime::now_utc(),
                revision: 1,
            })),
        )));

        let login_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::PositionLogin(login) = login_vm.screen else {
            panic!("expected PositionLogin screen");
        };
        let ordered: Vec<_> = login
            .options
            .iter()
            .map(|opt| (opt.callsign.as_str(), opt.frequency_mhz.as_ref(), opt.is_airport, opt.selected))
            .collect();
        assert_eq!(
            ordered,
            vec![
                ("UKBB_DEL", "130.275", true, false),
                ("UKBB_GND", "118.050", true, true),
                ("UKBB_1_TWR", "119.300", true, false),
                ("UKBV_CTR", "135.150", false, false),
            ]
        );
        assert_eq!(login.confirm_label.as_ref(), "Log In as UKBB_GND");
        assert!(login.confirm_enabled);

        // Select UKBB_1_TWR instead, confirm -> emits SelectPosition, rejection unlocks retry.
        workspace.apply(UserIntent::SelectLoginPosition(AtcCallsign::new(
            "UKBB_1_TWR",
        )));
        let submit = workspace.apply(UserIntent::ConfirmPositionLogin);
        assert!(submit.effects.iter().any(|effect| matches!(
            effect,
            WorkspaceEffect::SendStudentCommand(cmd)
                if matches!(
                    cmd.as_ref(),
                    StudentCommand::SelectPosition { callsign } if callsign.as_str() == "UKBB_1_TWR"
                )
        )));
        let busy_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::PositionLogin(busy) = busy_vm.screen else {
            panic!("expected PositionLogin screen while submitting");
        };
        assert!(!busy.confirm_enabled);
        assert_eq!(busy.confirm_label.as_ref(), "Logging in…");

        workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::CommandRejected(CommandRejectedPayload {
                correlation_id: "m1".into(),
                code: "bad_request".into(),
                message: "transient error".into(),
            }),
        )));
        let retry_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::PositionLogin(retry) = retry_vm.screen else {
            panic!("expected PositionLogin screen after rejection");
        };
        assert!(retry.confirm_enabled);

        // Server confirms SelectPosition via SessionUpdated -> smooth transition to Workspace
        // with updated TWR visibility policy, pre-seeded RWY picker, and student banner.
        workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionUpdated(Box::new(SessionUpdatedPayload {
                status: None,
                active_runway: None,
                student_position: Some(StudentPosition {
                    position_id: PositionId::new("pos_1"),
                    position_type: StudentPositionType::Twr,
                    position_callsign: Some(AtcCallsign::new("UKBB_1_TWR")),
                    frequency_mhz: Some("119.300".into()),
                    occupied: true,
                    connection_state: ConnectionState::Connected,
                }),
                emulated_neighbors: None,
                revision: 2,
            })),
        )));
        assert!(matches!(
            workspace.visibility_policy(),
            AircraftVisibilityPolicy::Tower {
                aerodrome_lon_lat: Some(_)
            }
        ));
        let ws_vm = WorkspaceViewModel::project(
            &workspace,
            Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0))),
        );
        let ScreenViewModel::Workspace(ws) = ws_vm.screen else {
            panic!("expected live Workspace after SelectPosition acknowledgement");
        };
        assert!(ws.chrome.allow_aircraft_menu);
        assert_eq!(
            ws.toolbar.role_badge,
            Some(RoleBadgeProps {
                label: "STUDENT",
                tone: crate::core::UiTone::Active,
            })
        );
        assert_eq!(
            ws.toolbar.position_label.as_ref().map(AsRef::as_ref),
            Some("UKBB_1_TWR · 119.300")
        );
        assert!(ws.toolbar.runway_button.is_some());
        assert!(ws.toolbar.flight_plan_button.is_some());
        assert!(ws.toolbar.atc_neighbors_button.is_none());
        assert!(ws.toolbar.atc_neighbors_popover.is_none());
        assert!(ws.toolbar.transfers_button.is_none());
        assert!(ws.transfers_hud.is_none());
        assert!(ws
            .student
            .unwrap()
            .status_summary
            .as_ref()
            .ends_with("UKBB · 1 aircraft"));

        // Right-clicking inbound aircraft opens Student context menu with Accept/Reject.
        workspace.apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_1")),
            anchor: point(px(120.0), px(120.0)),
        });
        let menu_vm = WorkspaceViewModel::project(
            &workspace,
            Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0))),
        );
        let ScreenViewModel::Workspace(menu_ws) = menu_vm.screen else {
            panic!("expected workspace");
        };
        let Some(AircraftMenuProps::Student(menu)) = menu_ws.menu else {
            panic!("expected student context menu");
        };
        assert_eq!(menu.rows[0].label.as_ref(), "Accept Transfer (← UKBB_DEL)");
        assert_eq!(menu.rows[0].action, Some(StudentMenuAction::AcceptTransfer));
        assert_eq!(menu.rows[1].label.as_ref(), "Reject Transfer");
        assert_eq!(menu.rows[1].action, Some(StudentMenuAction::RejectTransfer));
    }

    #[test]
    fn projects_instructor_atc_neighbors_popover_and_transfers_hud() {
        use crate::{
            core::{
                instructor::transfer::AtcNeighborGroup,
                workspace::{
                    AtcNeighborsIntent, KeyCommand, RuntimeEvent, UserIntent, WorkspaceConfig,
                    WorkspaceEffect, WorkspaceState,
                },
            },
            sector,
        };
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState,
                MovementMode, PendingTransfer, PhysicalAircraftState, StudentAircraftState,
                WakeTurbulenceCategory,
            },
            ground::GroundState,
            ids::{AtcCallsign, PositionId, SessionHash, SessionId},
            protocol::{ServerEvent, SessionUpdatedPayload, TrainerCommand},
            role::StudentPositionType,
            session::{AtcPosition, ConnectionState, SessionState, SessionStatus, StudentPosition},
        };
        use gpui::{point, px, size};
        use time::OffsetDateTime;

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("UKBU.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.34;30.89;50.35;30.90;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let sector_id = sector.identity.sector_id.clone();

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(RuntimeEvent::StartSectorLoad(manifest));
        workspace.apply(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });

        // Before a session starts, instructor toolbar omits [ATC] and [TRF] toggles.
        let local_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(local_ws) = local_vm.screen else {
            panic!("expected workspace");
        };
        assert!(local_ws.toolbar.atc_neighbors_button.is_none());
        assert!(local_ws.toolbar.transfers_button.is_none());

        let make_ac = |id: &str, callsign: &str, pending: Option<PendingTransfer>| AircraftState {
            aircraft_id: AircraftId::new(id),
            origin: AircraftOrigin::Scenario,
            callsign: callsign.into(),
            aircraft_type: "A320".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EPWA".into(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(36_000),
                route: String::new(),
                remarks: String::new(),
            },
            physical: PhysicalAircraftState {
                movement_mode: MovementMode::Holding,
                ground_state: GroundState::TaxiOut,
                ..PhysicalAircraftState::parked_at(50.34, 30.89, 0.0)
            },
            student: StudentAircraftState {
                label_control: if matches!(pending, Some(PendingTransfer::Outbound { .. })) {
                    LabelControlState::Assumed
                } else {
                    LabelControlState::Free
                },
                pending_transfer: pending,
                ..Default::default()
            },
            draft_path: None,
            active_path: None,
            revision: 1,
        };

        workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(SessionState {
                session_id: SessionId::new("sess_1"),
                name: "Test".into(),
                session_hash: SessionHash::new("join-X"),
                status: SessionStatus::Running,
                sector_id,
                sector_name: "UKBU".into(),
                airport_icao: Some("UKBB".into()),
                atc_positions: vec![
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_GND"),
                        frequency_mhz: "118.050".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_DEL"),
                        frequency_mhz: "130.275".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBB_1_TWR"),
                        frequency_mhz: "119.300".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKBV_CTR"),
                        frequency_mhz: "135.150".into(),
                    },
                    AtcPosition {
                        callsign: AtcCallsign::new("UKKK_GND"),
                        frequency_mhz: "119.000".into(),
                    },
                ],
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
                emulated_neighbors: vec![AtcCallsign::new("UKBB_DEL")],
                student_position: Some(StudentPosition {
                    position_id: PositionId::new("pos_1"),
                    position_type: StudentPositionType::Gnd,
                    position_callsign: Some(AtcCallsign::new("UKBB_GND")),
                    frequency_mhz: Some("118.050".into()),
                    occupied: true,
                    connection_state: ConnectionState::Connected,
                }),
                trainers: Vec::new(),
                aircraft: vec![
                    make_ac(
                        "ac_1",
                        "WZZ915",
                        Some(PendingTransfer::Outbound {
                            to_position: AtcCallsign::new("UKBB_1_TWR"),
                        }),
                    ),
                    make_ac(
                        "ac_2",
                        "AUI5101",
                        Some(PendingTransfer::Inbound {
                            from_position: AtcCallsign::new("UKBB_DEL"),
                        }),
                    ),
                ],
                active_runway: "36R".into(),
                metar: String::new(),
                transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
                server_time: OffsetDateTime::now_utc(),
                revision: 1,
            })),
        )));

        // Open ATC neighbors popover -> emits filter effect, shows Airport + FIR, locks student.
        let open_atc = workspace.apply(UserIntent::AtcNeighbors(AtcNeighborsIntent::Toggle));
        assert!(open_atc
            .effects
            .iter()
            .any(|e| matches!(e, WorkspaceEffect::OpenAtcNeighborsFilter { .. })));

        let vm = WorkspaceViewModel::project(
            &workspace,
            Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0))),
        );
        let ScreenViewModel::Workspace(ws) = vm.screen else {
            panic!("expected workspace");
        };
        assert_eq!(
            ws.toolbar.atc_neighbors_button.as_ref().unwrap().label.as_ref(),
            "ATC: DEL ▾"
        );
        let popover = ws.toolbar.atc_neighbors_popover.as_ref().unwrap();
        assert_eq!(popover.header.as_ref(), "EMULATED [ATC] (1)");
        assert_eq!(popover.rows.len(), 4);
        assert!(popover.rows[0].locked_by_student);
        assert_eq!(popover.rows[3].group, AtcNeighborGroup::Fir);
        assert_eq!(
            ws.toolbar.transfers_button.as_ref().unwrap().label.as_ref(),
            "TRF (2)"
        );
        assert!(ws.transfers_hud.is_none());

        // Filter reveals off-airport UKKK_GND; toggling UKBB_1_TWR sends SetEmulatedNeighbors.
        workspace.apply(UserIntent::AtcNeighbors(AtcNeighborsIntent::SetFilter("ukkk".into())));
        let filtered_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(filtered_ws) = filtered_vm.screen else {
            panic!("expected workspace");
        };
        assert_eq!(
            filtered_ws.toolbar.atc_neighbors_popover.unwrap().rows[0]
                .callsign
                .as_str(),
            "UKKK_GND"
        );

        let toggle_twr = workspace.apply(UserIntent::AtcNeighbors(AtcNeighborsIntent::ToggleEmulated(
            AtcCallsign::new("UKBB_1_TWR"),
        )));
        assert!(toggle_twr.effects.iter().any(|e| matches!(
            e,
            WorkspaceEffect::SendTrainerCommand(cmd)
                if matches!(
                    cmd.as_ref(),
                    TrainerCommand::SetEmulatedNeighbors { positions }
                        if positions == &[AtcCallsign::new("UKBB_DEL"), AtcCallsign::new("UKBB_1_TWR")]
                )
        )));

        // Escape dismisses ATC popover without clearing selection.
        let esc = workspace.apply(UserIntent::Key(KeyCommand::Escape, Bounds::default()));
        assert!(esc
            .effects
            .iter()
            .any(|e| matches!(e, WorkspaceEffect::CloseAtcNeighborsFilter)));

        // Server updates emulated_neighbors & instructor opens TRANSFERS HUD.
        workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionUpdated(Box::new(SessionUpdatedPayload {
                status: None,
                active_runway: None,
                student_position: None,
                emulated_neighbors: Some(vec![
                    AtcCallsign::new("UKBB_DEL"),
                    AtcCallsign::new("UKBB_1_TWR"),
                ]),
                revision: 2,
            })),
        )));
        workspace.apply(UserIntent::ToggleTransfersHud);
        let hud_vm = WorkspaceViewModel::project(&workspace, Bounds::default());
        let ScreenViewModel::Workspace(hud_ws) = hud_vm.screen else {
            panic!("expected workspace");
        };
        assert_eq!(
            hud_ws.toolbar.atc_neighbors_button.unwrap().label.as_ref(),
            "ATC: DEL, TWR1 ▾"
        );
        let hud = hud_ws.transfers_hud.unwrap();
        assert_eq!(hud.header.as_ref(), "TRANSFERS (2)");
        assert_eq!(hud.from_student[0].callsign.as_ref(), "WZZ915");
        assert_eq!(hud.to_student[0].callsign.as_ref(), "AUI5101");
    }

    #[test]
    fn toolbar_toggles_turn_ctr_boundaries_and_vfr_points_on_and_off_on_the_map() {
        use crate::{
            core::{
                map::airspace::AirspaceLayer,
                workspace::{RuntimeEvent, UserIntent, WorkspaceConfig, WorkspaceState},
            },
            sector,
        };

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("TEST.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(
            &manifest,
            "[GEO]\nF;zzbb.geo\n[ARTCC LOW]\nT;ZZBB_CTR;50.4;30.8;\nT;ZZBB_CTR;50.4;31.0;\nT;ZZBB_CTR;50.2;31.0;\nT;ZZBB_CTR;50.4;30.8;\n",
        )
        .unwrap();
        std::fs::write(include.join("zzbb.geo"), "50.34;30.89;50.35;30.90;RUNWAY;\n").unwrap();
        std::fs::write(include.join("zzbb.vfi"), "BRAVO;3000;50.40;30.95;\n").unwrap();

        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        workspace.apply(RuntimeEvent::StartSectorLoad(manifest.clone()));
        workspace.apply(RuntimeEvent::SectorLoaded {
            file_name: "TEST.isc".into(),
            result: Ok(Box::new(sector::load(&manifest).unwrap())),
        });
        let project = |workspace: &WorkspaceState| {
            let ScreenViewModel::Workspace(map) =
                WorkspaceViewModel::project(workspace, Bounds::default()).screen
            else {
                panic!("expected workspace");
            };
            let rows = map.toolbar.airspace_popover.map(|popover| {
                popover
                    .rows
                    .into_iter()
                    .map(|row| (row.layer, row.active))
                    .collect::<Vec<_>>()
            });
            (map.toolbar.airspace_button, rows, map.airspace)
        };

        let (button, popover, paint) = project(&workspace);
        assert_eq!(button.as_ref().map(|b| b.active_count), Some(2));
        assert!(popover.is_none());
        assert!(paint.ctr_boundaries && paint.vfr_points && !paint.traffic_patterns);

        assert!(workspace.apply(UserIntent::ToggleAirspaceMenu).changed);
        let (_, popover, _) = project(&workspace);
        assert_eq!(
            popover,
            Some(vec![
                (AirspaceLayer::CtrBoundaries, true),
                (AirspaceLayer::VfrPoints, true),
            ])
        );

        assert!(
            workspace
                .apply(UserIntent::ToggleAirspaceLayer(AirspaceLayer::CtrBoundaries))
                .changed
        );
        let (_, _, paint) = project(&workspace);
        assert!(!paint.ctr_boundaries && paint.vfr_points);

        workspace.apply(UserIntent::ToggleAirspaceLayer(AirspaceLayer::VfrPoints));
        let (button, popover, paint) = project(&workspace);
        assert_eq!(button.as_ref().map(|b| b.active_count), Some(0));
        assert_eq!(
            popover,
            Some(vec![
                (AirspaceLayer::CtrBoundaries, false),
                (AirspaceLayer::VfrPoints, false),
            ])
        );
        assert!(!paint.ctr_boundaries && !paint.vfr_points);

        assert!(workspace.apply(UserIntent::DismissAirspaceMenu).changed);
        let (_, popover, _) = project(&workspace);
        assert!(popover.is_none());
    }

    #[test]
    fn projects_flight_plan_strip_and_session_context_chrome_for_both_roles() {
        use crate::{
            core::{
                instructor::menu::MenuAction,
                student::menu::StudentMenuAction,
                workspace::{
                    HostStartedPayload, RuntimeEvent, UserIntent, WorkspaceConfig, WorkspaceState,
                },
            },
            sector,
        };
        use atc_shared::{
            aircraft::{
                AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, PhysicalAircraftState,
                StudentAircraftState, WakeTurbulenceCategory,
            },
            ground::GroundState,
            ids::{AtcCallsign, PositionId, SessionHash, SessionId, StudentToken},
            protocol::{JoinStudentResponse, ServerEvent},
            role::StudentPositionType,
            session::{AtcPosition, ConnectionState, SessionState, SessionStatus, StudentPosition},
        };
        use gpui::{point, px, size};
        use time::OffsetDateTime;

        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("UKBU.isc");
        let include = dir.path().join("Include");
        std::fs::create_dir(&include).unwrap();
        std::fs::write(&manifest, "[GEO]\nF;ukbb.geo\n").unwrap();
        std::fs::write(
            include.join("ukbb.geo"),
            "50.34;30.89;50.35;30.90;RUNWAY;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();
        let sector_id = sector.identity.sector_id.clone();

        let ground_dep = AircraftState {
            aircraft_id: AircraftId::new("ac_1"),
            origin: AircraftOrigin::Scenario,
            callsign: "AUI101".into(),
            aircraft_type: "B738".into(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "UKBB".into(),
                destination_airfield: "EGLL".into(),
                alternate_airfield: Some("EGKK".into()),
                cruise_altitude_ft: Some(36_000),
                route: "KAFEL L984 SUI UN858 ERSIL".into(),
                remarks: "PBN/B1D1O1S1 REG/UR-PSF".into(),
            },
            physical: PhysicalAircraftState {
                altitude_ft: 420.0,
                stand_label: Some("100".into()),
                ground_state: GroundState::Cleared,
                ..PhysicalAircraftState::parked_at(50.34, 30.89, 180.0)
            },
            student: StudentAircraftState::default(),
            draft_path: None,
            active_path: None,
            revision: 1,
        };
        let airborne = AircraftState {
            aircraft_id: AircraftId::new("ac_2"),
            callsign: "DLH999".into(),
            physical: PhysicalAircraftState {
                ground_state: GroundState::Flight,
                stand_label: None,
                ..ground_dep.physical.clone()
            },
            ..ground_dep.clone()
        };
        let metar = "UKBB 171200Z 02008KT 9999 FEW030 SCT060 18/11 Q1018";
        let snapshot = SessionState {
            session_id: SessionId::new("sess_1"),
            name: "Test".into(),
            session_hash: SessionHash::new("join-X"),
            status: SessionStatus::Running,
            sector_id: sector_id.clone(),
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
            atc_positions: vec![AtcPosition {
                callsign: AtcCallsign::new("UKBB_GND"),
                frequency_mhz: "118.050".into(),
            }],
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
            emulated_neighbors: Vec::new(),
            student_position: Some(StudentPosition {
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                position_callsign: Some(AtcCallsign::new("UKBB_GND")),
                frequency_mhz: Some("118.050".into()),
                occupied: true,
                connection_state: ConnectionState::Connected,
            }),
            trainers: Vec::new(),
            aircraft: vec![ground_dep, airborne],
            active_runway: "36R".into(),
            metar: metar.into(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            server_time: OffsetDateTime::now_utc(),
            revision: 1,
        };
        let map = Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0)));

        // Student role: sees STUDENT badge, UKBB_GND · 118.050, METAR, visible count (1, hiding Flight).
        let mut student = WorkspaceState::new(WorkspaceConfig::default());
        student.apply(RuntimeEvent::StartSectorLoad(manifest.clone()));
        student.apply(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector::load(&manifest).unwrap())),
        });
        student.apply(UserIntent::ShowJoinForm);
        student.apply(UserIntent::SubmitJoin {
            address_result: Ok("http://127.0.0.1:8080".into()),
            raw_invitation: "join-X".into(),
        });
        student.apply(RuntimeEvent::JoinCompleted {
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
        student.apply(RuntimeEvent::WebSocketConnected);
        student.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot.clone())),
        )));

        let ScreenViewModel::Workspace(stu_initial) =
            WorkspaceViewModel::project(&student, map).screen
        else {
            panic!("expected student workspace");
        };
        assert!(stu_initial.sidebar.is_none());
        assert_eq!(
            stu_initial.toolbar.role_badge,
            Some(RoleBadgeProps {
                label: "STUDENT",
                tone: crate::core::UiTone::Active,
            })
        );
        assert_eq!(
            stu_initial
                .toolbar
                .position_label
                .as_ref()
                .map(AsRef::as_ref),
            Some("UKBB_GND · 118.050")
        );
        assert!(stu_initial.toolbar.flight_plan_button.is_some());
        assert!(!stu_initial.toolbar.flight_plan_button.unwrap().open);
        assert!(stu_initial.flight_plan.is_none());
        let banner = stu_initial.student.expect("student session banner");
        assert_eq!(banner.metar.as_ref().map(AsRef::as_ref), Some(metar));
        assert_eq!(
            banner.status_summary.as_ref(),
            "CONNECTED · UKBB · 1 aircraft"
        );

        // Toggle [FPL] with no selection shows empty state; right-click -> View Flight Plan opens with data.
        student.apply(UserIntent::ToggleFlightPlan);
        let ScreenViewModel::Workspace(stu_empty_fpl) =
            WorkspaceViewModel::project(&student, map).screen
        else {
            panic!("expected student workspace");
        };
        assert!(stu_empty_fpl.flight_plan.unwrap().plan.is_none());

        student.apply(UserIntent::CloseFlightPlan);
        student.apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_1")),
            anchor: point(px(100.0), px(100.0)),
        });
        student.apply(UserIntent::ChooseStudentMenuAction(
            StudentMenuAction::ViewFlightPlan,
        ));
        let ScreenViewModel::Workspace(stu_fpl) =
            WorkspaceViewModel::project(&student, map).screen
        else {
            panic!("expected student workspace");
        };
        assert!(stu_fpl.toolbar.flight_plan_button.unwrap().open);
        let plan = stu_fpl
            .flight_plan
            .expect("flight plan overlay")
            .plan
            .expect("selected aircraft flight plan");
        assert_eq!(plan.callsign.as_ref(), "AUI101");
        assert_eq!(plan.type_and_wake.as_ref(), "B738/M");
        assert_eq!(plan.adep.as_ref(), "UKBB");
        assert_eq!(plan.ades.as_ref(), "EGLL");
        assert_eq!(plan.altn.as_ref(), "EGKK");
        assert_eq!(plan.rfl.as_ref(), "FL360");
        assert_eq!(plan.stand.as_ref(), "100");
        assert_eq!(plan.route.as_ref(), "KAFEL L984 SUI UN858 ERSIL");
        assert_eq!(plan.remarks.as_ref(), "PBN/B1D1O1S1 REG/UR-PSF");

        // Instructor role: local mode shows sidebar; hosting hides sidebar and shows INSTRUCTOR
        // badge, host banner with student callsign + METAR + 2 aircraft, and Flight Plan access.
        let mut instructor = WorkspaceState::new(WorkspaceConfig::default());
        instructor.apply(RuntimeEvent::StartSectorLoad(manifest));
        instructor.apply(RuntimeEvent::SectorLoaded {
            file_name: "UKBU.isc".into(),
            result: Ok(Box::new(sector)),
        });
        assert!(matches!(
            WorkspaceViewModel::project(&instructor, map).screen,
            ScreenViewModel::Workspace(ws) if ws.sidebar.is_some()
        ));
        instructor.apply(UserIntent::HostSessionRequested);
        instructor.apply(RuntimeEvent::HostStarted(Ok(Box::new(
            HostStartedPayload {
                address: "http://127.0.0.1:8080".into(),
                join_string: "join-X".into(),
                session_id: SessionId::new("sess_1"),
                trainer_token: "trn_1".into(),
            },
        ))));
        instructor.apply(RuntimeEvent::WebSocketConnected);
        instructor.apply(RuntimeEvent::ServerEventReceived(Box::new(
            ServerEvent::SessionState(Box::new(snapshot)),
        )));
        instructor.apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_2")),
            anchor: point(px(150.0), px(150.0)),
        });
        instructor.apply(UserIntent::ChooseAircraftMenuAction(
            MenuAction::ViewFlightPlan,
        ));

        let ScreenViewModel::Workspace(inst_ws) =
            WorkspaceViewModel::project(&instructor, map).screen
        else {
            panic!("expected instructor workspace");
        };
        assert!(inst_ws.sidebar.is_none());
        assert_eq!(
            inst_ws.toolbar.role_badge,
            Some(RoleBadgeProps {
                label: "INSTRUCTOR",
                tone: crate::core::UiTone::Warning,
            })
        );
        assert!(inst_ws.toolbar.position_label.is_none());
        assert!(inst_ws.toolbar.runway_button.is_none());
        assert!(inst_ws.toolbar.atc_neighbors_button.is_some());
        assert!(inst_ws.toolbar.transfers_button.is_some());
        assert!(inst_ws.toolbar.flight_plan_button.unwrap().open);
        let host = inst_ws.host.expect("host banner");
        assert_eq!(host.summary.as_ref(), "UKBB · 2 aircraft");
        assert_eq!(
            host.student_label.as_ref().map(AsRef::as_ref),
            Some("Student: UKBB_GND (118.050)")
        );
        assert_eq!(host.metar.as_ref().map(AsRef::as_ref), Some(metar));
        let inst_plan = inst_ws
            .flight_plan
            .expect("instructor flight plan overlay")
            .plan
            .expect("instructor selected flight plan");
        assert_eq!(inst_plan.callsign.as_ref(), "DLH999");
        assert_eq!(inst_plan.stand.as_ref(), "---");
    }
}
