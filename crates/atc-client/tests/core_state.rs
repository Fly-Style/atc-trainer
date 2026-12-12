use atc_client::{
    core::{
        context_menu::MenuAction,
        control_panel::ControlPanelAction,
        lists::{EditableListCell, ListFilter, TrafficListKind, ASSUME_TO_EDIT_HINT},
        role::{ClientRole, HostingState, InteractionMode, PendingOp, StudentRoleState},
        runways::RunwayUse,
        session::StreamState,
        student_menu::StudentMenuAction,
        transfers::TransferHudAction,
        workspace::{
            FileKind, HostStartedPayload, KeyCommand, Transition, WorkspaceConfig, WorkspaceEffect,
            WorkspaceIntent, WorkspaceState,
        },
        ws_base_from_http, CachedSession,
    },
    sector::{self, Sector},
};
use atc_shared::{
    aircraft::{
        AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LabelControlState, MovementMode,
        PhysicalAircraftState, SquawkMode, StudentAircraftState, StudentStatus,
        WakeTurbulenceCategory,
    },
    ground::GroundState,
    ids::{AircraftId, AtcCallsign, ConnectionId, PositionId, SectorId, SessionHash, SessionId, StudentToken},
    protocol::{
        AircraftEventPayload, AircraftRemovedPayload, CommandRejectedPayload, HelloPayload,
        JoinStudentResponse, ServerEvent, SessionUpdatedPayload, StudentCommand, TrainerCommand,
        WsEnvelope,
    },
    role::{Role, StudentPositionType},
    scenario::ResolvedScenario,
    session::{SessionState, SessionStatus},
};
use gpui::{point, px, Bounds};
use time::OffsetDateTime;

fn empty_snapshot() -> SessionState {
    SessionState {
        session_id: SessionId::new("sess_abc"),
        name: "test".into(),
        session_hash: SessionHash::new("join-X"),
        status: SessionStatus::Draft,
        sector_id: SectorId::new("airport_01"),
        sector_name: "Training Airport".into(),
        airport_icao: None,
        atc_positions: Vec::new(),
        traffic_patterns: Vec::new(),
        vfr_points: Vec::new(),
        emulated_neighbors: Vec::new(),
        student_position: None,
        trainers: vec![],
        aircraft: vec![],
        active_runway: "36".into(),
        metar: String::new(),
        transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        server_time: OffsetDateTime::now_utc(),
        revision: 1,
    }
}

fn sample_aircraft(id: &str, lon: f64, lat: f64) -> AircraftState {
    AircraftState {
        aircraft_id: AircraftId::new(id),
        origin: AircraftOrigin::Manual,
        callsign: id.into(),
        aircraft_type: "A320".into(),
        wake_turbulence: WakeTurbulenceCategory::Medium,
        flight_plan: FlightPlan {
            flight_rules: FlightRuleType::Ifr,
            departure_airfield: "EVRA".into(),
            destination_airfield: "EETN".into(),
            alternate_airfield: None,
            cruise_altitude_ft: None,
            route: String::new(),
            remarks: String::new(),
        },
        physical: PhysicalAircraftState {
            lat_deg: lat,
            lon_deg: lon,
            heading_deg: 90.0,
            movement_mode: MovementMode::Taxiing,
            squawk_mode: SquawkMode::Standby,
            squawk_code: None,
            stand_label: None,
            ground_state: GroundState::New,
            active_ground_route: Vec::new(),
            draft_ground_route: Vec::new(),
            active_pushback: None,
            active_ground_leg_speed_kt: None,
            auto_stopped_for_occupancy: false,
            runway_clearance: None,
            traffic_pattern: None,
            airborne_targets: None,
            ground_speed_kt: 0.0,
            air_speed_kt: None,
            vertical_speed_fpm: 0.0,
            altitude_ft: 0.0,
        },
        student: StudentAircraftState {
            status: StudentStatus::TaxiOut,
            assigned_runway: Some("36".into()),
            ..StudentAircraftState::default()
        },
        draft_path: None,
        active_path: None,
        revision: 1,
    }
}

#[test]
fn reducer_applies_session_state_snapshot() {
    let mut session = CachedSession::from_snapshot(empty_snapshot());
    let mut snap = empty_snapshot();
    snap.revision = 7;
    snap.active_runway = "18".into();
    snap.airport_icao = Some("UMMS".into());
    let changed = session.apply_event(&ServerEvent::SessionState(Box::new(snap)));
    assert!(changed);
    assert_eq!(session.state.revision, 7);
    assert_eq!(session.state.active_runway, "18");
    assert_eq!(session.state.airport_icao.as_deref(), Some("UMMS"));
}

#[test]
fn reducer_applies_session_updated_partial() {
    let mut session = CachedSession::from_snapshot(empty_snapshot());
    let changed = session.apply_event(&ServerEvent::SessionUpdated(Box::new(
        SessionUpdatedPayload {
            status: Some(SessionStatus::Running),
            active_runway: Some("18".into()),
            student_position: Some(atc_shared::session::StudentPosition {
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Del,
                position_callsign: Some("UKBB_DEL".into()),
                frequency_mhz: Some("130.275".into()),
                occupied: true,
                connection_state: atc_shared::session::ConnectionState::Connected,
            }),
            emulated_neighbors: Some(vec!["UKBB_GND".into(), "UKBB_1_TWR".into()]),
            revision: 12,
        },
    )));
    assert!(changed);
    assert_eq!(session.state.status, SessionStatus::Running);
    assert_eq!(session.state.active_runway, "18");
    assert_eq!(
        session
            .state
            .student_position
            .as_ref()
            .and_then(|p| p.position_callsign.as_ref())
            .map(AtcCallsign::as_str),
        Some("UKBB_DEL")
    );
    assert_eq!(
        session.state.emulated_neighbors,
        [AtcCallsign::new("UKBB_GND"), AtcCallsign::new("UKBB_1_TWR")]
    );
    assert_eq!(session.state.revision, 12);

    // Clearing emulated_neighbors leaves student_position untouched when student_position is None.
    session.apply_event(&ServerEvent::SessionUpdated(Box::new(
        SessionUpdatedPayload {
            status: None,
            active_runway: None,
            student_position: None,
            emulated_neighbors: Some(Vec::new()),
            revision: 13,
        },
    )));
    assert_eq!(
        session
            .state
            .student_position
            .as_ref()
            .and_then(|p| p.position_callsign.as_ref())
            .map(AtcCallsign::as_str),
        Some("UKBB_DEL")
    );
    assert!(session.state.emulated_neighbors.is_empty());
    assert_eq!(session.state.revision, 13);
}

#[test]
fn reducer_handles_aircraft_lifecycle() {
    let mut session = CachedSession::from_snapshot(empty_snapshot());
    session.apply_event(&ServerEvent::AircraftCreated(Box::new(
        AircraftEventPayload {
            aircraft: sample_aircraft("ac1", 1.0, 2.0),
        },
    )));
    assert_eq!(session.state.aircraft.len(), 1);

    let mut updated = sample_aircraft("ac1", 5.0, 6.0);
    updated.revision = 2;
    session.apply_event(&ServerEvent::AircraftUpdated(Box::new(
        AircraftEventPayload { aircraft: updated },
    )));
    assert_eq!(session.state.aircraft[0].physical.lon_deg, 5.0);
    assert_eq!(session.state.aircraft[0].revision, 2);

    session.apply_event(&ServerEvent::AircraftRemoved(AircraftRemovedPayload {
        aircraft_id: AircraftId::new("ac1"),
        revision: 3,
    }));
    assert_eq!(session.state.aircraft, [] as [atc_shared::AircraftState; 0]);
    assert_eq!(session.state.revision, 3);
}

#[test]
fn reducer_ignores_hello_and_notices() {
    let mut session = CachedSession::from_snapshot(empty_snapshot());
    let r1 = session.state.revision;
    let changed = session.apply_event(&ServerEvent::Hello(HelloPayload {
        connection_id: ConnectionId::new("c1"),
        role: Role::Trainer,
    }));
    assert!(!changed);
    assert_eq!(session.state.revision, r1);
}

#[test]
fn decode_envelope_round_trips_session_updated() {
    let env = WsEnvelope {
        type_: "session_updated".into(),
        message_id: "m1".into(),
        session_id: SessionId::new("sess_x"),
        sent_at: OffsetDateTime::now_utc(),
        payload: ServerEvent::SessionUpdated(Box::new(SessionUpdatedPayload {
            status: Some(SessionStatus::Running),
            active_runway: Some("18".into()),
            student_position: None,
            emulated_neighbors: None,
            revision: 5,
        })),
    };
    let json = serde_json::to_string(&env).unwrap();
    let ev = atc_client::transport::ws::decode_envelope(&json).unwrap();
    match ev {
        ServerEvent::SessionUpdated(p) => {
            assert_eq!(p.revision, 5);
            assert_eq!(p.active_runway.as_deref(), Some("18"));
        }
        other => panic!("expected SessionUpdated, got {other:?}"),
    }
}

#[test]
fn ws_base_from_http_converts_http_and_https_schemes() {
    assert_eq!(
        ws_base_from_http("http://127.0.0.1:8080"),
        Ok("ws://127.0.0.1:8080".into())
    );
    assert_eq!(
        ws_base_from_http("https://atc.example.com"),
        Ok("wss://atc.example.com".into())
    );
    assert_eq!(
        ws_base_from_http("  HTTP://127.0.0.1:8080/  "),
        Ok("ws://127.0.0.1:8080".into())
    );
    assert_eq!(
        ws_base_from_http("HTTPS://atc.example.com/sub/"),
        Ok("wss://atc.example.com/sub".into())
    );
    assert!(ws_base_from_http("ftp://127.0.0.1:8080").is_err());
    assert!(ws_base_from_http("127.0.0.1:8080").is_err());
    assert!(ws_base_from_http("http://").is_err());
    assert!(ws_base_from_http("https:///").is_err());
}

