use std::fs;
use std::path::Path;
use std::time::Duration;

use atc_client::core::lists::EditableListCell;
use atc_client::core::student_menu::StudentMenuAction;
use atc_client::core::traffic;
use atc_client::core::workspace::{WorkspaceConfig, WorkspaceEffect, WorkspaceIntent, WorkspaceState};
use atc_client::core::CachedSession;
use atc_client::host;
use atc_client::sector::{self, ScenarioResolveError};
use atc_client::{core::session::matches_sector, transport::session as transport_session};
use atc_shared::aircraft::{LabelControlState, MovementMode, StudentStatus};
use atc_shared::ground::GroundState;
use atc_shared::ids::AircraftId;
use atc_shared::protocol::{
    ClientEvent, ServerEvent, StudentAircraftChanges, StudentCommand, StudentCommandEnvelope,
    TrainerCommand, TrainerCommandEnvelope,
};
use atc_shared::role::Role;
use atc_shared::scenario::{ScenarioFile, ScenarioValidationError, StandLookupError};
use atc_shared::session::SessionState;
use gpui::{point, px};

fn write_synthetic_coast_sector(root: &Path) -> std::path::PathBuf {
    let manifest = root.join("COAST.isc");
    let include = root.join("Include");
    fs::create_dir_all(&include).unwrap();
    fs::write(&manifest, "[GEO]\nF;zzab.geo\nF;zzxy.geo\n").unwrap();
    fs::write(
        include.join("zzab.geo"),
        "-34.000;-72.000;-33.990;-71.990;RUNWAY;\n",
    )
    .unwrap();
    fs::write(
        include.join("zzxy.geo"),
        "-33.000;-71.000;-32.990;-70.990;RUNWAY;\n",
    )
    .unwrap();
    // Stands 100 and 102 are unique; stand 3 appears on two aprons to test disambiguation.
    fs::write(
        include.join("zzxy.gts"),
        concat!(
            "100;ZZXY;-32.996;-70.995;\n",
            "102;ZZXY;-32.996;-70.993;\n",
            "3;ZZXY;-32.994;-70.996;\n",
            "3;ZZXY;-32.993;-70.994;\n",
        ),
    )
    .unwrap();
    let anchors = root.join("anchors");
    fs::create_dir_all(&anchors).unwrap();
    fs::write(
        anchors.join("ZZXY.toml"),
        "[[anchors]]\nid = \"PB-100\"\nlat = -32.9958\nlon = -70.995\ncapabilities = [\"PUSHBACK_FACING_180\"]\n",
    )
    .unwrap();
    manifest
}

fn write_other_sector(root: &Path) -> std::path::PathBuf {
    let manifest = root.join("OTHER.isc");
    let include = root.join("Include");
    fs::create_dir_all(&include).unwrap();
    fs::write(&manifest, "[GEO]\nF;zzop.geo\n").unwrap();
    fs::write(
        include.join("zzop.geo"),
        "40.000;-3.000;40.010;-2.990;RUNWAY;\n",
    )
    .unwrap();
    manifest
}

const SYNTHETIC_SCENARIO_TOML: &str = r#"
scenario_id = "coast_zzxy_gnd"
name = "Coast Ground"
sector = "COAST"
airport = "ZZXY"
student_position_type = "gnd"
initial_active_runway = "18"
metar = "ZZXY 171200Z 18008KT 9999 FEW025 20/12 Q1015"

[[aircraft]]
aircraft_id = "ac_001"
callsign = "CST101"
aircraft_type = "B738"
wake_turbulence = "M"

[aircraft.flight_plan]
flight_rules = "ifr"
departure_airfield = "ZZXY"
destination_airfield = "ZZAB"
cruise_altitude_ft = 34000
route = "DCT"

[aircraft.physical]
ground_state = "new"
stand = "100"
heading_deg = 180.0
movement_mode = "parked"
squawk_mode = "standby"

[aircraft.student]
label_control = "assumed"
status = "cleared"
assigned_runway = "18"

[[aircraft]]
aircraft_id = "ac_002"
callsign = "CST202"
aircraft_type = "A320"
wake_turbulence = "M"

[aircraft.flight_plan]
flight_rules = "ifr"
departure_airfield = "ZZXY"
destination_airfield = "ZZCD"

[aircraft.physical]
ground_state = "new"
stand = "102"
heading_deg = 180.0
movement_mode = "parked"
squawk_mode = "standby"

