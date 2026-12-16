//! Behavioral guard tests for Bug B2–B3 fixes, `Escape` dismissal precedence, and the
//! `(InteractionMode, MouseButton, Ctrl)` interaction matrix.

use atc_client::{
    core::{
        instructor::{
            menu::MenuAction,
            panel::ControlPanelAction,
            pushback::OutsideClickButton,
            vectoring::{AirborneEditField, VectorTrigger},
        },
        lists::TrafficListKind,
        role::{
            AirborneEditor, ClientRole, InstructorRoleState, InteractionMode, StudentInteraction,
            StudentRoleState,
        },
        student::marks::EditableListCell,
        workspace::{
            AtcNeighborsIntent, KeyCommand, ListIntent, PushbackIntent, RouteIntent, RuntimeEvent,
            Transition, UserIntent, VectorIntent, WorkspaceConfig, WorkspaceEffect, WorkspaceState,
        },
    },
    sector,
};
use atc_shared::{
    aircraft::{LabelControlState, LandingOption, MovementMode, PhysicalAircraftState},
    fixtures::base_aircraft,
    ground::GroundState,
    ids::{AircraftId, PositionId, SectorId, SessionHash, SessionId, StudentToken},
    protocol::{JoinStudentResponse, ServerEvent, TrainerCommand},
    role::StudentPositionType,
    session::{ConnectionState, SessionState, SessionStatus, StudentPosition},
};
use gpui::{point, px, size, Bounds, Pixels};
use time::OffsetDateTime;

fn map_bounds() -> Bounds<Pixels> {
    Bounds::new(point(px(0.0), px(0.0)), size(px(1000.0), px(700.0)))
}

fn instructor(workspace: &WorkspaceState) -> &InstructorRoleState {
    match workspace.role() {
        ClientRole::Instructor(role) => role,
        other => panic!("expected instructor role, got {other:?}"),
    }
}

fn student(workspace: &WorkspaceState) -> &StudentInteraction {
    match workspace.role() {
        ClientRole::Student(StudentRoleState::Admitted { interaction, .. }) => interaction,
        other => panic!("expected admitted student role, got {other:?}"),
    }
}

fn is_vectoring(workspace: &WorkspaceState) -> bool {
    matches!(
        instructor(workspace).interaction.mode,
        InteractionMode::VectorHeading { .. }
    )
}

fn is_ctrl_hold_vectoring(workspace: &WorkspaceState) -> bool {
    matches!(
        instructor(workspace).interaction.mode,
        InteractionMode::VectorHeading {
            trigger: VectorTrigger::ControlHold
        }
    )
}

fn press_escape(workspace: &mut WorkspaceState) -> Transition {
    workspace.apply(UserIntent::Key(KeyCommand::Escape, map_bounds()))
}

fn anchor_index(workspace: &WorkspaceState, id: &str) -> usize {
    workspace
        .airport()
        .expect("loaded airport")
        .ground_anchors()
        .expect("airport anchors")
        .iter()
        .position(|a| a.id.as_str() == id)
        .unwrap_or_else(|| panic!("missing anchor {id}"))
}