fn sector_with_anchors(invalid: bool) -> Sector {
    let dir = tempfile::tempdir().unwrap();
    let include = dir.path().join("Include");
    let anchors = dir.path().join("anchors");
    std::fs::create_dir(&include).unwrap();
    std::fs::create_dir(&anchors).unwrap();
    let manifest = dir.path().join("test.isc");
    std::fs::write(&manifest, "[GEO]\nF;aaaa.geo\nF;bbbb.geo\n").unwrap();
    for icao in ["aaaa", "bbbb"] {
        std::fs::write(
            include.join(format!("{icao}.geo")),
            "0;0;0.01;0.01;RUNWAY;\n",
        )
        .unwrap();
    }
    let catalog = if invalid {
        "invalid"
    } else {
        "[[anchors]]\nid = 'PB-B'\nlat = 0.005\nlon = 0.005\nspeed_class = 'standard'\ncapabilities = ['TAXI', 'PUSHBACK_FACING_090', 'PUSHBACK_FACING_270']\n"
    };
    std::fs::write(anchors.join("BBBB.toml"), catalog).unwrap();
    sector::load(&manifest).unwrap()
}

fn open_sector(workspace: &mut WorkspaceState, sector: Sector) -> Transition {
    assert!(matches!(
        workspace
            .apply(WorkspaceIntent::StartSectorLoad("test.isc".into()))
            .effects
            .as_slice(),
        [WorkspaceEffect::LoadSector { .. }]
    ));
    workspace.apply(WorkspaceIntent::SectorLoaded {
        file_name: "test.isc".into(),
        result: Ok(Box::new(sector)),
    })
}

fn load_scenario(workspace: &mut WorkspaceState) -> Transition {
    workspace.apply(WorkspaceIntent::LoadScenarioRequested);
    workspace.apply(WorkspaceIntent::FilePickerFinished {
        kind: FileKind::Scenario,
        result: Ok(Some("test.toml".into())),
    });
    let mut aircraft = sample_aircraft("ac1", 0.0, 0.0);
    aircraft.physical.ground_state = GroundState::Cleared;
    workspace.apply(WorkspaceIntent::ScenarioLoaded(Ok((
        1,
        Box::new(ResolvedScenario {
            scenario_id: "test".into(),
            name: "Exercise".into(),
            sector: "test".into(),
            airport_icao: "BBBB".into(),
            student_position_type: StudentPositionType::Gnd,
            initial_active_runway: "18".into(),
            metar: String::new(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            aircraft: vec![aircraft],
        }),
    ))))
}

#[test]
fn hosting_uses_the_scenario_airport_and_rejects_a_broken_anchor_catalog() {
    for invalid in [false, true] {
        let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
        open_sector(&mut workspace, sector_with_anchors(invalid));
        load_scenario(&mut workspace);
        workspace.apply(WorkspaceIntent::SelectAirport(0));
        let transition = workspace.apply(WorkspaceIntent::HostSessionRequested);
        if invalid {
            assert!(transition.effects.is_empty());
            assert!(workspace
                .error()
                .map(AsRef::as_ref)
                .unwrap()
                .starts_with("Could not load the session anchor catalog."));
            assert!(workspace.can_open());
        } else {
            let [WorkspaceEffect::StartHost(start)] = transition.effects.as_slice() else {
                panic!("expected hosting to start");
            };
            assert_eq!(start.catalog.anchors.len(), 1);
            assert!(!start.catalog.atc_positions.is_empty());
            assert!(!workspace.can_open());
        }
    }
}

#[test]
fn startup_auto_host_waits_for_the_sector() {
    const SESSION_LOG_DIR: &str = "/tmp/atc-session-logs";
    let mut workspace = WorkspaceState::new(WorkspaceConfig {
        auto_host: true,
        session_log_dir: Some(std::path::PathBuf::from(SESSION_LOG_DIR)),
        ..Default::default()
    });
    assert!(workspace
        .apply(WorkspaceIntent::HostSessionRequested)
        .effects
        .is_empty());
    let transition = open_sector(&mut workspace, sector_with_anchors(false));
    let start_host = transition
        .effects
        .iter()
        .find_map(|effect| match effect {
            WorkspaceEffect::StartHost(start) => Some(start),
            _ => None,
        })
        .expect("expected StartHost effect");
    assert_eq!(
        start_host.session_log_dir.as_deref(),
        Some(std::path::Path::new(SESSION_LOG_DIR))
    );
    assert!(
        matches!(workspace.role(), ClientRole::Instructor(instructor) if matches!(instructor.hosting, HostingState::Starting))
    );
}

#[test]
fn admitted_student_can_replace_mismatched_sector_and_never_emit_trainer_actions() {
    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    assert!(workspace.can_open());
    assert!(workspace
        .apply(WorkspaceIntent::Key(KeyCommand::Enter, Bounds::default()))
        .effects
        .is_empty());
    workspace.apply(WorkspaceIntent::ShowJoinForm);
    assert!(!workspace.can_open());
    assert!(matches!(
        workspace
            .apply(WorkspaceIntent::Key(KeyCommand::Enter, Bounds::default()))
            .effects
            .as_slice(),
        [WorkspaceEffect::SubmitJoinForm]
    ));
    let invalid = workspace.apply(WorkspaceIntent::SubmitJoin {
        address_result: Err("invalid"),
        raw_invitation: "invite".into(),
    });
    assert!(invalid.effects.is_empty());
    assert_eq!(workspace.error().map(AsRef::as_ref), Some("invalid"));
    let join = workspace.apply(WorkspaceIntent::SubmitJoin {
        address_result: Ok("http://localhost:3000".into()),
        raw_invitation: " invite ".into(),
    });
    assert!(
        matches!(join.effects.as_slice(), [WorkspaceEffect::JoinStudent { invitation, .. }] if invitation == "invite")
    );
    workspace.apply(WorkspaceIntent::Key(KeyCommand::Escape, Bounds::default()));
    assert_eq!(workspace.pending_op(), Some(PendingOp::JoiningSession));
    let sector = sector_with_anchors(false);
    let transition = workspace.apply(WorkspaceIntent::JoinCompleted {
        address: "http://localhost:3000".into(),
        result: Ok(Box::new(JoinStudentResponse {
            student_token: StudentToken::new("token"),
            session_id: SessionId::new("session"),
            position_id: PositionId::new("position"),
            position_type: StudentPositionType::Gnd,
            sector_id: sector.identity.sector_id.clone(),
            sector_name: sector.identity.name.clone(),
            airport_icao: Some("BBBB".into()),
        })),
    });
    assert!(matches!(
        workspace.role(),
        ClientRole::Student(StudentRoleState::Admitted { .. })
    ));
    assert!(transition
        .effects
        .iter()
        .all(|effect| !matches!(effect, WorkspaceEffect::ConnectWebSocket(_))));
    assert!(workspace.can_open());
    assert!(workspace.joined_student().is_none());

    let transition = open_sector(&mut workspace, sector);
    assert!(transition.effects.iter().any(|effect| matches!(effect, WorkspaceEffect::ConnectWebSocket(connect) if connect.token == "token")));
    assert_eq!(workspace.stream(), StreamState::Connecting);
    assert!(!workspace.can_open());
    assert!(workspace.joined_student().is_some());
    for intent in [
        WorkspaceIntent::SelectAircraft(Some(AircraftId::new("ac1"))),
        WorkspaceIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac1")),
            anchor: point(px(0.), px(0.)),
        },
        WorkspaceIntent::ChooseAircraftMenuAction(MenuAction::ApproveStartup),
        WorkspaceIntent::ClickPushbackMap {
            hit_anchor: Some(0),
        },
        WorkspaceIntent::ChoosePushbackHeading {
            target_index: 0,
            heading: 90,
        },
        WorkspaceIntent::ToggleRoutePicking,
        WorkspaceIntent::ClickRouteMap {
            hit_taxi_anchor: Some(0),
            hit_aircraft: None,
        },
        WorkspaceIntent::UndoRouteAnchor,
        WorkspaceIntent::ClearRoute,
        WorkspaceIntent::HostSessionRequested,
    ] {
        let transition = workspace.apply(intent);
        assert!(!transition.changed);
        assert!(transition.effects.is_empty());
    }
}

#[test]
fn escape_dismisses_heading_then_mode_then_selection() {
    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut workspace, sector_with_anchors(false));
    load_scenario(&mut workspace);
    let id = AircraftId::new("ac1");
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(id.clone()),
        anchor: point(px(0.), px(0.)),
    });
    workspace.apply(WorkspaceIntent::ChooseAircraftMenuAction(
        MenuAction::Pushback {
            with_startup: false,
        },
    ));
    workspace.apply(WorkspaceIntent::ClickPushbackMap {
        hit_anchor: Some(0),
    });
    let interaction = |workspace: &WorkspaceState| {
        let ClientRole::Instructor(instructor) = workspace.role() else {
            panic!("expected instructor");
        };
        (
            instructor.interaction.mode.clone(),
            instructor.interaction.selected_aircraft.clone(),
        )
    };
    assert!(matches!(
        interaction(&workspace).0,
        InteractionMode::PickPushback {
            target: Some(_),
            ..
        }
    ));
    let escape = || WorkspaceIntent::Key(KeyCommand::Escape, Bounds::default());
    assert!(workspace.apply(escape()).changed);
    assert!(matches!(
        interaction(&workspace).0,
        InteractionMode::PickPushback { target: None, .. }
    ));
    assert!(workspace.apply(escape()).changed);
    assert_eq!(interaction(&workspace), (InteractionMode::Idle, Some(id)));
    assert!(workspace.apply(escape()).changed);
    assert_eq!(interaction(&workspace), (InteractionMode::Idle, None));
}

#[test]
fn workspace_handles_session_snapshots_and_command_rejections() {
    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    let rejection = ServerEvent::CommandRejected(CommandRejectedPayload {
        correlation_id: "cli_1".into(),
        code: "invalid_ground_state".into(),
        message: "Clearance is required before pushback.".into(),
    });
    assert!(
        workspace
            .apply(WorkspaceIntent::ServerEventReceived(Box::new(rejection)))
            .changed
    );
    assert_eq!(
        workspace.error().map(AsRef::as_ref),
        Some("Command rejected: Clearance is required before pushback.")
    );
    open_sector(&mut workspace, sector_with_anchors(false));

    let mut snapshot = empty_snapshot();
    snapshot.airport_icao = Some("BBBB".into());
    snapshot.aircraft.push(sample_aircraft("ac1", 0.0, 0.0));
    let transition = workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot.clone())),
    )));
    assert!(transition
        .effects
        .iter()
        .any(|effect| matches!(effect, WorkspaceEffect::ScrollAirportIntoView(1))));
    workspace.apply(WorkspaceIntent::SelectAircraft(Some(AircraftId::new(
        "ac1",
    ))));
    snapshot.aircraft.clear();
    snapshot.airport_icao = Some("MISSING".into());
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));
    assert!(workspace
        .error()
        .map(AsRef::as_ref)
        .unwrap()
        .contains("Session requires airport MISSING"));
    let ClientRole::Instructor(instructor) = workspace.role() else {
        panic!("expected instructor");
    };
    assert!(instructor.interaction.selected_aircraft.is_none());
}