[aircraft.student]
label_control = "free"
status = "none"

[[aircraft]]
aircraft_id = "ac_003"
callsign = "CST303"
aircraft_type = "C172"
wake_turbulence = "L"

[aircraft.flight_plan]
flight_rules = "vfr"
departure_airfield = "ZZXY"
destination_airfield = "ZZEF"

[aircraft.physical]
ground_state = "new"
lat = -32.994
lon = -70.996
stand = "3"
heading_deg = 90.0
movement_mode = "parked"
squawk_mode = "standby"

[aircraft.student]
label_control = "transferred"
status = "pushback"
assigned_runway = "18"
"#;

async fn recv_initial_session(
    ws: &mut atc_client::transport::ws::WsSession,
    expected_role: Role,
) -> CachedSession {
    let hello = tokio::time::timeout(Duration::from_secs(3), ws.events.recv())
        .await
        .expect("timed out waiting for Hello");
    match hello {
        Some(ServerEvent::Hello(payload)) => assert_eq!(payload.role, expected_role),
        other => panic!("expected Hello for {expected_role:?}, got {other:?}"),
    }

    let snapshot = tokio::time::timeout(Duration::from_secs(3), ws.events.recv())
        .await
        .expect("timed out waiting for initial SessionState");
    let Some(ServerEvent::SessionState(state)) = snapshot else {
        panic!("expected initial SessionState snapshot, got {snapshot:?}");
    };
    CachedSession::from_snapshot(*state)
}

