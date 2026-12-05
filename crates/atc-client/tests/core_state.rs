use atc_client::{
    core::{
        context_menu::MenuAction,
        role::{ClientRole, HostingState, InteractionMode, PendingOp, StudentRoleState},
        session::StreamState,
        workspace::{
            FileKind, KeyCommand, Transition, WorkspaceConfig, WorkspaceEffect, WorkspaceIntent,
            WorkspaceState,
        },
        ws_base_from_http, CachedSession,
    },
    sector::{self, Sector},
};
use atc_shared::{
    aircraft::{
        AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, MovementMode,
        PhysicalAircraftState, SquawkMode, StudentAircraftState, StudentStatus,
        WakeTurbulenceCategory,
    },
    ground::GroundState,
    ids::{AircraftId, ConnectionId, PositionId, SectorId, SessionHash, SessionId, StudentToken},
    protocol::{
        AircraftEventPayload, AircraftRemovedPayload, CommandRejectedPayload, HelloPayload,
        JoinStudentResponse, ServerEvent, SessionUpdatedPayload, TrainerCommand, WsEnvelope,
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
        student_position: None,
        trainers: vec![],
        aircraft: vec![],
        active_runway: "36".into(),
        metar: String::new(),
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
            ground_speed_kt: 0.0,
            air_speed_kt: None,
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
    let changed = session.apply_event(&ServerEvent::SessionUpdated(SessionUpdatedPayload {
        status: Some(SessionStatus::Running),
        active_runway: Some("18".into()),
        revision: 12,
    }));
    assert!(changed);
    assert_eq!(session.state.status, SessionStatus::Running);
    assert_eq!(session.state.active_runway, "18");
    assert_eq!(session.state.revision, 12);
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
        payload: ServerEvent::SessionUpdated(SessionUpdatedPayload {
            status: Some(SessionStatus::Running),
            active_runway: Some("18".into()),
            revision: 5,
        }),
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
            assert_eq!(start.anchors.len(), 1);
            assert!(!workspace.can_open());
        }
    }
}

#[test]
fn startup_auto_host_waits_for_the_sector() {
    let mut workspace = WorkspaceState::new(WorkspaceConfig {
        auto_host: true,
        ..Default::default()
    });
    assert!(workspace
        .apply(WorkspaceIntent::HostSessionRequested)
        .effects
        .is_empty());
    let transition = open_sector(&mut workspace, sector_with_anchors(false));
    assert!(transition
        .effects
        .iter()
        .any(|effect| matches!(effect, WorkspaceEffect::StartHost(_))));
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