#[test]
fn menu_refuses_a_stale_row_and_dispatches_a_current_command() {
    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    let mut snapshot = empty_snapshot();
    let mut entry = sample_aircraft("ac1", 0.0, 0.0);
    entry.physical.ground_state = GroundState::New;
    let open = || WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac1")),
        anchor: point(px(0.), px(0.)),
    };
    snapshot.aircraft.push(entry.clone());
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));
    let clearance = || WorkspaceIntent::ChooseAircraftMenuAction(MenuAction::ClearanceReceived);
    assert!(!workspace.apply(clearance()).changed);
    workspace.apply(open());
    assert!(matches!(
        workspace.apply(clearance()).effects.as_slice(),
        [WorkspaceEffect::SendTrainerCommand(command)]
            if matches!(
                command.as_ref(),
                TrainerCommand::MarkClearanceReceived { aircraft_id } if aircraft_id.as_str() == "ac1"
            )
    ));
    workspace.apply(open());
    entry.physical.ground_state = GroundState::Cleared;
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::AircraftUpdated(Box::new(AircraftEventPayload { aircraft: entry })),
    )));
    let stale = workspace.apply(clearance());
    assert!(stale.changed);
    assert!(stale.effects.is_empty());
}

#[test]
fn route_picking_workflow_handles_live_edits_escape_and_state_transitions() {
    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut workspace, sector_with_anchors(false));

    let mut ac1 = sample_aircraft("ac1", 0.0, 0.0);
    ac1.physical.ground_state = GroundState::Startup;
    ac1.physical.movement_mode = MovementMode::Holding;
    let mut ac2 = sample_aircraft("ac2", 0.001, 0.001);
    ac2.physical.ground_state = GroundState::Cleared;
    let mut snapshot = empty_snapshot();
    snapshot.airport_icao = Some("BBBB".into());
    snapshot.aircraft = vec![ac1.clone(), ac2];
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));

    let interaction = |workspace: &WorkspaceState| {
        let ClientRole::Instructor(instructor) = workspace.role() else {
            panic!("expected instructor");
        };
        (
            instructor.interaction.mode.clone(),
            instructor.interaction.selected_aircraft.clone(),
        )
    };

    // Select ac1 and toggle PickRoute via Route Box [+ Pick].
    workspace.apply(WorkspaceIntent::SelectAircraft(Some(AircraftId::new("ac1"))));
    assert!(workspace.apply(WorkspaceIntent::ToggleRoutePicking).changed);
    assert_eq!(
        interaction(&workspace),
        (InteractionMode::PickRoute, Some(AircraftId::new("ac1")))
    );

    // Click taxi anchor 0 -> emits SetGroundRoute(["PB-B"]).
    let appended = workspace.apply(WorkspaceIntent::ClickRouteMap {
        hit_taxi_anchor: Some(0),
        hit_aircraft: None,
    });
    assert!(matches!(
        appended.effects.as_slice(),
        [WorkspaceEffect::SendTrainerCommand(command)]
            if matches!(
                command.as_ref(),
                TrainerCommand::SetGroundRoute { aircraft_id, anchor_ids }
                    if aircraft_id.as_str() == "ac1"
                        && anchor_ids.len() == 1
                        && anchor_ids[0].as_str() == "PB-B"
            )
    ));

    // Clicking empty space or non-taxi anchor while picking route is ignored cleanly.
    let miss = workspace.apply(WorkspaceIntent::ClickRouteMap {
        hit_taxi_anchor: None,
        hit_aircraft: None,
    });
    assert!(!miss.changed && miss.effects.is_empty());
    assert_eq!(interaction(&workspace).0, InteractionMode::PickRoute);

    // Server updates ac1 into TaxiOut with a 2-anchor active route; Undo drops the second anchor
    // and immediate Clear (before server echo) empties the remaining pending route.
    ac1.physical.ground_state = GroundState::TaxiOut;
    ac1.physical.movement_mode = MovementMode::Taxiing;
    ac1.physical.active_ground_route.push("PB-B".into());
    ac1.physical.active_ground_route.push("HOLD-A".into());
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::AircraftUpdated(Box::new(AircraftEventPayload {
            aircraft: ac1.clone(),
        })),
    )));
    assert_eq!(interaction(&workspace).0, InteractionMode::PickRoute);
    assert!(matches!(
        workspace.apply(WorkspaceIntent::UndoRouteAnchor).effects.as_slice(),
        [WorkspaceEffect::SendTrainerCommand(command)]
            if matches!(
                command.as_ref(),
                TrainerCommand::SetGroundRoute { anchor_ids, .. }
                    if anchor_ids.len() == 1 && anchor_ids[0].as_str() == "PB-B"
            )
    ));
    assert!(matches!(
        workspace.apply(WorkspaceIntent::ClearRoute).effects.as_slice(),
        [WorkspaceEffect::SendTrainerCommand(command)]
            if matches!(command.as_ref(), TrainerCommand::SetGroundRoute { anchor_ids, .. } if anchor_ids.is_empty())
    ));

    // Transitioning out of an editable state exits PickRoute automatically.
    ac1.physical.ground_state = GroundState::DepReady;
    ac1.physical.movement_mode = MovementMode::Holding;
    ac1.physical.active_ground_route.clear();
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::AircraftUpdated(Box::new(AircraftEventPayload {
            aircraft: ac1.clone(),
        })),
    )));
    assert_eq!(
        interaction(&workspace),
        (InteractionMode::Idle, Some(AircraftId::new("ac1")))
    );

    // Re-enter Startup + PickRoute; Esc exits PickRoute first, then deselects on second Esc.
    ac1.physical.ground_state = GroundState::Startup;
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::AircraftUpdated(Box::new(AircraftEventPayload { aircraft: ac1 })),
    )));
    assert!(workspace.apply(WorkspaceIntent::ToggleRoutePicking).changed);
    assert_eq!(interaction(&workspace).0, InteractionMode::PickRoute);
    let escape = || WorkspaceIntent::Key(KeyCommand::Escape, Bounds::default());
    assert!(workspace.apply(escape()).changed);
    assert_eq!(
        interaction(&workspace),
        (InteractionMode::Idle, Some(AircraftId::new("ac1")))
    );
    assert!(workspace.apply(escape()).changed);
    assert_eq!(interaction(&workspace), (InteractionMode::Idle, None));

    // Clicking another aircraft while in PickRoute selects it and exits PickRoute cleanly.
    workspace.apply(WorkspaceIntent::SelectAircraft(Some(AircraftId::new("ac1"))));
    assert!(workspace.apply(WorkspaceIntent::ToggleRoutePicking).changed);
    let switched = workspace.apply(WorkspaceIntent::ClickRouteMap {
        hit_taxi_anchor: None,
        hit_aircraft: Some(AircraftId::new("ac2")),
    });
    assert!(switched.changed);
    assert_eq!(
        interaction(&workspace),
        (InteractionMode::Idle, Some(AircraftId::new("ac2")))
    );
}