fn airborne_workspace() -> (WorkspaceState, AircraftId, SectorId) {
    let dir = tempfile::tempdir().unwrap();
    let include = dir.path().join("Include");
    let anchors = dir.path().join("anchors");
    std::fs::create_dir(&include).unwrap();
    std::fs::create_dir(&anchors).unwrap();
    let manifest = dir.path().join("UKBU.isc");
    std::fs::write(
        &manifest,
        "[GEO]\nF;ukbb.geo\n[RUNWAY]\nUKBB;18L;36R;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\n",
    )
    .unwrap();
    std::fs::write(
        include.join("ukbb.geo"),
        "50.320;30.870;50.370;30.920;RUNWAY;\n",
    )
    .unwrap();
    std::fs::write(
        anchors.join("UKBB.toml"),
        concat!(
            "[[anchors]]\n",
            "id = 'PB-1'\n",
            "lat = 50.340\n",
            "lon = 30.890\n",
            "speed_class = 'standard'\n",
            "capabilities = ['TAXI', 'PUSHBACK_FACING_090']\n",
            "[[anchors]]\n",
            "id = 'PB-2'\n",
            "lat = 50.341\n",
            "lon = 30.891\n",
            "speed_class = 'standard'\n",
            "capabilities = ['TAXI', 'PUSHBACK_FACING_090', 'PUSHBACK_FACING_270']\n",
            "[[anchors]]\n",
            "id = 'TWY-A'\n",
            "lat = 50.342\n",
            "lon = 30.892\n",
            "speed_class = 'main'\n",
            "capabilities = ['TAXI']\n",
            "[[anchors]]\n",
            "id = 'RWY-36R-TDZ'\n",
            "lat = 50.326\n",
            "lon = 30.906\n",
            "speed_class = 'main'\n",
            "capabilities = ['TDZ']\n",
            "[[anchors]]\n",
            "id = 'RWY-18L-TDZ'\n",
            "lat = 50.356\n",
            "lon = 30.906\n",
            "speed_class = 'main'\n",
            "capabilities = ['TDZ']\n",
        ),
    )
    .unwrap();
    let loaded = sector::load(&manifest).unwrap();
    let sector_id = loaded.identity.sector_id.clone();

    let mut ac = base_aircraft("ac_air", "AUI101", 50.345, 30.895);
    ac.physical = PhysicalAircraftState {
        altitude_ft: 2_500.0,
        ground_speed_kt: 180.0,
        air_speed_kt: Some(180.0),
        movement_mode: MovementMode::Airborne,
        ground_state: GroundState::Flight,
        ..PhysicalAircraftState::parked_at(50.345, 30.895, 360.0)
    };
    let ac_id = ac.aircraft_id.clone();

    let snapshot = SessionState {
        session_id: SessionId::new("sess_char"),
        name: "Characterization".into(),
        session_hash: SessionHash::new("join-C"),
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
        aircraft: vec![ac],
        active_runway: "36R".into(),
        metar: String::new(),
        transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        server_time: OffsetDateTime::now_utc(),
        revision: 1,
    };

    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    workspace.apply(RuntimeEvent::StartSectorLoad(manifest));
    workspace.apply(RuntimeEvent::SectorLoaded {
        file_name: "UKBU.isc".into(),
        result: Ok(Box::new(loaded)),
    });
    workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));
    workspace.apply(UserIntent::SelectAircraft(Some(ac_id.clone())));
    (workspace, ac_id, sector_id)
}

fn mixed_traffic_workspace() -> (WorkspaceState, AircraftId, AircraftId, AircraftId) {
    let (mut workspace, air_id, sector_id) = airborne_workspace();
    let mut gnd = base_aircraft("ac_gnd", "AUI202", 50.340, 30.890);
    gnd.physical = PhysicalAircraftState {
        movement_mode: MovementMode::Holding,
        ground_state: GroundState::Cleared,
        ..PhysicalAircraftState::parked_at(50.340, 30.890, 90.0)
    };
    let gnd_id = gnd.aircraft_id.clone();

    let mut taxi = base_aircraft("ac_taxi", "AUI303", 50.341, 30.891);
    taxi.physical = PhysicalAircraftState {
        movement_mode: MovementMode::Holding,
        ground_state: GroundState::TaxiOut,
        ..PhysicalAircraftState::parked_at(50.341, 30.891, 90.0)
    };
    let taxi_id = taxi.aircraft_id.clone();

    let mut air = base_aircraft("ac_air", "AUI101", 50.345, 30.895);
    air.physical = PhysicalAircraftState {
        altitude_ft: 2_500.0,
        ground_speed_kt: 180.0,
        air_speed_kt: Some(180.0),
        movement_mode: MovementMode::Airborne,
        ground_state: GroundState::Flight,
        ..PhysicalAircraftState::parked_at(50.345, 30.895, 360.0)
    };

    let snapshot = SessionState {
        session_id: SessionId::new("sess_char"),
        name: "Characterization".into(),
        session_hash: SessionHash::new("join-C"),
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
        aircraft: vec![air, gnd, taxi],
        active_runway: "36R".into(),
        metar: String::new(),
        transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        server_time: OffsetDateTime::now_utc(),
        revision: 2,
    };
    workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));
    workspace.apply(UserIntent::SelectAircraft(Some(air_id.clone())));
    (workspace, air_id, gnd_id, taxi_id)
}