#[expect(
    clippy::too_many_lines,
    reason = "Exercise the full instructor and student session with one shared setup."
)]
#[tokio::test]
async fn instructor_and_student_sync_synthetic_scenario_and_render_matching_traffic() {
    // Instructor has a local sector and a TOML scenario file.
    let instructor_dir = tempfile::tempdir().unwrap();
    let instructor_manifest = write_synthetic_coast_sector(instructor_dir.path());
    let scenario_path = instructor_dir.path().join("coast-zzxy.toml");
    fs::write(&scenario_path, SYNTHETIC_SCENARIO_TOML).unwrap();

    // Student has an independent local copy of the same sector and NO scenario file.
    let student_dir = tempfile::tempdir().unwrap();
    let student_manifest = write_synthetic_coast_sector(student_dir.path());

    // 1. Instructor loads sector, parses & resolves scenario (unique stands + explicit lat/lon).
    let instructor_sector = sector::load(&instructor_manifest).unwrap();
    let scenario = ScenarioFile::from_path(&scenario_path).unwrap();
    let (instructor_airport_idx, resolved) = instructor_sector.resolve_scenario(&scenario).unwrap();
    assert_eq!(instructor_airport_idx, 1);
    assert_eq!(
        instructor_sector.airports[instructor_airport_idx].id,
        "ZZXY"
    );
    assert_eq!(resolved.airport_icao, "ZZXY");
    assert_eq!(resolved.aircraft.len(), 3);
    assert_eq!(resolved.aircraft[0].physical.lat_deg, -32.996);
    assert_eq!(resolved.aircraft[0].physical.lon_deg, -70.995);
    assert_eq!(
        resolved.aircraft[0].physical.stand_label.as_deref(),
        Some("100")
    );
    assert_eq!(resolved.aircraft[2].physical.lat_deg, -32.994);
    assert_eq!(resolved.aircraft[2].physical.lon_deg, -70.996);
    assert_eq!(
        resolved.aircraft[2].physical.stand_label.as_deref(),
        Some("3")
    );
    assert_eq!(
        resolved.aircraft[0].physical.movement_mode,
        MovementMode::Parked
    );
    assert_eq!(resolved.aircraft[0].student.status, StudentStatus::Cleared);
    assert_eq!(
        resolved.aircraft[0].student.label_control,
        LabelControlState::Assumed
    );

    // 2. Instructor starts in-app host and connects to the live WebSocket stream.
    let info = host::spawn(
        instructor_sector.identity.clone(),
        Some(resolved.clone()),
        atc_shared::session::SessionCatalog {
            anchors: instructor_sector.airports[instructor_airport_idx]
                .ground_anchors()
                .unwrap(),
            atc_positions: instructor_sector.atc_positions.clone(),
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
        },
    )
    .unwrap()
    .await
    .unwrap()
    .unwrap();

    let mut instructor_ws = transport_session::connect_ws(
        info.address.clone(),
        info.trainer_token.as_str().to_owned(),
        info.session_id.clone(),
    )
    .await
    .unwrap();
    let instructor_session = recv_initial_session(&mut instructor_ws, Role::Trainer).await;

    // 3. Student joins over HTTP, verifies local sector identity, and connects over WebSocket.
    let student_sector = sector::load(&student_manifest).unwrap();
    let normalized_address = transport_session::host_address(&info.address).unwrap();
    let admission = transport_session::join(normalized_address.clone(), info.join_string.clone())
        .await
        .unwrap();
    assert!(matches_sector(&admission, Some(&student_sector.identity)));
    assert_eq!(admission.airport_icao.as_deref(), Some("ZZXY"));

    let mut student_ws = transport_session::connect_ws(
        normalized_address.clone(),
        admission.student_token.as_str().to_owned(),
        admission.session_id.clone(),
    )
    .await
    .unwrap();
    let student_session = recv_initial_session(&mut student_ws, Role::Student).await;

    // 4. Both instructor and student hold identical canonical session state and auto-select ZZXY.
    assert_eq!(
        instructor_session.state.airport_icao.as_deref(),
        Some("ZZXY")
    );
    assert_eq!(student_session.state.airport_icao.as_deref(), Some("ZZXY"));
    assert_eq!(instructor_session.state.name, resolved.name);
    assert_eq!(student_session.state.name, resolved.name);
    assert_eq!(
        instructor_session.state.active_runway,
        resolved.initial_active_runway
    );
    assert_eq!(
        student_session.state.active_runway,
        resolved.initial_active_runway
    );
    assert_eq!(instructor_session.state.metar, resolved.metar);
    assert_eq!(student_session.state.metar, resolved.metar);
    assert_eq!(instructor_session.state.aircraft, resolved.aircraft);
    assert_eq!(student_session.state.aircraft, resolved.aircraft);

    let (student_airport_idx, student_airport) = student_sector
        .find_airport(student_session.state.airport_icao.as_deref().unwrap())
        .expect("student sector should contain ZZXY");
    assert_eq!(student_airport_idx, 1);

    // 5. Traffic projection, airport filtering, 2-line labels, and colors match on both sides.
    let instructor_visibility = atc_client::core::visibility::AircraftVisibilityPolicy::all();
    let student_visibility = atc_client::core::visibility::AircraftVisibilityPolicy::surface();
    let instructor_other_airport = &instructor_sector.airports[0];
    let student_other_airport = &student_sector.airports[0];
    assert_eq!(
        traffic::build_render_items(
            instructor_session.state.airport_icao.as_deref(),
            instructor_other_airport,
            &instructor_session.state.aircraft,
            instructor_visibility,
        )
        .count(),
        0
    );
    assert_eq!(
        traffic::build_render_items(
            student_session.state.airport_icao.as_deref(),
            student_other_airport,
            &student_session.state.aircraft,
            student_visibility,
        )
        .count(),
        0
    );

    let instructor_airport = &instructor_sector.airports[instructor_airport_idx];
    let instructor_items: Vec<_> = traffic::build_render_items(
        instructor_session.state.airport_icao.as_deref(),
        instructor_airport,
        &instructor_session.state.aircraft,
        instructor_visibility,
    )
    .collect();
    let student_items: Vec<_> = traffic::build_render_items(
        student_session.state.airport_icao.as_deref(),
        student_airport,
        &student_session.state.aircraft,
        student_visibility,
    )
    .collect();

    assert_eq!(instructor_items.len(), 3);
    assert_eq!(student_items.len(), 3);
    for (inst, stud) in instructor_items.iter().zip(&student_items) {
        assert_eq!(inst.position_m, stud.position_m);
        assert_eq!(inst.accent_rgb, stud.accent_rgb);
        assert_eq!(expanded_lines(inst), expanded_lines(stud));
    }

    let stand_100 = instructor_airport
        .stands
        .iter()
        .find(|s| s.name == "100")
        .unwrap();
    let stand_102 = instructor_airport
        .stands
        .iter()
        .find(|s| s.name == "102")
        .unwrap();
    assert_eq!(student_items[0].position_m, stand_100.position);
    assert_eq!(student_items[1].position_m, stand_102.position);
    assert_eq!(
        student_items[2].position_m,
        student_airport.project_geo(-32.994, -70.996)
    );

    assert_eq!(
        expanded_lines(&student_items[0]),
        ("CST101 B738/M".to_owned(), "ZZAB 18 · CLR".to_owned())
    );
    assert_eq!(
        expanded_lines(&student_items[1]),
        ("CST202 A320/M".to_owned(), "ZZCD".to_owned())
    );
    assert_eq!(
        expanded_lines(&student_items[2]),
        ("CST303 C172/L".to_owned(), "ZZEF 18 · PUSH".to_owned())
    );
    assert_ne!(student_items[0].accent_rgb, student_items[1].accent_rgb);
    assert_ne!(student_items[0].accent_rgb, student_items[2].accent_rgb);
    assert_ne!(student_items[1].accent_rgb, student_items[2].accent_rgb);

    // 6. Zero uncommanded movement while idle on both instructor and student streams.
    assert!(
        tokio::time::timeout(Duration::from_millis(250), instructor_ws.events.recv())
            .await
            .is_err(),
        "instructor stream should stay idle without commands"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(250), student_ws.events.recv())
            .await
            .is_err(),
        "student stream should stay idle without commands"
    );

    let polled: SessionState = reqwest::Client::new()
        .get(format!(
            "{normalized_address}/api/v1/sessions/{}",
            admission.session_id
        ))
        .bearer_auth(admission.student_token.as_str())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(polled.aircraft, resolved.aircraft);

    // The embedded host must authorize pushback using the parsed airport catalog.
    let aircraft = &resolved.aircraft[0];
    for command in [
        TrainerCommand::MarkClearanceReceived {
            aircraft_id: aircraft.aircraft_id.clone(),
        },
        TrainerCommand::StartPushback {
            aircraft_id: aircraft.aircraft_id.clone(),
            anchor_id: "pb-100".into(),
            facing_deg: 180,
            with_startup: true,
        },
    ] {
        instructor_ws
            .commands
            .send(ClientEvent::TrainerCommand(TrainerCommandEnvelope {
                correlation_id: "ground-startup".into(),
                command,
            }))
            .unwrap();
    }
    for ground_state in [GroundState::Cleared, GroundState::Pushback] {
        for ws in [&mut instructor_ws, &mut student_ws] {
            let event = tokio::time::timeout(Duration::from_secs(3), ws.events.recv())
                .await
                .unwrap();
            assert!(
                matches!(event, Some(ServerEvent::AircraftUpdated(update))
                if update.aircraft.physical.ground_state == ground_state
                    && update.aircraft.student == aircraft.student
                    && (ground_state != GroundState::Pushback
                        || update.aircraft.physical.active_pushback.as_ref().is_some_and(|plan|
                            plan.anchor_id.as_str() == "PB-100" && plan.facing_deg == 180
                        ))),
                "{ground_state:?}"
            );
        }
    }

    drop(student_ws);
    drop(instructor_ws);
}