#[test]
fn student_runway_picker_seeds_locally_toggles_without_server_effects_and_updates_sid_filter() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = dir.path().join("UKBU.isc");
    let include = dir.path().join("Include");
    std::fs::create_dir(&include).unwrap();
    std::fs::write(
        &manifest,
        "[GEO]\nF;ukbb.geo\n[RUNWAY]\nUKBB;18L;36R;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\nUKBB;18R;36L;419;404;183;003;N050.21.07.680;E030.52.53.730;N050.19.14.540;E030.52.45.540;\n",
    )
    .unwrap();
    std::fs::write(
        include.join("ukbb.geo"),
        "50.34;30.89;50.35;30.90;RUNWAY;\n",
    )
    .unwrap();
    std::fs::write(
        include.join("ukbb.sid"),
        concat!(
            "UKBB;36R;BASO1R;BASOR;BASOR;\n",
            "UKBB;36R;KAFE1R;KAFEL;KAFEL;\n",
            "UKBB;36L;BASO1L;BASOR;BASOR;\n",
            "UKBB;18L;BASO1D;BASOR;BASOR;\n",
        ),
    )
    .unwrap();
    let sector = sector::load(&manifest).unwrap();
    let sector_id = sector.identity.sector_id.clone();

    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut workspace, sector);

    // Instructor never has local active runways and ignores runway picker intents.
    assert!(workspace.active_runways().is_none());
    let instructor_toggle = workspace.apply(WorkspaceIntent::ToggleRunwayPicker);
    assert!(!instructor_toggle.changed && instructor_toggle.effects.is_empty());

    // Student joins the session with matching sector.
    workspace.apply(WorkspaceIntent::ShowJoinForm);
    workspace.apply(WorkspaceIntent::SubmitJoin {
        address_result: Ok("http://127.0.0.1:8080".into()),
        raw_invitation: "join-X".into(),
    });
    workspace.apply(WorkspaceIntent::JoinCompleted {
        address: "http://127.0.0.1:8080".into(),
        result: Ok(Box::new(JoinStudentResponse {
            student_token: StudentToken::new("stu_1"),
            session_id: SessionId::new("sess_abc"),
            position_id: PositionId::new("pos_1"),
            position_type: StudentPositionType::Gnd,
            sector_id,
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
        })),
    });

    let mut unassigned = sample_aircraft("ac_unassigned", 30.89, 50.34);
    unassigned.flight_plan.route = "BASOR L984 SUI".into();
    unassigned.student.assigned_runway = None;
    let mut assigned = sample_aircraft("ac_assigned", 30.90, 50.35);
    assigned.flight_plan.route = "BASOR L984 SUI".into();
    assigned.student.assigned_runway = Some("18L".into());

    let mut snapshot = empty_snapshot();
    snapshot.airport_icao = Some("UKBB".into());
    snapshot.active_runway = "36R".into();
    snapshot.aircraft = vec![unassigned.clone(), assigned.clone()];
    let snap_transition = workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot.clone())),
    )));
    assert!(snap_transition.changed);
    assert!(snap_transition.effects.is_empty());

    // Seeded locally from SessionState.active_runway without mutating aircraft.
    let active = workspace.active_runways().unwrap();
    assert_eq!(active.dep_runways(), &["36R"]);
    assert_eq!(active.arr_runways(), &["36R"]);
    assert_eq!(active.summary_label(), "RWY: 36R ▾");

    let initial_sids: Vec<&str> = workspace
        .sid_candidates_for_aircraft(&unassigned)
        .into_iter()
        .map(|sid| sid.name.as_str())
        .collect();
    assert_eq!(initial_sids, vec!["BASO1R", "KAFE1R"]);

    // Opening popover and toggling 36L DEP & ARR emits zero server effects.
    let open = workspace.apply(WorkspaceIntent::ToggleRunwayPicker);
    assert!(open.changed && open.effects.is_empty());
    let add_dep = workspace.apply(WorkspaceIntent::ToggleActiveRunway {
        runway: "36L".into(),
        kind: RunwayUse::Dep,
    });
    assert!(add_dep.changed && add_dep.effects.is_empty());
    let add_arr = workspace.apply(WorkspaceIntent::ToggleActiveRunway {
        runway: "36L".into(),
        kind: RunwayUse::Arr,
    });
    assert!(add_arr.changed && add_arr.effects.is_empty());

    let active = workspace.active_runways().unwrap();
    assert_eq!(active.summary_label(), "RWY: D 36R,36L · A 36R,36L ▾");

    // Unassigned aircraft SID fallback immediately reflects active DEP runways;
    // assigned aircraft remains filtered by its own assigned_runway and is never mutated.
    let updated_sids: Vec<&str> = workspace
        .sid_candidates_for_aircraft(&unassigned)
        .into_iter()
        .map(|sid| sid.name.as_str())
        .collect();
    assert_eq!(updated_sids, vec!["BASO1R", "BASO1L", "KAFE1R"]);
    let assigned_sids: Vec<&str> = workspace
        .sid_candidates_for_aircraft(&assigned)
        .into_iter()
        .map(|sid| sid.name.as_str())
        .collect();
    assert_eq!(assigned_sids, vec!["BASO1D"]);
    assert_eq!(assigned.student.assigned_runway.as_deref(), Some("18L"));

    // Subsequent SessionState snapshots preserve the student's local runway toggles.
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));
    assert_eq!(
        workspace.active_runways().unwrap().summary_label(),
        "RWY: D 36R,36L · A 36R,36L ▾"
    );

    // Escape dismisses the open runway popover cleanly.
    let esc = workspace.apply(WorkspaceIntent::Key(KeyCommand::Escape, Bounds::default()));
    assert!(esc.changed && esc.effects.is_empty());
    let second_esc = workspace.apply(WorkspaceIntent::Key(KeyCommand::Escape, Bounds::default()));
    assert!(!second_esc.changed && second_esc.effects.is_empty());

    // DismissRunwayPicker is idempotent when closed and closes when open.
    assert!(
        !workspace
            .apply(WorkspaceIntent::DismissRunwayPicker)
            .changed
    );
    assert!(workspace.apply(WorkspaceIntent::ToggleRunwayPicker).changed);
    assert!(
        workspace
            .apply(WorkspaceIntent::DismissRunwayPicker)
            .changed
    );

    // Clearing every DEP runway empties fallback SID candidates for unassigned departures
    // while preserving explicit assigned_runway filtering.
    workspace.apply(WorkspaceIntent::ToggleActiveRunway {
        runway: "36R".into(),
        kind: RunwayUse::Dep,
    });
    workspace.apply(WorkspaceIntent::ToggleActiveRunway {
        runway: "36L".into(),
        kind: RunwayUse::Dep,
    });
    assert!(workspace.sid_candidates_for_aircraft(&unassigned).is_empty());
    assert_eq!(
        workspace
            .sid_candidates_for_aircraft(&assigned)
            .into_iter()
            .map(|sid| sid.name.as_str())
            .collect::<Vec<_>>(),
        vec!["BASO1D"]
    );
}

#[test]
fn student_runway_picker_isolates_airports_and_waits_for_initial_snapshot_seed() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = dir.path().join("MULTI.isc");
    let include = dir.path().join("Include");
    std::fs::create_dir(&include).unwrap();
    std::fs::write(
        &manifest,
        concat!(
            "[GEO]\n",
            "F;ukbb.geo\n",
            "F;zzbb.geo\n",
            "[RUNWAY]\n",
            "UKBB;18L;36R;410;422;183;003;N050.21.37.940;E030.54.23.300;N050.19.28.630;E030.54.13.800;\n",
            "ZZBB;09;27;300;300;090;270;N049.00.00.000;E031.00.00.000;N049.00.00.000;E031.02.00.000;\n",
        ),
    )
    .unwrap();
    std::fs::write(include.join("ukbb.geo"), "50.34;30.89;50.35;30.90;RUNWAY;\n").unwrap();
    std::fs::write(include.join("zzbb.geo"), "49.00;31.00;49.01;31.02;RUNWAY;\n").unwrap();

    // Case 1: Unbound two-airport session (airport_icao = None) isolates selections per airport
    // and rejects pre-snapshot edits before initial seed.
    let sector = sector::load(&manifest).unwrap();
    let sector_id = sector.identity.sector_id.clone();
    let mut unbound = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut unbound, sector);
    unbound.apply(WorkspaceIntent::ShowJoinForm);
    unbound.apply(WorkspaceIntent::SubmitJoin {
        address_result: Ok("http://127.0.0.1:8080".into()),
        raw_invitation: "join-X".into(),
    });
    unbound.apply(WorkspaceIntent::JoinCompleted {
        address: "http://127.0.0.1:8080".into(),
        result: Ok(Box::new(JoinStudentResponse {
            student_token: StudentToken::new("stu_1"),
            session_id: SessionId::new("sess_unbound"),
            position_id: PositionId::new("pos_1"),
            position_type: StudentPositionType::Gnd,
            sector_id: sector_id.clone(),
            sector_name: "MULTI".into(),
            airport_icao: None,
        })),
    });

    // Delayed snapshot: pre-seed toggles are ignored so the initial seed cannot erase user picks.
    assert!(unbound.active_runways().is_none());
    assert!(!unbound.apply(WorkspaceIntent::ToggleRunwayPicker).changed);
    assert!(
        !unbound
            .apply(WorkspaceIntent::ToggleActiveRunway {
                runway: "18L".into(),
                kind: RunwayUse::Dep,
            })
            .changed
    );

    let mut snap = empty_snapshot();
    snap.airport_icao = None;
    snap.active_runway = "36R".into();
    unbound.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snap.clone())),
    )));
    assert_eq!(unbound.active_runways().unwrap().dep_runways(), &["36R"]);

    // Local airport switching is blocked for joined students.
    let blocked = unbound.apply(WorkspaceIntent::SelectAirport(1));
    assert!(!blocked.changed && blocked.effects.is_empty());
    assert_eq!(unbound.active_runways().unwrap().dep_runways(), &["36R"]);

    // Server-driven airport switch to ZZBB isolates selections per airport: enabling 09 there
    // must not leak back to UKBB when the session returns to UKBB.
    let mut zzbb_snap = snap;
    zzbb_snap.airport_icao = Some("ZZBB".into());
    unbound.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(zzbb_snap.clone())),
    )));
    assert!(unbound.active_runways().unwrap().dep_runways().is_empty());
    assert!(
        unbound
            .apply(WorkspaceIntent::ToggleActiveRunway {
                runway: "09".into(),
                kind: RunwayUse::Dep,
            })
            .changed
    );
    assert_eq!(unbound.active_runways().unwrap().dep_runways(), &["09"]);

    let mut ukbb_snap = zzbb_snap;
    ukbb_snap.airport_icao = Some("UKBB".into());
    unbound.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(ukbb_snap)),
    )));
    assert_eq!(unbound.active_runways().unwrap().dep_runways(), &["36R"]);
    assert_eq!(unbound.active_runways().unwrap().arr_runways(), &["36R"]);

    // Case 2: Session bound to UKBB (airport_icao = Some("UKBB")) ignores airport-switching intents.
    let sector = sector::load(&manifest).unwrap();
    let mut bound = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut bound, sector);
    bound.apply(WorkspaceIntent::ShowJoinForm);
    bound.apply(WorkspaceIntent::SubmitJoin {
        address_result: Ok("http://127.0.0.1:8080".into()),
        raw_invitation: "join-X".into(),
    });
    bound.apply(WorkspaceIntent::JoinCompleted {
        address: "http://127.0.0.1:8080".into(),
        result: Ok(Box::new(JoinStudentResponse {
            student_token: StudentToken::new("stu_2"),
            session_id: SessionId::new("sess_bound"),
            position_id: PositionId::new("pos_2"),
            position_type: StudentPositionType::Gnd,
            sector_id,
            sector_name: "MULTI".into(),
            airport_icao: Some("UKBB".into()),
        })),
    });

    let mut bound_snap = empty_snapshot();
    bound_snap.airport_icao = Some("UKBB".into());
    bound_snap.active_runway = "36R".into();
    bound.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(bound_snap)),
    )));
    bound.apply(WorkspaceIntent::SelectAirport(1));
    assert_eq!(bound.active_runways().unwrap().dep_runways(), &["36R"]);
    assert_eq!(bound.active_runways().unwrap().arr_runways(), &["36R"]);
}