fn joined_student_workspace(label_control: LabelControlState) -> (WorkspaceState, AircraftId) {
    let (mut workspace, ac_id, sector_id) = airborne_workspace();
    workspace.apply(UserIntent::ShowJoinForm);
    workspace.apply(UserIntent::SubmitJoin {
        address_result: Ok("http://127.0.0.1:8080".into()),
        raw_invitation: "join-C".into(),
    });
    workspace.apply(RuntimeEvent::JoinCompleted {
        address: "http://127.0.0.1:8080".into(),
        result: Ok(Box::new(JoinStudentResponse {
            student_token: StudentToken::new("stu_1"),
            session_id: SessionId::new("sess_char"),
            position_id: PositionId::new("pos_1"),
            position_type: StudentPositionType::Twr,
            sector_id: sector_id.clone(),
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
        })),
    });

    let mut ac = base_aircraft(ac_id.as_str(), "AUI101", 50.345, 30.895);
    ac.student.label_control = label_control;
    let snapshot = SessionState {
        session_id: SessionId::new("sess_char"),
        name: "Student Esc".into(),
        session_hash: SessionHash::new("join-C"),
        status: SessionStatus::Running,
        sector_id,
        sector_name: "UKBU".into(),
        airport_icao: Some("UKBB".into()),
        atc_positions: Vec::new(),
        traffic_patterns: Vec::new(),
        vfr_points: Vec::new(),
        emulated_neighbors: Vec::new(),
        student_position: Some(StudentPosition {
            position_id: PositionId::new("pos_1"),
            position_type: StudentPositionType::Twr,
            position_callsign: Some("UKBB_TWR".into()),
            frequency_mhz: Some("118.100".into()),
            occupied: true,
            connection_state: ConnectionState::Connected,
        }),
        trainers: Vec::new(),
        aircraft: vec![ac],
        active_runway: "36R".into(),
        metar: String::new(),
        transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        server_time: OffsetDateTime::now_utc(),
        revision: 1,
    };
    workspace.apply(RuntimeEvent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));
    (workspace, ac_id)
}

#[test]
fn dismissing_airborne_speed_editor_after_invalid_input_clears_inline_hint() {
    // Regression test for Bug B2 (#147):
    // Open airborne speed editor -> submit out-of-range value -> dismiss via `×`.
    // Because `hint` lives inside `AirborneEditor`, dismissing the editor drops the hint too.
    let (mut workspace, _ac_id, _sector_id) = airborne_workspace();

    let open = workspace.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::OpenAirborneEditor(AirborneEditField::Speed),
    ));
    assert!(open
        .effects
        .iter()
        .any(|e| matches!(e, WorkspaceEffect::OpenAirborneInput { .. })));

    let invalid = workspace.apply(UserIntent::SubmitAirborneInput("999".into()));
    assert!(invalid.changed);
    assert!(matches!(
        instructor(&workspace).interaction.airborne_editor,
        Some(AirborneEditor {
            field: AirborneEditField::Speed,
            hint: Some(_),
        })
    ));

    let dismiss = workspace.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::DismissAirborneEditor,
    ));
    assert!(dismiss
        .effects
        .iter()
        .any(|e| matches!(e, WorkspaceEffect::CloseAirborneInput)));
    assert_eq!(instructor(&workspace).interaction.airborne_editor, None);

    // Re-opening starts with no stale hint.
    workspace.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::OpenAirborneEditor(AirborneEditField::Speed),
    ));
    assert_eq!(
        instructor(&workspace).interaction.airborne_editor,
        Some(AirborneEditor {
            field: AirborneEditField::Speed,
            hint: None,
        })
    );
}

#[test]
fn context_menu_vector_heading_closes_open_airborne_editor() {
    // Regression test for Bug B3 (#147):
    // Open airborne speed editor on selected aircraft -> open context menu on the same aircraft ->
    // select `Vector Heading`. Routing all vectoring entry points through `start_vector` closes
    // the inline speed editor and emits `CloseAirborneInput`.
    let (mut workspace, ac_id, _sector_id) = airborne_workspace();

    workspace.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::OpenAirborneEditor(AirborneEditField::Speed),
    ));
    workspace.apply(UserIntent::OpenAircraftMenu {
        aircraft_id: Some(ac_id),
        anchor: point(px(200.0), px(200.0)),
    });
    let vector = workspace.apply(UserIntent::ChooseAircraftMenuAction(
        MenuAction::StartVectorHeading,
    ));
    assert!(vector.changed);
    assert_eq!(
        instructor(&workspace).interaction.mode,
        InteractionMode::VectorHeading {
            trigger: VectorTrigger::Manual,
        }
    );
    assert_eq!(instructor(&workspace).interaction.airborne_editor, None);
    assert!(vector
        .effects
        .iter()
        .any(|e| matches!(e, WorkspaceEffect::CloseAirborneInput)));
}