#[tokio::test]
async fn scenario_resolution_and_student_join_report_clear_errors_on_mismatch_and_ambiguous_stand()
{
    let dir = tempfile::tempdir().unwrap();
    let coast_sector =
        sector::load(&write_synthetic_coast_sector(&dir.path().join("coast"))).unwrap();
    let other_sector = sector::load(&write_other_sector(&dir.path().join("other"))).unwrap();

    // Sector mismatch.
    let mut wrong_sector = ScenarioFile::from_toml_str(SYNTHETIC_SCENARIO_TOML).unwrap();
    wrong_sector.sector = "OTHER".into();
    let err = coast_sector.resolve_scenario(&wrong_sector).unwrap_err();
    assert!(
        matches!(
            &err,
            ScenarioResolveError::SectorMismatch { required, open }
            if required == "OTHER" && open == "COAST"
        ),
        "{err}"
    );

    // Missing airport (must never fall back to any built-in or other airport).
    let mut missing_airport = ScenarioFile::from_toml_str(SYNTHETIC_SCENARIO_TOML).unwrap();
    missing_airport.airport = "ZZZZ".into();
    let err = coast_sector.resolve_scenario(&missing_airport).unwrap_err();
    assert!(
        matches!(
            &err,
            ScenarioResolveError::MissingAirport { airport, sector }
            if airport == "ZZZZ" && sector == "COAST"
        ),
        "{err}"
    );

    // Ambiguous stand without explicit lat/lon.
    let mut ambiguous_stand = ScenarioFile::from_toml_str(SYNTHETIC_SCENARIO_TOML).unwrap();
    ambiguous_stand.aircraft[2].physical.lat = None;
    ambiguous_stand.aircraft[2].physical.lon = None;
    let err = coast_sector.resolve_scenario(&ambiguous_stand).unwrap_err();
    assert!(
        matches!(
            &err,
            ScenarioResolveError::Validation(ScenarioValidationError::StandLookup {
                aircraft_id,
                source: StandLookupError::Ambiguous { stand, count: 2 },
            }) if aircraft_id == "ac_003" && stand == "3"
        ),
        "{err}"
    );
    assert!(err.to_string().contains("\"3\""), "{err}");

    // Unknown stand without explicit lat/lon.
    let mut missing_stand = ScenarioFile::from_toml_str(SYNTHETIC_SCENARIO_TOML).unwrap();
    missing_stand.aircraft[0].physical.stand = Some("999".into());
    let err = coast_sector.resolve_scenario(&missing_stand).unwrap_err();
    assert!(
        matches!(
            &err,
            ScenarioResolveError::Validation(ScenarioValidationError::StandLookup {
                aircraft_id,
                source: StandLookupError::NotFound { stand },
            }) if aircraft_id == "ac_001" && stand == "999"
        ),
        "{err}"
    );

    // Student with mismatched local sector is rejected locally before connecting WS,
    // and can switch to the matching sector without rejoining.
    let valid_scenario = ScenarioFile::from_toml_str(SYNTHETIC_SCENARIO_TOML).unwrap();
    let (airport_idx, resolved) = coast_sector.resolve_scenario(&valid_scenario).unwrap();
    let info = host::spawn(
        coast_sector.identity.clone(),
        Some(resolved),
        atc_shared::session::SessionCatalog {
            anchors: coast_sector.airports[airport_idx].ground_anchors().unwrap(),
            atc_positions: coast_sector.atc_positions.clone(),
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
        },
    )
    .unwrap()
    .await
    .unwrap()
    .unwrap();
    let admission = transport_session::join(info.address, info.join_string)
        .await
        .unwrap();
    assert!(!matches_sector(&admission, Some(&other_sector.identity)));
    assert!(matches_sector(&admission, Some(&coast_sector.identity)));
}