#[test]
fn student_dep_arr_lists_gate_inline_editing_on_assumed_and_normalize_commands() {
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
    std::fs::write(include.join("ukbb.geo"), "50.34;30.89;50.35;30.90;RUNWAY;\n").unwrap();
    std::fs::write(
        include.join("ukbb.sid"),
        concat!(
            "UKBB;36R;BASO1R;BASOR;BASOR;\n",
            "UKBB;36L;BASO1S;BASOR;BASOR;\n",
            "UKBB;18L;BASO1D;BASOR;BASOR;\n",
        ),
    )
    .unwrap();

    let sector = sector::load(&manifest).unwrap();
    let sector_id = sector.identity.sector_id.clone();

    let mut assumed_dep = sample_aircraft("ac_assumed", 30.89, 50.34);
    assumed_dep.callsign = "AUI101".into();
    assumed_dep.student.label_control = LabelControlState::Assumed;
    assumed_dep.student.assigned_runway = None;
    assumed_dep.flight_plan.route = "BASOR L984 SUI".into();

    let mut free_dep = sample_aircraft("ac_free", 30.89, 50.34);
    free_dep.callsign = "DLH432".into();
    free_dep.student.label_control = LabelControlState::Free;

    let mut vfr_dep = sample_aircraft("ac_vfr", 30.89, 50.34);
    vfr_dep.callsign = "UR-VFR".into();
    vfr_dep.student.label_control = LabelControlState::Assumed;
    vfr_dep.flight_plan.flight_rules = FlightRuleType::Vfr;

    let mut free_arr = sample_aircraft("ac_arr", 30.89, 50.34);
    free_arr.callsign = "AUI208".into();
    free_arr.physical.ground_state = GroundState::Arrived;
    free_arr.student.label_control = LabelControlState::Free;

    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut workspace, sector);
    workspace.apply(WorkspaceIntent::ShowJoinForm);
    workspace.apply(WorkspaceIntent::SubmitJoin {
        address_result: Ok("http://127.0.0.1:8080".into()),
        raw_invitation: "join-X".into(),
    });
    workspace.apply(WorkspaceIntent::JoinCompleted {
        address: "http://127.0.0.1:8080".into(),
        result: Ok(Box::new(JoinStudentResponse {
            student_token: StudentToken::new("stu_1"),
            session_id: SessionId::new("sess_lists"),
            position_id: PositionId::new("pos_1"),
            position_type: StudentPositionType::Gnd,
            sector_id,
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
        })),
    });

    // Joined students start with both DEP and ARR corner overlays open.
    assert!(workspace.lists().departures.open);
    assert!(workspace.lists().arrivals.open);

    let mut snapshot = empty_snapshot();
    snapshot.airport_icao = Some("UKBB".into());
    snapshot.active_runway = "36R".into();
    snapshot.aircraft = vec![assumed_dep.clone(), free_dep.clone(), vfr_dep, free_arr];
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));

    // Toggle collapse, filter, and close/reopen.
    assert!(
        workspace
            .apply(WorkspaceIntent::ToggleTrafficListCollapsed(
                TrafficListKind::Departures
            ))
            .changed
    );
    assert!(workspace.lists().departures.collapsed);
    assert!(
        workspace
            .apply(WorkspaceIntent::ToggleTrafficList(
                TrafficListKind::Departures
            ))
            .changed
    );
    assert!(!workspace.lists().departures.open);
    assert!(
        workspace
            .apply(WorkspaceIntent::ToggleTrafficList(
                TrafficListKind::Departures
            ))
            .changed
    );
    assert!(workspace.lists().departures.open && !workspace.lists().departures.collapsed);
    assert!(
        workspace
            .apply(WorkspaceIntent::SetTrafficListFilter {
                kind: TrafficListKind::Departures,
                filter: ListFilter::Mine,
            })
            .changed
    );
    assert_eq!(workspace.lists().departures.filter, ListFilter::Mine);

    // Clicking an editable cell on an unassumed row emits zero commands and sets the edit hint.
    let unassumed_click = workspace.apply(WorkspaceIntent::OpenListCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: AircraftId::new("ac_free"),
        cell: EditableListCell::Status,
    });
    assert!(unassumed_click.changed);
    assert!(unassumed_click.effects.is_empty());
    let ClientRole::Student(StudentRoleState::Admitted { interaction, .. }) = workspace.role()
    else {
        panic!("expected admitted student");
    };
    assert_eq!(
        interaction.selected_aircraft.as_ref(),
        Some(&AircraftId::new("ac_free"))
    );
    assert!(interaction.active_cell_editor.is_none());
    assert_eq!(
        interaction.edit_hint.as_ref().map(|(k, msg)| (*k, msg.as_ref())),
        Some((TrafficListKind::Departures, ASSUME_TO_EDIT_HINT))
    );

    // VFR aircraft ignore SID and CLMB inline edit attempts cleanly.
    let vfr_sid = workspace.apply(WorkspaceIntent::OpenListCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: AircraftId::new("ac_vfr"),
        cell: EditableListCell::Sid,
    });
    assert!(vfr_sid.effects.is_empty());
    let ClientRole::Student(StudentRoleState::Admitted { interaction, .. }) = workspace.role()
    else {
        panic!("expected admitted student");
    };
    assert!(interaction.active_cell_editor.is_none());

    // Assumed aircraft: SID dropdown selection emits UpdateAircraft.
    let open_sid = workspace.apply(WorkspaceIntent::OpenListCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: AircraftId::new("ac_assumed"),
        cell: EditableListCell::Sid,
    });
    assert!(open_sid.changed);
    let pick_sid = workspace.apply(WorkspaceIntent::ChooseListCellOption(Some(
        "BASO1R".into(),
    )));
    assert!(pick_sid.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { aircraft_id, changes }
                    if aircraft_id == &AircraftId::new("ac_assumed")
                        && changes.assigned_sid.as_ref().and_then(|v| v.as_deref()) == Some("BASO1R")
            )
    )));

    // Assumed aircraft: STS dropdown selection emits UpdateAircraft.
    workspace.apply(WorkspaceIntent::OpenListCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: AircraftId::new("ac_assumed"),
        cell: EditableListCell::Status,
    });
    let pick_status =
        workspace.apply(WorkspaceIntent::ChooseListStatusOption(StudentStatus::TaxiOut));
    assert!(pick_status.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.status == Some(StudentStatus::TaxiOut)
            )
    )));

    // Assumed aircraft: CLMB text editor normalizes A50 -> 5000 and FL100 -> 10000, rejecting bad input.
    let open_climb = workspace.apply(WorkspaceIntent::OpenListCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: AircraftId::new("ac_assumed"),
        cell: EditableListCell::Climb,
    });
    assert!(open_climb
        .effects
        .iter()
        .any(|effect| matches!(effect, WorkspaceEffect::OpenListCellInput { .. })));

    let invalid_climb = workspace.apply(WorkspaceIntent::SubmitListCellInput("FL900".into()));
    assert!(invalid_climb.changed);
    assert!(invalid_climb.effects.is_empty());

    let valid_climb = workspace.apply(WorkspaceIntent::SubmitListCellInput("A50".into()));
    assert!(valid_climb.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.assigned_altitude_ft == Some(Some(5_000))
            )
    )));

    workspace.apply(WorkspaceIntent::OpenListCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: AircraftId::new("ac_assumed"),
        cell: EditableListCell::Climb,
    });
    let fl_climb = workspace.apply(WorkspaceIntent::SubmitListCellInput("FL100".into()));
    assert!(fl_climb.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.assigned_altitude_ft == Some(Some(10_000))
            )
    )));

    // Assumed aircraft: aSSR validates 4 octal digits; RMK caps at 8 chars and supports Clear.
    workspace.apply(WorkspaceIntent::OpenListCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: AircraftId::new("ac_assumed"),
        cell: EditableListCell::Squawk,
    });
    assert!(workspace
        .apply(WorkspaceIntent::SubmitListCellInput("8888".into()))
        .effects
        .is_empty());
    let valid_squawk = workspace.apply(WorkspaceIntent::SubmitListCellInput("4123".into()));
    assert!(valid_squawk.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.assigned_squawk.as_ref().and_then(|v| v.as_deref()) == Some("4123")
            )
    )));

    workspace.apply(WorkspaceIntent::OpenListCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: AircraftId::new("ac_assumed"),
        cell: EditableListCell::Remarks,
    });
    assert!(workspace
        .apply(WorkspaceIntent::SubmitListCellInput("123456789".into()))
        .effects
        .is_empty());
    let valid_rmk = workspace.apply(WorkspaceIntent::SubmitListCellInput(" HP B ".into()));
    assert!(valid_rmk.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.scratchpad.as_ref().and_then(|v| v.as_deref()) == Some("HP B")
            )
    )));

    workspace.apply(WorkspaceIntent::OpenListCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: AircraftId::new("ac_assumed"),
        cell: EditableListCell::Remarks,
    });
    let clear_rmk = workspace.apply(WorkspaceIntent::ClearListCellValue);
    assert!(clear_rmk.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.scratchpad == Some(None)
            )
    )));

    // Server demoting an aircraft out of Assumed closes any open inline editor cleanly.
    workspace.apply(WorkspaceIntent::OpenListCellEditor {
        list: TrafficListKind::Departures,
        aircraft_id: AircraftId::new("ac_assumed"),
        cell: EditableListCell::Remarks,
    });
    let mut released = assumed_dep;
    released.student.label_control = LabelControlState::Free;
    released.revision = 2;
    let updated = workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::AircraftUpdated(Box::new(AircraftEventPayload { aircraft: released })),
    )));
    assert!(updated
        .effects
        .iter()
        .any(|effect| matches!(effect, WorkspaceEffect::CloseListCellInput)));
}

#[test]
fn instructor_dep_arr_lists_select_aircraft_and_stay_strictly_read_only() {
    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut workspace, sector_with_anchors(false));

    let mut dep = sample_aircraft("ac_1", 30.89, 50.34);
    dep.callsign = "AUI101".into();
    dep.student.label_control = LabelControlState::Assumed;
    let mut snapshot = empty_snapshot();
    snapshot.airport_icao = Some("ZZXY".into());
    snapshot.aircraft = vec![dep];
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));

    // Instructor starts with lists closed and can toggle them open.
    assert!(!workspace.lists().departures.open);
    assert!(
        workspace
            .apply(WorkspaceIntent::ToggleTrafficList(
                TrafficListKind::Departures
            ))
            .changed
    );
    assert!(workspace.lists().departures.open);

    // Clicking a list row selects the aircraft for instructor AIRCRAFT CONTROL.
    let select = workspace.apply(WorkspaceIntent::SelectAircraft(Some(AircraftId::new(
        "ac_1",
    ))));
    assert!(select.changed);
    let ClientRole::Instructor(instructor) = workspace.role() else {
        panic!("expected instructor");
    };
    assert_eq!(
        instructor.interaction.selected_aircraft.as_ref(),
        Some(&AircraftId::new("ac_1"))
    );

    // Every student inline-edit and transfer/login intent is strictly ignored in instructor mode.
    for intent in [
        WorkspaceIntent::OpenListCellEditor {
            list: TrafficListKind::Departures,
            aircraft_id: AircraftId::new("ac_1"),
            cell: EditableListCell::Runway,
        },
        WorkspaceIntent::ChooseListCellOption(Some("36R".into())),
        WorkspaceIntent::ChooseListStatusOption(StudentStatus::TaxiOut),
        WorkspaceIntent::SubmitListCellInput("A50".into()),
        WorkspaceIntent::ClearListCellValue,
        WorkspaceIntent::SelectLoginPosition(AtcCallsign::new("UKBB_GND")),
        WorkspaceIntent::ConfirmPositionLogin,
        WorkspaceIntent::ChooseStudentMenuAction(StudentMenuAction::Assume),
    ] {
        let transition = workspace.apply(intent);
        assert!(!transition.changed);
        assert!(transition.effects.is_empty());
    }
}