#[test]
fn instructor_escape_dismissal_precedence_unwinds_stacked_layers_in_order() {
    // Stacked instructor layers:
    // 1) airspace menu -> ATC neighbors -> airborne editor -> selection (and separately vectoring
    //    -> context menu -> selection, since starting vectoring closes any open airborne editor).
    let (mut workspace, ac_id, _sector_id) = airborne_workspace();
    workspace.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::OpenAirborneEditor(AirborneEditField::Speed),
    ));
    workspace.apply(UserIntent::AtcNeighbors(AtcNeighborsIntent::Toggle));
    workspace.apply(UserIntent::ToggleAirspaceMenu);

    assert!(instructor(&workspace).atc_neighbors_open);
    assert_eq!(
        instructor(&workspace)
            .interaction
            .airborne_editor
            .as_ref()
            .map(|editor| editor.field),
        Some(AirborneEditField::Speed)
    );

    // Escape #1: closes airspace menu only.
    let t1 = press_escape(&mut workspace);
    assert!(t1.changed);
    assert!(instructor(&workspace).atc_neighbors_open);
    assert_eq!(
        instructor(&workspace)
            .interaction
            .airborne_editor
            .as_ref()
            .map(|editor| editor.field),
        Some(AirborneEditField::Speed)
    );

    // Escape #2: closes ATC neighbors popover only.
    let t2 = press_escape(&mut workspace);
    assert!(t2
        .effects
        .iter()
        .any(|e| matches!(e, WorkspaceEffect::CloseAtcNeighborsFilter)));
    assert!(!instructor(&workspace).atc_neighbors_open);
    assert_eq!(
        instructor(&workspace)
            .interaction
            .airborne_editor
            .as_ref()
            .map(|editor| editor.field),
        Some(AirborneEditField::Speed)
    );

    // Escape #3: closes airborne editor while preserving selection.
    let t3 = press_escape(&mut workspace);
    assert!(t3
        .effects
        .iter()
        .any(|e| matches!(e, WorkspaceEffect::CloseAirborneInput)));
    assert_eq!(instructor(&workspace).interaction.airborne_editor, None);
    assert_eq!(
        instructor(&workspace).interaction.selected_aircraft,
        Some(ac_id.clone())
    );

    // Vectoring: Escape #4 cancels vectoring while preserving selection.
    workspace.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::ToggleVectorHeading,
    ));
    assert!(is_vectoring(&workspace));
    let t4 = press_escape(&mut workspace);
    assert!(t4.changed);
    assert!(!is_vectoring(&workspace));
    assert_eq!(
        instructor(&workspace).interaction.selected_aircraft,
        Some(ac_id.clone())
    );

    // Open aircraft menu: Escape #5 closes menu while preserving selection; Escape #6 deselects.
    workspace.apply(UserIntent::OpenAircraftMenu {
        aircraft_id: Some(ac_id.clone()),
        anchor: point(px(150.0), px(150.0)),
    });
    assert!(press_escape(&mut workspace).changed);
    assert_eq!(instructor(&workspace).interaction.menu_anchor(), None);
    assert_eq!(
        instructor(&workspace).interaction.selected_aircraft,
        Some(ac_id)
    );

    assert!(press_escape(&mut workspace).changed);
    assert_eq!(instructor(&workspace).interaction.selected_aircraft, None);
}