#[tokio::test]
async fn student_map_mark_editor_emits_update_command_and_syncs_to_instructor_over_websocket() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = write_synthetic_coast_sector(dir.path());
    let sector = sector::load(&manifest).unwrap();
    let scenario_file = ScenarioFile::from_toml_str(SYNTHETIC_SCENARIO_TOML).unwrap();
    let (airport_idx, resolved) = sector.resolve_scenario(&scenario_file).unwrap();
    let initial_physical = resolved.aircraft[0].physical.clone();

    let info = host::spawn(
        sector.identity.clone(),
        Some(resolved),
        atc_shared::session::SessionCatalog {
            anchors: sector.airports[airport_idx].ground_anchors().unwrap(),
            atc_positions: sector.atc_positions.clone(),
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
        },
    )
    .unwrap()
    .await
    .unwrap()
    .unwrap();

    let normalized_address = transport_session::host_address(&info.address).unwrap();
    let mut instructor_ws = transport_session::connect_ws(
        normalized_address.clone(),
        info.trainer_token.as_str().to_owned(),
        info.session_id.clone(),
    )
    .await
    .unwrap();
    let _ = recv_initial_session(&mut instructor_ws, Role::Trainer).await;

    let admission = transport_session::join(normalized_address.clone(), info.join_string.clone())
        .await
        .unwrap();
    let mut student_ws = transport_session::connect_ws(
        normalized_address.clone(),
        admission.student_token.as_str().to_owned(),
        admission.session_id.clone(),
    )
    .await
    .unwrap();
    let student_snapshot = recv_initial_session(&mut student_ws, Role::Student).await;

    // Drive the real student WorkspaceState through Position Login and map mark editing.
    let mut student_workspace = WorkspaceState::new(WorkspaceConfig::default());
    student_workspace.apply(WorkspaceIntent::StartSectorLoad(manifest.clone()));
    student_workspace.apply(WorkspaceIntent::SectorLoaded {
        file_name: "COAST.isc".into(),
        result: Ok(Box::new(sector::load(&manifest).unwrap())),
    });
    student_workspace.apply(WorkspaceIntent::ShowJoinForm);
    student_workspace.apply(WorkspaceIntent::SubmitJoin {
        address_result: Ok(normalized_address),
        raw_invitation: info.join_string,
    });
    student_workspace.apply(WorkspaceIntent::JoinCompleted {
        address: info.address,
        result: Ok(Box::new(admission)),
    });
    student_workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(
        ServerEvent::SessionState(Box::new(student_snapshot.state)),
    )));

    // Confirm position login over the live WebSocket.
    let login_transition = student_workspace.apply(WorkspaceIntent::ConfirmPositionLogin);
    let login_cmd = login_transition
        .effects
        .into_iter()
        .find_map(|effect| match effect {
            WorkspaceEffect::SendStudentCommand(cmd) => Some(*cmd),
            _ => None,
        })
        .expect("ConfirmPositionLogin emits SelectPosition");
    student_ws
        .commands
        .send(ClientEvent::StudentCommand(StudentCommandEnvelope {
            correlation_id: "login-1".into(),
            command: login_cmd,
        }))
        .unwrap();
    for (is_student, ws) in [(false, &mut instructor_ws), (true, &mut student_ws)] {
        let ev = tokio::time::timeout(Duration::from_secs(3), ws.events.recv())
            .await
            .unwrap()
            .unwrap();
        if is_student {
            student_workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(ev)));
        }
    }

    // Student right-clicks Assumed aircraft ac_001 on map and updates RMK + STS via map editor.
    student_workspace.apply(WorkspaceIntent::OpenAircraftMenu {
        aircraft_id: Some(AircraftId::new("ac_001")),
        anchor: point(px(150.0), px(150.0)),
    });
    student_workspace.apply(WorkspaceIntent::ChooseStudentMenuAction(
        StudentMenuAction::ToggleMarkEditor(EditableListCell::Remarks),
    ));
    let rmk_transition = student_workspace.apply(WorkspaceIntent::SubmitListCellInput(" HP B ".into()));
    let rmk_cmd = rmk_transition
        .effects
        .into_iter()
        .find_map(|effect| match effect {
            WorkspaceEffect::SendStudentCommand(cmd) => Some(*cmd),
            _ => None,
        })
        .expect("map RMK editor emits StudentCommand::UpdateAircraft");
    assert!(matches!(
        &rmk_cmd,
        StudentCommand::UpdateAircraft { aircraft_id, changes }
            if aircraft_id == &AircraftId::new("ac_001")
                && changes.scratchpad.as_ref().and_then(|v| v.as_deref()) == Some("HP B")
    ));
    student_ws
        .commands
        .send(ClientEvent::StudentCommand(StudentCommandEnvelope {
            correlation_id: "map-rmk-1".into(),
            command: rmk_cmd,
        }))
        .unwrap();

    for (is_student, ws) in [(false, &mut instructor_ws), (true, &mut student_ws)] {
        let ev = tokio::time::timeout(Duration::from_secs(3), ws.events.recv())
            .await
            .unwrap()
            .unwrap();
        let ServerEvent::AircraftUpdated(updated) = &ev else {
            panic!("expected AircraftUpdated on live WS, got {ev:?}");
        };
        assert_eq!(updated.aircraft.student.scratchpad.as_deref(), Some("HP B"));
        assert_eq!(updated.aircraft.physical, initial_physical);
        if is_student {
            student_workspace.apply(WorkspaceIntent::ServerEventReceived(Box::new(ev)));
        }
    }

    // Rejected edit (updating Free aircraft ac_002) returns CommandRejected without broadcasting to instructor.
    student_ws
        .commands
        .send(ClientEvent::StudentCommand(StudentCommandEnvelope {
            correlation_id: "rej-free-1".into(),
            command: StudentCommand::UpdateAircraft {
                aircraft_id: AircraftId::new("ac_002"),
                changes: StudentAircraftChanges {
                    status: Some(StudentStatus::DepReady),
                    ..StudentAircraftChanges::default()
                },
            },
        }))
        .unwrap();
    let rej = tokio::time::timeout(Duration::from_secs(3), student_ws.events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        rej,
        ServerEvent::CommandRejected(payload)
            if payload.correlation_id == "rej-free-1" && payload.code == "forbidden"
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(150), instructor_ws.events.recv())
            .await
            .is_err(),
        "rejected student edit must not broadcast to instructor"
    );
}

fn expanded_lines(item: &traffic::TrafficRenderItem<'_>) -> (String, String) {
    let label = item.label(true, atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT);
    let row = |index: usize| {
        label
            .rows
            .get(index)
            .map(|row| row.text.clone())
            .unwrap_or_default()
    };
    (row(0), row(1))
}