#[test]
fn student_position_login_gates_workspace_and_student_menu_drives_transfers() {
    use atc_shared::{
        aircraft::PendingTransfer,
        session::{AtcPosition, ConnectionState, StudentPosition},
    };

    let sector = sector_with_anchors(false);
    let sector_id = sector.identity.sector_id.clone();

    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut workspace, sector);
    workspace.apply(WorkspaceIntent::ShowJoinForm);
    workspace.apply(WorkspaceIntent::SubmitJoin {
        address_result: Ok("http://127.0.0.1:8080".into()),
        raw_invitation: "join-X".into(),
    });
    workspace.apply(WorkspaceIntent::JoinCompleted {
        address: "http://127.0.0.1:8080".into(),
        result: Ok(Box::new(JoinStudentResponse {
            student_token: StudentToken::new("stu_1"),
            session_id: SessionId::new("sess_login"),
            position_id: PositionId::new("pos_1"),
            position_type: StudentPositionType::Gnd,
            sector_id,
            sector_name: "test".into(),
            airport_icao: Some("BBBB".into()),
        })),
    });

    let mut free_ac = sample_aircraft("ac_free", 0.005, 0.005);
    free_ac.physical.ground_state = GroundState::New;
    let mut airborne_ac = sample_aircraft("ac_air", 0.005, 0.005);
    airborne_ac.physical.ground_state = GroundState::Flight;
    let mut assumed_ac = sample_aircraft("ac_assumed", 0.005, 0.005);
    assumed_ac.student.label_control = LabelControlState::Assumed;
    let mut outbound_ac = sample_aircraft("ac_out", 0.005, 0.005);
    outbound_ac.student.label_control = LabelControlState::Assumed;
    outbound_ac.student.pending_transfer = Some(PendingTransfer::Outbound {
        to_position: AtcCallsign::new("BBBB_TWR"),
    });

    let mut snapshot = empty_snapshot();
    snapshot.airport_icao = Some("BBBB".into());
    snapshot.atc_positions = vec![
        AtcPosition {
            callsign: AtcCallsign::new("BBBB_DEL"),
            frequency_mhz: "121.600".into(),
        },
        AtcPosition {
            callsign: AtcCallsign::new("BBBB_GND"),
            frequency_mhz: "121.700".into(),
        },
        AtcPosition {
            callsign: AtcCallsign::new("BBBB_TWR"),
            frequency_mhz: "118.100".into(),
        },
    ];
    snapshot.emulated_neighbors = vec![AtcCallsign::new("BBBB_TWR")];
    snapshot.student_position = Some(StudentPosition {
        position_id: PositionId::new("pos_1"),
        position_type: StudentPositionType::Gnd,
        position_callsign: None,
        frequency_mhz: None,
        occupied: true,
        connection_state: ConnectionState::Connected,
    });
    snapshot.aircraft = vec![free_ac, airborne_ac, assumed_ac, outbound_ac];

    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));
    assert!(matches!(
        workspace.role(),
        ClientRole::Student(StudentRoleState::SelectPosition {
            selected_callsign: Some(callsign),
            submitting: false,
            ..
        }) if callsign.as_str() == "BBBB_GND"
    ));

    // Workspace interactions are blocked while on the Position Login screen.
    for blocked in [
        WorkspaceIntent::SelectAircraft(Some(AircraftId::new("ac_free"))),
        WorkspaceIntent::OpenAircraftMenu {
            aircraft_id: Some(AircraftId::new("ac_free")),
            anchor: point(px(10.0), px(10.0)),
        },
        WorkspaceIntent::ChooseStudentMenuAction(StudentMenuAction::Assume),
        WorkspaceIntent::ToggleRunwayPicker,
    ] {
        let transition = workspace.apply(blocked);
        assert!(!transition.changed);
        assert!(transition.effects.is_empty());
    }

    // Pressing Enter on PositionLogin dispatches SelectPosition for the selected callsign.
    let confirm = workspace.apply(WorkspaceIntent::Key(KeyCommand::Enter, Bounds::default()));
    assert!(confirm.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::SelectPosition { callsign } if callsign.as_str() == "BBBB_GND"
            )
    )));

    // Server confirms login -> enters live workspace.
    let ack = workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionUpdated(Box::new(SessionUpdatedPayload {
            status: None,
            active_runway: None,
            student_position: Some(StudentPosition {
                position_id: PositionId::new("pos_1"),
                position_type: StudentPositionType::Gnd,
                position_callsign: Some(AtcCallsign::new("BBBB_GND")),
                frequency_mhz: Some("121.700".into()),
                occupied: true,
                connection_state: ConnectionState::Connected,
            }),
            emulated_neighbors: None,
            revision: 2,
        })),
    )));
    assert!(ack
        .effects
        .iter()
        .any(|effect| matches!(effect, WorkspaceEffect::FocusWorkspace)));
    assert!(matches!(
        workspace.role(),
        ClientRole::Student(StudentRoleState::Admitted { .. })
    ));

    // Ground student cannot open menu on hidden airborne aircraft.
    let hidden_menu = workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_air")),
        anchor: point(px(50.0), px(50.0)),
    });
    assert!(!hidden_menu.changed);
    assert!(hidden_menu.effects.is_empty());

    // Free aircraft -> Assume.
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_free")),
        anchor: point(px(50.0), px(50.0)),
    });
    // Instructor MenuAction is strictly ignored for students.
    assert!(workspace
        .apply(WorkspaceIntent::ChooseAircraftMenuAction(
            MenuAction::ClearanceReceived
        ))
        .effects
        .is_empty());
    let assume = workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::Assume,
    ));
    assert!(assume.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::AssumeAircraft { aircraft_id }
                    if aircraft_id == &AircraftId::new("ac_free")
            )
    )));

    // Assumed aircraft -> toggle transfer submenu, reject offline neighbor, send to online neighbor.
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_assumed")),
        anchor: point(px(60.0), px(60.0)),
    });
    let toggled = workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleTransferSubmenu,
    ));
    assert!(toggled.changed && toggled.effects.is_empty());
    let offline = workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::InitiateTransfer(AtcCallsign::new("BBBB_DEL")),
    ));
    assert!(offline.effects.is_empty());

    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_assumed")),
        anchor: point(px(60.0), px(60.0)),
    });
    let initiate = workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::InitiateTransfer(AtcCallsign::new("BBBB_TWR")),
    ));
    assert!(initiate.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::InitiateTransfer { aircraft_id, target_position }
                    if aircraft_id == &AircraftId::new("ac_assumed")
                        && target_position.as_str() == "BBBB_TWR"
            )
    )));

    // PendingOutbound -> CancelTransfer, and Escape dismisses open menu without deselecting.
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_out")),
        anchor: point(px(70.0), px(70.0)),
    });
    workspace.apply(WorkspaceIntent::Key(KeyCommand::Escape, Bounds::default()));
    let ClientRole::Student(StudentRoleState::Admitted { interaction, .. }) = workspace.role()
    else {
        panic!("expected admitted student");
    };
    assert!(interaction.menu_anchor.is_none());
    assert_eq!(
        interaction.selected_aircraft.as_ref(),
        Some(&AircraftId::new("ac_out"))
    );

    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_out")),
        anchor: point(px(70.0), px(70.0)),
    });
    let cancel = workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::CancelTransfer,
    ));
    assert!(cancel.effects.iter().any(|effect| matches!(
        effect,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::CancelTransfer { aircraft_id }
                    if aircraft_id == &AircraftId::new("ac_out")
            )
    )));

    // Student workspace strictly ignores all instructor neighbor/transfer intents.
    for intent in [
        WorkspaceIntent::ToggleAtcNeighbors,
        WorkspaceIntent::ToggleEmulatedNeighbor(AtcCallsign::new("BBBB_DEL")),
        WorkspaceIntent::ToggleTransfersHud,
        WorkspaceIntent::TransferHudAction {
            aircraft_id: AircraftId::new("ac_out"),
            action: TransferHudAction::AcceptOutbound,
        },
        WorkspaceIntent::ControlPanelAction(ControlPanelAction::AcceptOutboundTransfer),
    ] {
        let ignored = workspace.apply(intent);
        assert!(ignored.effects.is_empty());
    }
}