#[test]
fn instructor_escape_unwinds_pushback_popover_landing_pick_and_route_pick() {
    let (mut workspace, air_id, gnd_id, taxi_id) = mixed_traffic_workspace();

    // Pushback heading popover -> pushback mode -> selection.
    workspace.apply(UserIntent::SelectAircraft(Some(gnd_id.clone())));
    workspace.apply(UserIntent::OpenAircraftMenu {
        aircraft_id: Some(gnd_id.clone()),
        anchor: point(px(100.0), px(100.0)),
    });
    workspace.apply(UserIntent::ChooseAircraftMenuAction(
        MenuAction::Pushback {
            with_startup: false,
        },
    ));
    let pb2 = anchor_index(&workspace, "PB-2");
    workspace.apply(UserIntent::Pushback(PushbackIntent::ClickMap {
        hit_anchor: Some(pb2),
    }));
    assert!(matches!(
        instructor(&workspace).interaction.mode,
        InteractionMode::PickPushback {
            target: Some(_),
            ..
        }
    ));

    // Escape #1 drops only the heading popover, staying in PickPushback.
    assert!(press_escape(&mut workspace).changed);
    assert!(matches!(
        instructor(&workspace).interaction.mode,
        InteractionMode::PickPushback { target: None, .. }
    ));

    // Escape #2 exits PickPushback to Idle, keeping selection.
    assert!(press_escape(&mut workspace).changed);
    assert_eq!(
        instructor(&workspace).interaction.mode,
        InteractionMode::Idle
    );
    assert_eq!(
        instructor(&workspace).interaction.selected_aircraft,
        Some(gnd_id.clone())
    );

    // Route picking -> Escape exits to Idle, keeping selection.
    workspace.apply(UserIntent::SelectAircraft(Some(taxi_id.clone())));
    workspace.apply(UserIntent::Route(RouteIntent::TogglePicking));
    assert_eq!(
        instructor(&workspace).interaction.mode,
        InteractionMode::PickRoute
    );
    assert!(press_escape(&mut workspace).changed);
    assert_eq!(
        instructor(&workspace).interaction.mode,
        InteractionMode::Idle
    );
    assert_eq!(
        instructor(&workspace).interaction.selected_aircraft,
        Some(taxi_id)
    );

    // Landing pick -> Escape exits to Idle, keeping selection.
    workspace.apply(UserIntent::SelectAircraft(Some(air_id.clone())));
    workspace.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::PickLanding(LandingOption::FullStop),
    ));
    assert_eq!(
        instructor(&workspace).interaction.mode,
        InteractionMode::PickLanding {
            option: LandingOption::FullStop
        }
    );
    assert!(press_escape(&mut workspace).changed);
    assert_eq!(
        instructor(&workspace).interaction.mode,
        InteractionMode::Idle
    );
    assert_eq!(
        instructor(&workspace).interaction.selected_aircraft,
        Some(air_id)
    );
}

#[test]
fn student_escape_precedence_and_join_form_dismissal() {
    // 1. JoinForm Escape returns to Instructor role.
    let (mut join_ws, _, _) = airborne_workspace();
    join_ws.apply(UserIntent::ShowJoinForm);
    assert!(matches!(
        join_ws.role(),
        ClientRole::Student(StudentRoleState::JoinForm { .. })
    ));
    assert!(press_escape(&mut join_ws).changed);
    assert!(matches!(join_ws.role(), ClientRole::Instructor(_)));

    // 2. Assumed aircraft: airspace menu -> cell editor -> selection.
    let (mut assumed_ws, ac_id) = joined_student_workspace(LabelControlState::Assumed);
    assumed_ws.apply(UserIntent::SelectAircraft(Some(ac_id.clone())));
    assumed_ws.apply(UserIntent::List(ListIntent::OpenCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: ac_id.clone(),
        cell: EditableListCell::Remarks,
    }));
    assumed_ws.apply(UserIntent::ToggleAirspaceMenu);

    // Escape #1: airspace menu closes first (cell editor stays open).
    assert!(press_escape(&mut assumed_ws).changed);
    assert!(student(&assumed_ws).active_cell_editor.is_some());

    // Escape #2: active cell editor closes (selection stays).
    let close_cell = press_escape(&mut assumed_ws);
    assert!(close_cell
        .effects
        .iter()
        .any(|e| matches!(e, WorkspaceEffect::CloseListCellInput)));
    assert!(student(&assumed_ws).active_cell_editor.is_none());
    assert_eq!(student(&assumed_ws).selected_aircraft, Some(ac_id));

    // 3. Free aircraft: aircraft menu -> runway picker -> selection.
    let (mut menu_ws, menu_id) = joined_student_workspace(LabelControlState::Free);
    menu_ws.apply(UserIntent::SelectAircraft(Some(menu_id.clone())));
    menu_ws.apply(UserIntent::OpenAircraftMenu {
        aircraft_id: Some(menu_id.clone()),
        anchor: point(px(120.0), px(120.0)),
    });
    menu_ws.apply(UserIntent::ToggleRunwayPicker);
    assert!(student(&menu_ws).menu_anchor().is_some());
    assert!(student(&menu_ws).runway_picker_open);

    // Escape #1: aircraft menu closes before runway picker.
    assert!(press_escape(&mut menu_ws).changed);
    assert_eq!(student(&menu_ws).menu_anchor(), None);
    assert!(student(&menu_ws).runway_picker_open);

    // Escape #2: runway picker closes before selection.
    assert!(press_escape(&mut menu_ws).changed);
    assert!(!student(&menu_ws).runway_picker_open);
    assert_eq!(student(&menu_ws).selected_aircraft, Some(menu_id));

    // 4. Free aircraft: runway picker -> edit_hint -> selection (`||` short-circuit).
    let (mut free_ws, free_id) = joined_student_workspace(LabelControlState::Free);
    free_ws.apply(UserIntent::SelectAircraft(Some(free_id.clone())));
    free_ws.apply(UserIntent::List(ListIntent::OpenCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: free_id.clone(),
        cell: EditableListCell::Remarks,
    }));
    free_ws.apply(UserIntent::ToggleRunwayPicker);
    assert!(student(&free_ws).runway_picker_open);
    assert!(student(&free_ws).edit_hint.is_some());

    // Escape #1: runway picker closes.
    assert!(press_escape(&mut free_ws).changed);
    let st = student(&free_ws);
    assert!(!st.runway_picker_open);
    assert!(st.edit_hint.is_some());
    assert_eq!(st.selected_aircraft, Some(free_id.clone()));

    // Escape #2: edit_hint clears before selection (`||` short-circuit).
    assert!(press_escape(&mut free_ws).changed);
    let st = student(&free_ws);
    assert!(st.edit_hint.is_none());
    assert_eq!(st.selected_aircraft, Some(free_id));

    // Escape #3: selection clears.
    assert!(press_escape(&mut free_ws).changed);
    assert_eq!(student(&free_ws).selected_aircraft, None);
}

