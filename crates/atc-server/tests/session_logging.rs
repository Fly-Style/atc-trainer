//! Functional verification of per-session file logging across position lifecycle,
//! instructor/student commands, and simulator phase transitions.

use std::path::Path;
use std::time::Duration;

use atc_server::sim::{step_session, SIM_TICK_SECS};
use atc_shared::aircraft::{MovementMode, PhysicalAircraftState, TurnDirection};
use atc_shared::fixtures::{base_aircraft, ground_anchor};
use atc_shared::ground::{AnchorCapability, GroundState};
use atc_shared::ids::{AircraftId, AtcCallsign, SessionId};
use atc_shared::protocol::{
    CreateSessionRequest, CreateSessionResponse, ServerEvent, StudentAircraftChanges,
    StudentCommand, TrainerCommand,
};
use atc_shared::role::StudentPositionType;
use atc_shared::session::AtcPosition;
use atc_test_support::client::{
    connect_and_drain, next_server_event, send_student_command, send_trainer_command, TestClient,
};
use atc_test_support::fixtures::{base_config, TEST_TRAINER_HASH};
use atc_test_support::server::TestServer;
use tokio::time::{sleep, Instant};

const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;

async fn read_log_until(log_dir: &Path, needle: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(entries) = std::fs::read_dir(log_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("log") {
                    if let Ok(contents) = std::fs::read_to_string(&path) {
                        if contents.contains(needle) {
                            return contents;
                        }
                    }
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for session log line containing {needle:?} in {}",
            log_dir.display()
        );
        sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn session_log_records_header_positions_actor_commands_and_phase_transitions() {
    let server = TestServer::start(base_config()).await;
    let log_dir = server
        .log_dir
        .as_ref()
        .expect("TestServer creates a temporary log_dir")
        .path()
        .to_path_buf();
    let mut trainer_client = TestClient::new(server.http_base(), server.ws_base());
    let mut student_client = TestClient::new(server.http_base(), server.ws_base());

    let trainer = trainer_client
        .trainer_login(TEST_TRAINER_HASH)
        .await
        .unwrap();

    let mut dep = base_aircraft("ac_log_1", "AUI101", 0.0, 0.0);
    dep.physical = PhysicalAircraftState {
        movement_mode: MovementMode::Holding,
        ground_state: GroundState::DepReady,
        ..PhysicalAircraftState::parked_at(0.0, 0.0, 0.0)
    };

    let anchors = vec![
        ground_anchor(
            "RWY-36-TORA",
            0.0,
            0.0,
            vec![AnchorCapability::Taxi, AnchorCapability::Tora],
        ),
        ground_anchor(
            "RWY-36-TDZ",
            300.0 / METRES_PER_DEGREE,
            0.0,
            vec![AnchorCapability::Tdz],
        ),
        ground_anchor(
            "RWY-18-TDZ",
            2_700.0 / METRES_PER_DEGREE,
            0.0,
            vec![AnchorCapability::Tdz],
        ),
    ];

    let created: CreateSessionResponse = trainer_client
        .http
        .post(format!("{}/api/v1/sessions", trainer_client.http_base))
        .bearer_auth(trainer.trainer_token.as_str())
        .json(&CreateSessionRequest {
            name: "Log Verification".into(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("UKBB".into()),
            active_runway: Some("36".into()),
            metar: None,
            initial_aircraft: vec![dep],
            ground_anchors: anchors,
            atc_positions: vec![AtcPosition {
                callsign: AtcCallsign::new("UKBB_TWR"),
                frequency_mhz: "118.100".into(),
            }],
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let sid = created.session.session_id.as_str().to_owned();
    let _position = trainer_client
        .create_student_position(&sid, StudentPositionType::Twr)
        .await
        .unwrap();
    let joined = student_client
        .join_student(created.session.session_hash.as_str())
        .await
        .unwrap();
    trainer_client.start_session(&sid).await.unwrap();

    let mut trainer_ws =
        connect_and_drain(&trainer_client, trainer.trainer_token.as_str(), &sid).await;
    let mut student_ws =
        connect_and_drain(&student_client, joined.student_token.as_str(), &sid).await;

    // Student activates TWR position, assumes aircraft, and sets a scratchpad mark.
    send_student_command(
        &mut student_ws,
        &sid,
        "set_pos",
        StudentCommand::SelectPosition {
            callsign: AtcCallsign::new("UKBB_TWR"),
        },
    )
    .await;
    assert!(matches!(
        next_server_event(&mut student_ws, Duration::from_secs(3)).await,
        ServerEvent::SessionUpdated(_)
    ));

    send_student_command(
        &mut student_ws,
        &sid,
        "assume_1",
        StudentCommand::AssumeAircraft {
            aircraft_id: AircraftId::new("ac_log_1"),
        },
    )
    .await;
    assert!(matches!(
        next_server_event(&mut student_ws, Duration::from_secs(3)).await,
        ServerEvent::AircraftUpdated(_)
    ));

    send_student_command(
        &mut student_ws,
        &sid,
        "mark_1",
        StudentCommand::UpdateAircraft {
            aircraft_id: AircraftId::new("ac_log_1"),
            changes: StudentAircraftChanges {
                scratchpad: Some(Some("CLRD".into())),
                ..StudentAircraftChanges::default()
            },
        },
    )
    .await;
    assert!(matches!(
        next_server_event(&mut student_ws, Duration::from_secs(3)).await,
        ServerEvent::AircraftUpdated(_)
    ));

    // Instructor clears takeoff -> immediate command phase transition.
    send_trainer_command(
        &mut trainer_ws,
        &sid,
        "takeoff_1",
        TrainerCommand::Takeoff {
            aircraft_id: AircraftId::new("ac_log_1"),
        },
    )
    .await;
    let mut saw_takeoff_update = false;
    for _ in 0..5 {
        if let ServerEvent::AircraftUpdated(payload) =
            next_server_event(&mut trainer_ws, Duration::from_secs(3)).await
        {
            if payload.aircraft.physical.runway_clearance.is_some() {
                saw_takeoff_update = true;
                break;
            }
        }
    }
    assert!(saw_takeoff_update, "takeoff update not observed");

    // Step the simulation deterministically until airborne so [SIM] STATE transitions log.
    let session_arc = server
        .state
        .registry
        .get(&SessionId::new(sid.as_str()))
        .expect("session record");
    let mut airborne = false;
    for _ in 0..80 {
        let mut rec = session_arc.lock().unwrap();
        let _ = step_session(&mut rec, SIM_TICK_SECS);
        if rec.aircraft[0].physical.movement_mode == MovementMode::Airborne {
            airborne = true;
            break;
        }
    }
    assert!(airborne, "aircraft never lifted off during simulation");

    // Instructor assigns a heading once airborne.
    send_trainer_command(
        &mut trainer_ws,
        &sid,
        "hdg_1",
        TrainerCommand::AssignHeading {
            aircraft_id: AircraftId::new("ac_log_1"),
            heading_deg: 90,
            turn_direction: TurnDirection::Shortest,
        },
    )
    .await;

    // Wait for background log writer to flush the final instructor command line.
    let log_text = read_log_until(&log_dir, "090").await;

    // Session header
    assert!(
        log_text.contains("=== ATC TRAINER SESSION LOG ==="),
        "missing header:\n{log_text}"
    );
    assert!(
        log_text.contains(&format!("Session:  {sid} · \"Log Verification\"")),
        "missing session line:\n{log_text}"
    );
    assert!(
        log_text.contains("Airport:  UKBB") && log_text.contains("Active RWY 36"),
        "missing airport/runway metadata:\n{log_text}"
    );

    // Position events
    assert!(
        log_text.contains("[ I ] POS    Student position opened (TWR)"),
        "missing opened position event:\n{log_text}"
    );
    assert!(
        log_text.contains("[ S ] POS    Student joined TWR"),
        "missing joined position event:\n{log_text}"
    );
    assert!(
        log_text.contains("[ S ] POS    Student connected"),
        "missing connected position event:\n{log_text}"
    );
    assert!(
        log_text.contains("[ S ] POS    Active position set to UKBB_TWR (118.100 MHz, TWR)"),
        "missing active position event:\n{log_text}"
    );

    // Actor-attributed commands
    assert!(
        log_text.contains("[ S ] CMD    AUI101"),
        "missing student command attribution:\n{log_text}"
    );
    assert!(
        log_text.contains("[ I ] CMD    AUI101"),
        "missing instructor command attribution:\n{log_text}"
    );

    // Phase transitions with telemetry
    assert!(
        log_text.contains("[ I ] STATE  AUI101   Aircraft state changed:"),
        "missing instructor-triggered state transition:\n{log_text}"
    );
    assert!(
        log_text.contains("[SIM] STATE  AUI101   Aircraft state changed:")
            && log_text.contains("-> Airborne (Takeoff)"),
        "missing simulator takeoff-to-airborne phase transition:\n{log_text}"
    );
}