#[test]
fn instructor_emulated_neighbors_and_hybrid_transfers_drive_trainer_commands() {
    let sector = sector_with_anchors(false);
    let sector_id = sector.identity.sector_id.clone();

    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut workspace, sector);

    let mut ac_free = sample_aircraft("ac_free", 0.001, 0.001);
    ac_free.physical.ground_state = GroundState::Arrived;
    let mut ac_out = sample_aircraft("ac_out", 0.002, 0.002);
    ac_out.student.label_control = LabelControlState::Assumed;
    ac_out.student.pending_transfer = Some(atc_shared::aircraft::PendingTransfer::Outbound {
        to_position: AtcCallsign::new("BBBB_TWR"),
    });
    let mut ac_in = sample_aircraft("ac_in", 0.003, 0.003);
    ac_in.student.pending_transfer = Some(atc_shared::aircraft::PendingTransfer::Inbound {
        from_position: AtcCallsign::new("BBBB_DEL"),
    });

    let mut snapshot = empty_snapshot();
    snapshot.sector_id = sector_id;
    snapshot.airport_icao = Some("BBBB".into());
    snapshot.atc_positions = vec![
        atc_shared::session::AtcPosition {
            callsign: AtcCallsign::new("BBBB_DEL"),
            frequency_mhz: "130.275".into(),
        },
        atc_shared::session::AtcPosition {
            callsign: AtcCallsign::new("BBBB_GND"),
            frequency_mhz: "118.050".into(),
        },
        atc_shared::session::AtcPosition {
            callsign: AtcCallsign::new("BBBB_TWR"),
            frequency_mhz: "119.300".into(),
        },
    ];
    snapshot.emulated_neighbors = vec![
        AtcCallsign::new("BBBB_DEL"),
        AtcCallsign::new("BBBB_TWR"),
    ];
    snapshot.student_position = Some(atc_shared::session::StudentPosition {
        position_id: PositionId::new("pos_1"),
        position_type: StudentPositionType::Gnd,
        position_callsign: Some(AtcCallsign::new("BBBB_GND")),
        frequency_mhz: Some("118.050".into()),
        occupied: true,
        connection_state: atc_shared::session::ConnectionState::Connected,
    });
    snapshot.aircraft = vec![ac_free, ac_out, ac_in];

    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));

    // Student's active position cannot be toggled online; active neighbors toggle cleanly.
    assert!(workspace
        .apply(WorkspaceIntent::ToggleEmulatedNeighbor(AtcCallsign::new(
            "BBBB_GND"
        )))
        .effects
        .is_empty());
    let remove_del = workspace.apply(WorkspaceIntent::ToggleEmulatedNeighbor(AtcCallsign::new(
        "BBBB_DEL",
    )));
    assert!(remove_del.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendTrainerCommand(cmd)
            if matches!(
                cmd.as_ref(),
                TrainerCommand::SetEmulatedNeighbors { positions }
                    if positions == &[AtcCallsign::new("BBBB_TWR")]
            )
    )));

    // Right-click menu with 2 online neighbors toggles submenu and initiates inbound transfer.
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_free")),
        anchor: point(px(100.0), px(100.0)),
    });
    let sub = workspace.apply(WorkspaceIntent::ChooseAircraftMenuAction(
        MenuAction::ToggleTransferSubmenu,
    ));
    assert!(sub.changed && sub.effects.is_empty());
    let init = workspace.apply(WorkspaceIntent::ChooseAircraftMenuAction(
        MenuAction::InitiateInboundTransfer(AtcCallsign::new("BBBB_TWR")),
    ));
    assert!(init.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendTrainerCommand(cmd)
            if matches!(
                cmd.as_ref(),
                TrainerCommand::InitiateInboundTransfer { aircraft_id, from_position }
                    if aircraft_id == &AircraftId::new("ac_free")
                        && from_position.as_str() == "BBBB_TWR"
            )
    )));

    // Control panel bar dispatches AcceptOutboundTransfer on selected outbound aircraft.
    workspace.apply(WorkspaceIntent::SelectAircraft(Some(AircraftId::new(
        "ac_out",
    ))));
    let accept_panel = workspace.apply(WorkspaceIntent::ControlPanelAction(
        ControlPanelAction::AcceptOutboundTransfer,
    ));
    assert!(accept_panel.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendTrainerCommand(cmd)
            if matches!(
                cmd.as_ref(),
                TrainerCommand::AcceptOutboundTransfer { aircraft_id }
                    if aircraft_id == &AircraftId::new("ac_out")
            )
    )));

    // TRANSFERS HUD dispatches 1-click RejectOutbound and CancelInbound regardless of selection.
    let reject_hud = workspace.apply(WorkspaceIntent::TransferHudAction {
        aircraft_id: AircraftId::new("ac_out"),
        action: TransferHudAction::RejectOutbound,
    });
    assert!(reject_hud.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendTrainerCommand(cmd)
            if matches!(
                cmd.as_ref(),
                TrainerCommand::RejectOutboundTransfer { aircraft_id }
                    if aircraft_id == &AircraftId::new("ac_out")
            )
    )));
    let cancel_hud = workspace.apply(WorkspaceIntent::TransferHudAction {
        aircraft_id: AircraftId::new("ac_in"),
        action: TransferHudAction::CancelInbound,
    });
    assert!(cancel_hud.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendTrainerCommand(cmd)
            if matches!(
                cmd.as_ref(),
                TrainerCommand::CancelInboundTransfer { aircraft_id }
                    if aircraft_id == &AircraftId::new("ac_in")
            )
    )));
}

#[test]
fn student_map_context_menu_edits_all_marks_only_when_assumed_and_preserves_visibility_and_drag() {
    use atc_client::core::traffic::{LabelDrag, LabelInteractionOutcome, LabelOffsetStore};
    use atc_shared::{
        aircraft::FlightRuleType,
        session::{AtcPosition, ConnectionState, StudentPosition},
    };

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
    std::fs::write(include.join("ukbb.geo"), "50.34;30.89;50.35;30.90;RUNWAY;\n").unwrap();
    std::fs::write(
        include.join("ukbb.sid"),
        "UKBB;36R;BASO1R;BASOR;BASOR;\nUKBB;36L;BASO1S;BASOR;BASOR;\n",
    )
    .unwrap();
    let sector = sector::load(&manifest).unwrap();
    let sector_id = sector.identity.sector_id.clone();

    let mut workspace = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut workspace, sector);
    workspace.apply(WorkspaceIntent::ShowJoinForm);
    workspace.apply(WorkspaceIntent::SubmitJoin {
        address_result: Ok("http://127.0.0.1:8080".into()),
        raw_invitation: "join-MAP".into(),
    });
    workspace.apply(WorkspaceIntent::JoinCompleted {
        address: "http://127.0.0.1:8080".into(),
        result: Ok(Box::new(JoinStudentResponse {
            student_token: StudentToken::new("stu_map"),
            session_id: SessionId::new("sess_map"),
            position_id: PositionId::new("pos_1"),
            position_type: StudentPositionType::Gnd,
            sector_id: sector_id.clone(),
            sector_name: "UKBU".into(),
            airport_icao: Some("UKBB".into()),
        })),
    });

    let mut assumed_dep = sample_aircraft("ac_dep", 30.89, 50.34);
    assumed_dep.callsign = "AUI101".into();
    assumed_dep.flight_plan.departure_airfield = "UKBB".into();
    assumed_dep.flight_plan.destination_airfield = "EGLL".into();
    assumed_dep.flight_plan.route = "BASOR L984".into();
    assumed_dep.physical.ground_state = GroundState::TaxiOut;
    assumed_dep.student.label_control = LabelControlState::Assumed;

    let mut assumed_arr = sample_aircraft("ac_arr", 30.89, 50.34);
    assumed_arr.callsign = "LOT754".into();
    assumed_arr.flight_plan.departure_airfield = "EPWA".into();
    assumed_arr.flight_plan.destination_airfield = "UKBB".into();
    assumed_arr.physical.ground_state = GroundState::TaxiIn;
    assumed_arr.student.label_control = LabelControlState::Assumed;

    let mut free_dep = sample_aircraft("ac_free", 30.89, 50.34);
    free_dep.callsign = "DLH432".into();
    free_dep.physical.ground_state = GroundState::New;
    free_dep.student.label_control = LabelControlState::Free;

    let mut vfr_dep = sample_aircraft("ac_vfr", 30.89, 50.34);
    vfr_dep.callsign = "UR-VFR".into();
    vfr_dep.flight_plan.flight_rules = FlightRuleType::Vfr;
    vfr_dep.physical.ground_state = GroundState::Startup;
    vfr_dep.student.label_control = LabelControlState::Assumed;

    let mut hidden_air = sample_aircraft("ac_air", 30.89, 50.34);
    hidden_air.callsign = "FLT999".into();
    hidden_air.physical.ground_state = GroundState::Flight;
    hidden_air.student.label_control = LabelControlState::Assumed;

    let mut snapshot = empty_snapshot();
    snapshot.sector_id = sector_id;
    snapshot.airport_icao = Some("UKBB".into());
    snapshot.active_runway = "36R".into();
    snapshot.atc_positions = vec![AtcPosition {
        callsign: AtcCallsign::new("UKBB_GND"),
        frequency_mhz: "118.050".into(),
    }];
    snapshot.student_position = Some(StudentPosition {
        position_id: PositionId::new("pos_1"),
        position_type: StudentPositionType::Gnd,
        position_callsign: Some(AtcCallsign::new("UKBB_GND")),
        frequency_mhz: Some("118.050".into()),
        occupied: true,
        connection_state: ConnectionState::Connected,
    });
    snapshot.aircraft = vec![assumed_dep, assumed_arr, free_dep, vfr_dep, hidden_air];
    workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));

    // 1. Visibility preserved: GND student cannot open map menu on hidden airborne Flight aircraft.
    let hidden = workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_air")),
        anchor: point(px(100.0), px(100.0)),
    });
    assert!(!hidden.changed && hidden.effects.is_empty());

    // 2. Free aircraft refuses map mark editors while preserving Assume.
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_free")),
        anchor: point(px(100.0), px(100.0)),
    });
    let free_edit = workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Status),
    ));
    assert!(!free_edit.changed && free_edit.effects.is_empty());

    // 3. VFR Assumed aircraft ignores SID and Climb toggles, allows Remarks.
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_vfr")),
        anchor: point(px(100.0), px(100.0)),
    });
    assert!(workspace
        .apply(WorkspaceIntent::ChooseStudentMenuAction(
            StudentMenuAction::ToggleMarkEditor(EditableListCell::Sid),
        ))
        .effects
        .is_empty());
    assert!(workspace
        .apply(WorkspaceIntent::ChooseStudentMenuAction(
            StudentMenuAction::ToggleMarkEditor(EditableListCell::Climb),
        ))
        .effects
        .is_empty());
    let vfr_rmk = workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Remarks),
    ));
    assert!(vfr_rmk
        .effects
        .iter()
        .any(|e| matches!(e, WorkspaceEffect::OpenListCellInput { .. })));

    // DismissAircraftMenu closes both menu and active inline map editor.
    let dismissed = workspace.apply(WorkspaceIntent::DismissAircraftMenu);
    assert!(dismissed
        .effects
        .iter()
        .any(|e| matches!(e, WorkspaceEffect::CloseListCellInput)));

    // 4. Assumed IFR departure edits all 6 marks (STS, RWY, SID, CLMB, aSSR, RMK) via map menu.
    // Status -> DepReady (RDY)
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_dep")),
        anchor: point(px(120.0), px(120.0)),
    });
    assert!(workspace
        .apply(WorkspaceIntent::ChooseStudentMenuAction(
            StudentMenuAction::ToggleMarkEditor(EditableListCell::Status),
        ))
        .changed);
    let sts = workspace.apply(WorkspaceIntent::ChooseListStatusOption(
        StudentStatus::DepReady,
    ));
    assert!(sts.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { aircraft_id, changes }
                    if aircraft_id == &AircraftId::new("ac_dep")
                        && changes.status == Some(StudentStatus::DepReady)
            )
    )));

    // Runway -> 36R
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_dep")),
        anchor: point(px(120.0), px(120.0)),
    });
    workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Runway),
    ));
    let rwy = workspace.apply(WorkspaceIntent::ChooseListCellOption(Some("36R".into())));
    assert!(rwy.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.assigned_runway.as_ref().and_then(|v| v.as_deref()) == Some("36R")
            )
    )));

    // SID -> BASO1R
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_dep")),
        anchor: point(px(120.0), px(120.0)),
    });
    workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Sid),
    ));
    let sid = workspace.apply(WorkspaceIntent::ChooseListCellOption(Some("BASO1R".into())));
    assert!(sid.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.assigned_sid.as_ref().and_then(|v| v.as_deref()) == Some("BASO1R")
            )
    )));

    // Climb -> rejects invalid FL900, accepts A50 -> 5000
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_dep")),
        anchor: point(px(120.0), px(120.0)),
    });
    let open_clmb = workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Climb),
    ));
    assert!(open_clmb
        .effects
        .iter()
        .any(|e| matches!(e, WorkspaceEffect::OpenListCellInput { .. })));
    assert!(workspace
        .apply(WorkspaceIntent::SubmitListCellInput("FL900".into()))
        .effects
        .is_empty());
    let clmb = workspace.apply(WorkspaceIntent::SubmitListCellInput("A50".into()));
    assert!(clmb.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.assigned_altitude_ft == Some(Some(5_000))
            )
    )));

    // Squawk -> rejects invalid 8888, accepts 4123
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_dep")),
        anchor: point(px(120.0), px(120.0)),
    });
    workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Squawk),
    ));
    assert!(workspace
        .apply(WorkspaceIntent::SubmitListCellInput("8888".into()))
        .effects
        .is_empty());
    let assr = workspace.apply(WorkspaceIntent::SubmitListCellInput("4123".into()));
    assert!(assr.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.assigned_squawk.as_ref().and_then(|v| v.as_deref()) == Some("4123")
            )
    )));

    // Scratchpad -> rejects >8 chars, accepts " HP B ", and clears via ClearListCellValue
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_dep")),
        anchor: point(px(120.0), px(120.0)),
    });
    workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Remarks),
    ));
    assert!(workspace
        .apply(WorkspaceIntent::SubmitListCellInput("123456789".into()))
        .effects
        .is_empty());
    let rmk = workspace.apply(WorkspaceIntent::SubmitListCellInput(" HP B ".into()));
    assert!(rmk.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.scratchpad.as_ref().and_then(|v| v.as_deref()) == Some("HP B")
            )
    )));

    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_dep")),
        anchor: point(px(120.0), px(120.0)),
    });
    workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Remarks),
    ));
    let clear_rmk = workspace.apply(WorkspaceIntent::ClearListCellValue);
    assert!(clear_rmk.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { changes, .. }
                    if changes.scratchpad == Some(None)
            )
    )));

    // 5. Assumed arrival rejects SID/Climb and updates Status to Parked (PRKD).
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_arr")),
        anchor: point(px(140.0), px(140.0)),
    });
    assert!(workspace
        .apply(WorkspaceIntent::ChooseStudentMenuAction(
            StudentMenuAction::ToggleMarkEditor(EditableListCell::Sid),
        ))
        .effects
        .is_empty());
    workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Status),
    ));
    let parked = workspace.apply(WorkspaceIntent::ChooseListStatusOption(
        StudentStatus::Parked,
    ));
    assert!(parked.effects.iter().any(|e| matches!(
        e,
        WorkspaceEffect::SendStudentCommand(cmd)
            if matches!(
                cmd.as_ref(),
                StudentCommand::UpdateAircraft { aircraft_id, changes }
                    if aircraft_id == &AircraftId::new("ac_arr")
                        && changes.status == Some(StudentStatus::Parked)
            )
    )));

    // 6. Escape closes inline map editor first, then menu, while keeping selection.
    workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_dep")),
        anchor: point(px(120.0), px(120.0)),
    });
    workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Remarks),
    ));
    let esc1 = workspace.apply(WorkspaceIntent::Key(KeyCommand::Escape, Bounds::default()));
    assert!(esc1
        .effects
        .iter()
        .any(|e| matches!(e, WorkspaceEffect::CloseListCellInput)));
    let ClientRole::Student(StudentRoleState::Admitted { interaction, .. }) = workspace.role()
    else {
        panic!("expected admitted student");
    };
    assert!(interaction.active_cell_editor.is_none());
    assert!(interaction.menu_anchor.is_some());

    workspace.apply(WorkspaceIntent::Key(KeyCommand::Escape, Bounds::default()));
    let ClientRole::Student(StudentRoleState::Admitted { interaction, .. }) = workspace.role()
    else {
        panic!("expected admitted student");
    };
    assert!(interaction.menu_anchor.is_none());
    assert_eq!(
        interaction.selected_aircraft.as_ref(),
        Some(&AircraftId::new("ac_dep"))
    );

    // 7. Selection vs label drag threshold remains preserved.
    let mut offsets = LabelOffsetStore::default();
    let click = LabelDrag::begin(
        AircraftId::new("ac_dep"),
        point(px(200.0), px(200.0)),
        [10.0, 10.0],
    );
    assert_eq!(
        click.finish(),
        LabelInteractionOutcome::Clicked(AircraftId::new("ac_dep"))
    );
    let mut drag = LabelDrag::begin(
        AircraftId::new("ac_dep"),
        point(px(200.0), px(200.0)),
        [10.0, 10.0],
    );
    assert!(drag.update(point(px(220.0), px(215.0)), &mut offsets).is_some());
    assert_eq!(
        drag.finish(),
        LabelInteractionOutcome::Dragged(AircraftId::new("ac_dep"))
    );
    assert_eq!(offsets.get(&AircraftId::new("ac_dep")), Some([30.0, 25.0]));
}