#[test]
fn pointer_matrix_idle_and_ctrl_hold_vectoring() {
    let (mut ws, air_id, gnd_id, _taxi_id) = mixed_traffic_workspace();
    let map = map_bounds();
    let vector_cursor = point(px(620.0), px(250.0));

    // Idle + Left (Ctrl=false) on empty map clears selection; on aircraft selects it.
    ws.apply(UserIntent::SelectAircraft(None));
    assert_eq!(instructor(&ws).interaction.selected_aircraft, None);

    // Idle + Ctrl=true on ground (non-vectorable) aircraft stays Idle.
    ws.apply(UserIntent::SelectAircraft(Some(gnd_id)));
    let ctrl_gnd = ws.apply(UserIntent::Vector(VectorIntent::ControlKeyChanged {
        pressed: true,
        cursor: Some(vector_cursor),
    }));
    assert!(!ctrl_gnd.changed);
    assert!(!is_vectoring(&ws));

    // Idle + Ctrl=true on airborne aircraft enters ControlHold; Left/Ctrl-Right commits heading.
    ws.apply(UserIntent::SelectAircraft(Some(air_id.clone())));
    let ctrl_air = ws.apply(UserIntent::Vector(VectorIntent::ControlKeyChanged {
        pressed: true,
        cursor: Some(vector_cursor),
    }));
    assert!(ctrl_air.changed);
    assert!(is_ctrl_hold_vectoring(&ws));

    let commit = ws.apply(UserIntent::Vector(VectorIntent::ClickMap {
        cursor: vector_cursor,
        map_bounds: map,
    }));
    assert!(commit.stop_propagation);
    assert!(commit.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendTrainerCommand(cmd) if matches!(**cmd, TrainerCommand::AssignHeading { .. })
    )));
    assert!(!is_vectoring(&ws));

    // Idle + Ctrl=true is blocked while aircraft context menu or airborne editor is open.
    ws.apply(UserIntent::OpenAircraftMenu {
        aircraft_id: Some(air_id),
        anchor: point(px(100.0), px(100.0)),
    });
    assert!(!ws
        .apply(UserIntent::Vector(VectorIntent::ControlKeyChanged {
            pressed: true,
            cursor: Some(vector_cursor),
        }))
        .changed);
    ws.apply(UserIntent::DismissAircraftMenu);

    ws.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::OpenAirborneEditor(AirborneEditField::Altitude),
    ));
    assert!(!ws
        .apply(UserIntent::Vector(VectorIntent::ControlKeyChanged {
            pressed: true,
            cursor: Some(vector_cursor),
        }))
        .changed);
}

#[test]
fn pointer_matrix_vectoring_manual_vs_ctrl_hold() {
    let (mut ws, air_id, _gnd_id, _taxi_id) = mixed_traffic_workspace();
    let vector_cursor = point(px(620.0), px(250.0));

    // Manual vectoring: Ctrl release does NOT cancel; Right-click (Ctrl=false) cancels without menu.
    ws.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::ToggleVectorHeading,
    ));
    assert!(is_vectoring(&ws) && !is_ctrl_hold_vectoring(&ws));
    assert!(!ws
        .apply(UserIntent::Vector(VectorIntent::ControlKeyChanged {
            pressed: false,
            cursor: Some(vector_cursor),
        }))
        .changed);
    assert!(is_vectoring(&ws));

    let right_cancel = ws.apply(UserIntent::OpenAircraftMenu {
        aircraft_id: Some(air_id),
        anchor: point(px(200.0), px(200.0)),
    });
    assert!(right_cancel.changed);
    assert!(!is_vectoring(&ws));
    assert_eq!(instructor(&ws).interaction.menu_anchor(), None);

    // ControlHold vectoring: Ctrl release cancels back to Idle.
    ws.apply(UserIntent::Vector(VectorIntent::ControlKeyChanged {
        pressed: true,
        cursor: Some(vector_cursor),
    }));
    assert!(is_ctrl_hold_vectoring(&ws));
    let release = ws.apply(UserIntent::Vector(VectorIntent::ControlKeyChanged {
        pressed: false,
        cursor: Some(vector_cursor),
    }));
    assert!(release.changed);
    assert!(!is_vectoring(&ws));
}

#[test]
fn pointer_matrix_pushback_and_popover_outside_clicks() {
    let (mut ws, _air_id, gnd_id, _taxi_id) = mixed_traffic_workspace();
    let vector_cursor = point(px(620.0), px(250.0));
    let pb1 = anchor_index(&ws, "PB-1");
    let pb2 = anchor_index(&ws, "PB-2");

    ws.apply(UserIntent::SelectAircraft(Some(gnd_id.clone())));
    let enter_pushback = |ws: &mut WorkspaceState, with_startup| {
        ws.apply(UserIntent::OpenAircraftMenu {
            aircraft_id: Some(gnd_id.clone()),
            anchor: point(px(100.0), px(100.0)),
        });
        ws.apply(UserIntent::ChooseAircraftMenuAction(
            MenuAction::Pushback { with_startup },
        ));
    };

    // Ctrl-hold ignored while picking pushback; single-heading anchor dispatches immediately.
    enter_pushback(&mut ws, false);
    assert!(!ws
        .apply(UserIntent::Vector(VectorIntent::ControlKeyChanged {
            pressed: true,
            cursor: Some(vector_cursor),
        }))
        .changed);
    let single = ws.apply(UserIntent::Pushback(PushbackIntent::ClickMap {
        hit_anchor: Some(pb1),
    }));
    assert!(single.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendTrainerCommand(cmd) if matches!(**cmd, TrainerCommand::StartPushback { .. })
    )));
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::Idle);

    // Multi-heading anchor opens popover -> outside-click (Right, Left-switch, Left-empty, outside-map).
    enter_pushback(&mut ws, true);
    ws.apply(UserIntent::Pushback(PushbackIntent::ClickMap {
        hit_anchor: Some(pb2),
    }));
    let right_popover = ws.apply(UserIntent::Pushback(PushbackIntent::OutsideClick {
        in_map: true,
        button: OutsideClickButton::Right,
        hit_pushback_anchor: None,
    }));
    assert!(!right_popover.changed && !right_popover.stop_propagation);

    let switch_anchor = ws.apply(UserIntent::Pushback(PushbackIntent::OutsideClick {
        in_map: true,
        button: OutsideClickButton::Left,
        hit_pushback_anchor: Some(pb1),
    }));
    assert!(switch_anchor.changed && !switch_anchor.stop_propagation);

    ws.apply(UserIntent::Pushback(PushbackIntent::ClickMap {
        hit_anchor: Some(pb2),
    }));
    let empty_map = ws.apply(UserIntent::Pushback(PushbackIntent::OutsideClick {
        in_map: true,
        button: OutsideClickButton::Left,
        hit_pushback_anchor: None,
    }));
    assert!(empty_map.changed && empty_map.stop_propagation);

    ws.apply(UserIntent::Pushback(PushbackIntent::ClickMap {
        hit_anchor: Some(pb2),
    }));
    let outside_map = ws.apply(UserIntent::Pushback(PushbackIntent::OutsideClick {
        in_map: false,
        button: OutsideClickButton::Left,
        hit_pushback_anchor: None,
    }));
    assert!(outside_map.changed && !outside_map.stop_propagation);
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::Idle);

    // Miss cancels pushback; Right-click on aircraft cancels pushback and opens context menu.
    enter_pushback(&mut ws, false);
    ws.apply(UserIntent::Pushback(PushbackIntent::ClickMap { hit_anchor: None }));
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::Idle);

    enter_pushback(&mut ws, false);
    ws.apply(UserIntent::OpenAircraftMenu {
        aircraft_id: Some(gnd_id),
        anchor: point(px(120.0), px(120.0)),
    });
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::Idle);
    assert!(instructor(&ws).interaction.menu_anchor().is_some());
}