#[test]
fn airport_switching_is_allowed_only_for_local_instructor() {
    let mut instructor = WorkspaceState::new(WorkspaceConfig::default());
    let sector = sector_with_anchors(false);
    let sector_id = sector.identity.sector_id.clone();
    open_sector(&mut instructor, sector);

    // Local instructor can switch airports via click and Up/Down keyboard shortcuts.
    assert!(instructor.can_select_airport());
    assert_eq!(instructor.airport().map(|a| a.id.as_str()), Some("AAAA"));

    assert!(instructor.apply(WorkspaceIntent::NextAirport).changed);
    assert_eq!(instructor.airport().map(|a| a.id.as_str()), Some("BBBB"));

    assert!(instructor.apply(WorkspaceIntent::PreviousAirport).changed);
    assert_eq!(instructor.airport().map(|a| a.id.as_str()), Some("AAAA"));

    assert!(instructor.apply(WorkspaceIntent::SelectAirport(1)).changed);
    assert_eq!(instructor.airport().map(|a| a.id.as_str()), Some("BBBB"));

    // Starting a hosted session immediately disables airport switching.
    instructor.apply(WorkspaceIntent::HostSessionRequested);
    assert!(!instructor.can_select_airport());
    for intent in [
        WorkspaceIntent::SelectAirport(0),
        WorkspaceIntent::PreviousAirport,
        WorkspaceIntent::NextAirport,
    ] {
        let transition = instructor.apply(intent);
        assert!(!transition.changed && transition.effects.is_empty());
    }
    assert_eq!(instructor.airport().map(|a| a.id.as_str()), Some("BBBB"));

    // Host startup failure restores Local mode and re-enables airport switching.
    instructor.apply(WorkspaceIntent::HostStarted(Err("bind failed".into())));
    assert!(instructor.can_select_airport());
    assert!(instructor.apply(WorkspaceIntent::PreviousAirport).changed);
    assert_eq!(instructor.airport().map(|a| a.id.as_str()), Some("AAAA"));
    assert!(instructor.apply(WorkspaceIntent::NextAirport).changed);
    assert_eq!(instructor.airport().map(|a| a.id.as_str()), Some("BBBB"));

    // Active hosting blocks manual/keyboard airport switching, while server snapshots still switch.
    instructor.apply(WorkspaceIntent::HostSessionRequested);
    instructor.apply(WorkspaceIntent::HostStarted(Ok(Box::new(
        HostStartedPayload {
            address: "http://127.0.0.1:8080".into(),
            join_string: "join-X".into(),
            session_id: SessionId::new("sess_1"),
            trainer_token: "trn_1".into(),
        },
    ))));
    assert!(!instructor.can_select_airport());
    for intent in [
        WorkspaceIntent::SelectAirport(0),
        WorkspaceIntent::PreviousAirport,
        WorkspaceIntent::NextAirport,
    ] {
        let transition = instructor.apply(intent);
        assert!(!transition.changed && transition.effects.is_empty());
    }
    assert_eq!(instructor.airport().map(|a| a.id.as_str()), Some("BBBB"));

    let mut snapshot = empty_snapshot();
    snapshot.sector_id = sector_id.clone();
    snapshot.airport_icao = Some("AAAA".into());
    instructor.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(snapshot)),
    )));
    assert_eq!(instructor.airport().map(|a| a.id.as_str()), Some("AAAA"));
    let ignored = instructor.apply(WorkspaceIntent::NextAirport);
    assert!(!ignored.changed && ignored.effects.is_empty());
    assert_eq!(instructor.airport().map(|a| a.id.as_str()), Some("AAAA"));

    // Joined student also ignores SelectAirport / NextAirport / PreviousAirport.
    let mut student = WorkspaceState::new(WorkspaceConfig::default());
    open_sector(&mut student, sector_with_anchors(false));
    student.apply(WorkspaceIntent::ShowJoinForm);
    student.apply(WorkspaceIntent::SubmitJoin {
        address_result: Ok("http://127.0.0.1:8080".into()),
        raw_invitation: "join-X".into(),
    });
    student.apply(WorkspaceIntent::JoinCompleted {
        address: "http://127.0.0.1:8080".into(),
        result: Ok(Box::new(JoinStudentResponse {
            student_token: StudentToken::new("stu_1"),
            session_id: SessionId::new("sess_1"),
            position_id: PositionId::new("pos_1"),
            position_type: StudentPositionType::Gnd,
            sector_id,
            sector_name: "test".into(),
            airport_icao: Some("AAAA".into()),
        })),
    });
    assert!(!student.can_select_airport());
    for intent in [
        WorkspaceIntent::SelectAirport(1),
        WorkspaceIntent::NextAirport,
        WorkspaceIntent::PreviousAirport,
    ] {
        let transition = student.apply(intent);
        assert!(!transition.changed && transition.effects.is_empty());
    }
    assert_eq!(student.airport().map(|a| a.id.as_str()), Some("AAAA"));
}