#[test]
fn pointer_matrix_landing_pick_and_route_pick() {
    let (mut ws, air_id, _gnd_id, taxi_id) = mixed_traffic_workspace();
    let vector_cursor = point(px(620.0), px(250.0));
    let tdz = anchor_index(&ws, "RWY-36R-TDZ");
    let twy = anchor_index(&ws, "TWY-A");

    // PickLanding: Ctrl ignored, hit TDZ dispatches Land + Idle, miss cancels, Right opens menu.
    ws.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::PickLanding(LandingOption::FullStop),
    ));
    assert!(!ws
        .apply(UserIntent::Vector(VectorIntent::ControlKeyChanged {
            pressed: true,
            cursor: Some(vector_cursor),
        }))
        .changed);
    let land = ws.apply(UserIntent::ClickLandingMap {
        hit_tdz_anchor: Some(tdz),
    });
    assert!(land.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendTrainerCommand(cmd) if matches!(**cmd, TrainerCommand::Land { .. })
    )));
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::Idle);

    ws.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::PickLanding(LandingOption::TouchAndGo),
    ));
    ws.apply(UserIntent::ClickLandingMap {
        hit_tdz_anchor: None,
    });
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::Idle);

    ws.apply(UserIntent::ControlPanelAction(
        ControlPanelAction::PickLanding(LandingOption::FullStop),
    ));
    ws.apply(UserIntent::OpenAircraftMenu {
        aircraft_id: Some(air_id.clone()),
        anchor: point(px(150.0), px(150.0)),
    });
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::Idle);
    assert!(instructor(&ws).interaction.menu_anchor().is_some());

    // PickRoute: Ctrl ignored, taxi click appends route (stays PickRoute), empty Left/Right stay PickRoute,
    // clicking another aircraft switches selection and resets to Idle.
    ws.apply(UserIntent::SelectAircraft(Some(taxi_id)));
    ws.apply(UserIntent::Route(RouteIntent::TogglePicking));
    assert!(!ws
        .apply(UserIntent::Vector(VectorIntent::ControlKeyChanged {
            pressed: true,
            cursor: Some(vector_cursor),
        }))
        .changed);

    let route_step = ws.apply(UserIntent::Route(RouteIntent::ClickMap {
        hit_taxi_anchor: Some(twy),
        hit_aircraft: None,
    }));
    assert!(route_step.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendTrainerCommand(cmd) if matches!(**cmd, TrainerCommand::SetGroundRoute { .. })
    )));
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::PickRoute);

    let empty_left = ws.apply(UserIntent::Route(RouteIntent::ClickMap {
        hit_taxi_anchor: None,
        hit_aircraft: None,
    }));
    assert!(!empty_left.changed && empty_left.effects.is_empty());
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::PickRoute);

    let empty_right = ws.apply(UserIntent::OpenAircraftMenu {
        aircraft_id: None,
        anchor: point(px(50.0), px(50.0)),
    });
    assert!(!empty_right.changed);
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::PickRoute);

    let switch_ac = ws.apply(UserIntent::Route(RouteIntent::ClickMap {
        hit_taxi_anchor: None,
        hit_aircraft: Some(air_id.clone()),
    }));
    assert!(switch_ac.changed);
    assert_eq!(
        instructor(&ws).interaction.selected_aircraft,
        Some(air_id)
    );
    assert_eq!(instructor(&ws).interaction.mode, InteractionMode::Idle);
}
