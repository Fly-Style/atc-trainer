use std::path::Path;
use std::time::Duration;

use atc_server::sim::{step_session, SIM_TICK_SECS};
use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, MovementMode, PhysicalAircraftState,
    SquawkMode, StudentAircraftState, TurnDirection, WakeTurbulenceCategory,
};
use atc_shared::ground::{AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState};
use atc_shared::ids::{AircraftId, AtcCallsign, GroundAnchorId};
use atc_shared::protocol::{
    CreateSessionRequest, CreateSessionResponse, ServerEvent, StudentCommand, TrainerCommand,
    WsEnvelope,
};
use atc_shared::role::StudentPositionType;
use atc_shared::session::AtcPosition;
use atc_test_support::client::{next_ws_text, TestClient, WsStream};
use atc_test_support::fixtures::{base_config, TEST_TRAINER_HASH};
use atc_test_support::server::TestServer;
use futures_util::SinkExt;
use serde_json::json;
use tokio::time::timeout;

const TORA_36R: (f64, f64) = (50.323_0, 30.906_0);
const TDZ_36R: (f64, f64) = (50.326_0, 30.906_0);
const TDZ_18L: (f64, f64) = (50.356_8, 30.906_0);

const AIRPORT_UKBB: &str = "UKBB";
const POSITION_UKBB_TWR: &str = "UKBB_TWR";
const RUNWAY_36R: &str = "36R";
const RUNWAY_36L: &str = "36L";
const AC_DEP_ID: &str = "ac_dep";
const AC_PARKED_ID: &str = "ac_parked";
const CALLSIGN_DEP: &str = "AUI101";
const CALLSIGN_PARKED: &str = "WZZ202";
const ACTION_SIM_TICK: &str = "sim_tick";
const LOG_ACTION_SIM_TICK: &str = "action=sim_tick";
const LOG_EVENT_POSITION_TRACK: &str = "event=position_track";
const SAMPLE_SENT_AT: &str = "2026-12-12T12:00:00Z";
const TYPE_TRAINER_COMMAND: &str = "trainer_command";
const TYPE_STUDENT_COMMAND: &str = "student_command";

fn anchor(id: &str, (lat_deg, lon_deg): (f64, f64), caps: Vec<AnchorCapability>) -> GroundAnchor {
    GroundAnchor {
        id: GroundAnchorId::new(id),
        lat_deg,
        lon_deg,
        speed_class: AnchorSpeedClass::Main,
        capabilities: caps,
    }
}

fn ukbb_runway_anchors() -> Vec<GroundAnchor> {
    vec![
        anchor("RWY-36R-TORA", TORA_36R, vec![AnchorCapability::Tora]),
        anchor("RWY-36R-TDZ", TDZ_36R, vec![AnchorCapability::Tdz]),
        anchor("RWY-18L-TDZ", TDZ_18L, vec![AnchorCapability::Tdz]),
    ]
}

fn departure_aircraft(id: &str, callsign: &str, ground_state: GroundState) -> AircraftState {
    AircraftState {
        aircraft_id: AircraftId::new(id),
        origin: AircraftOrigin::Scenario,
        callsign: callsign.into(),
        aircraft_type: "A320".into(),
        wake_turbulence: WakeTurbulenceCategory::Medium,
        flight_plan: FlightPlan {
            flight_rules: FlightRuleType::Ifr,
            departure_airfield: AIRPORT_UKBB.into(),
            destination_airfield: "UKLL".into(),
            alternate_airfield: None,
            cruise_altitude_ft: Some(12_000),
            route: String::new(),
            remarks: String::new(),
        },
        physical: PhysicalAircraftState {
            lat_deg: TORA_36R.0,
            lon_deg: TORA_36R.1,
            heading_deg: 360.0,
            altitude_ft: 0.0,
            ground_speed_kt: 0.0,
            air_speed_kt: None,
            vertical_speed_fpm: 0.0,
            movement_mode: if ground_state == GroundState::DepReady {
                MovementMode::Holding
            } else {
                MovementMode::Parked
            },
            squawk_mode: SquawkMode::Standby,
            squawk_code: None,
            stand_label: Some("A1".into()),
            ground_state,
            active_ground_route: Vec::new(),
            draft_ground_route: Vec::new(),
            active_pushback: None,
            active_ground_leg_speed_kt: None,
            auto_stopped_for_occupancy: false,
            runway_clearance: None,
            traffic_pattern: None,
            airborne_targets: None,
        },
        student: StudentAircraftState::default(),
        draft_path: None,
        active_path: None,
        revision: 1,
    }
}

async fn send_trainer_cmd(ws: &mut WsStream, session_id: &str, corr: &str, cmd: TrainerCommand) {
    let envelope = json!({
        "type": TYPE_TRAINER_COMMAND,
        "message_id": format!("msg_{corr}"),
        "session_id": session_id,
        "sent_at": SAMPLE_SENT_AT,
        "payload": {
            "type": TYPE_TRAINER_COMMAND,
            "correlation_id": corr,
            "command": cmd,
        }
    });
    ws.send(envelope.to_string().into())
        .await
        .expect("send trainer command");
}

async fn send_student_cmd(ws: &mut WsStream, session_id: &str, corr: &str, cmd: StudentCommand) {
    let envelope = json!({
        "type": TYPE_STUDENT_COMMAND,
        "message_id": format!("msg_{corr}"),
        "session_id": session_id,
        "sent_at": SAMPLE_SENT_AT,
        "payload": {
            "type": TYPE_STUDENT_COMMAND,
            "correlation_id": corr,
            "command": cmd,
        }
    });
    ws.send(envelope.to_string().into())
        .await
        .expect("send student command");
}

async fn read_event(ws: &mut WsStream) -> ServerEvent {
    let text = timeout(Duration::from_secs(5), next_ws_text(ws))
        .await
        .expect("timed out waiting for WebSocket event")
        .expect("WebSocket closed unexpectedly");
    serde_json::from_str::<WsEnvelope<ServerEvent>>(&text)
        .expect("valid server event")
        .payload
}

async fn drain_initial(ws: &mut WsStream) {
    let _ = read_event(ws).await;
    let _ = read_event(ws).await;
}

async fn recv_until_event<F>(ws: &mut WsStream, mut matches: F) -> ServerEvent
where
    F: FnMut(&ServerEvent) -> bool,
{
    timeout(Duration::from_secs(3), async {
        loop {
            let event = read_event(ws).await;
            if matches(&event) {
                return event;
            }
        }
    })
    .await
    .expect("timed out waiting for expected server event")
}

async fn wait_for_log_content<F>(path: &Path, predicate: F) -> String
where
    F: Fn(&str) -> bool,
{
    timeout(Duration::from_secs(2), async {
        loop {
            if let Ok(content) = std::fs::read_to_string(path) {
                if predicate(&content) {
                    return content;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        let current = std::fs::read_to_string(path).unwrap_or_default();
        panic!(
            "timed out waiting for expected log lines in {}:\n{current}",
            path.display()
        );
    })
}

#[tokio::test]
async fn session_log_records_start_active_position_commands_phase_changes_and_10s_tracks() {
    let srv = TestServer::start(base_config()).await;
    let mut trainer_client = TestClient::new(srv.http_base(), srv.ws_base());
    let mut student_client = TestClient::new(srv.http_base(), srv.ws_base());

    let login = trainer_client
        .trainer_login(TEST_TRAINER_HASH)
        .await
        .expect("trainer login");
    let create_req = CreateSessionRequest {
        name: "UKBB Tower Log Test".into(),
        sector_id: None,
        sector_name: None,
        airport_icao: Some(AIRPORT_UKBB.into()),
        active_runway: Some(RUNWAY_36R.into()),
        metar: None,
        ground_anchors: ukbb_runway_anchors(),
        atc_positions: vec![AtcPosition {
            callsign: AtcCallsign::new(POSITION_UKBB_TWR),
            frequency_mhz: "119.300".into(),
        }],
        traffic_patterns: Vec::new(),
        vfr_points: Vec::new(),
        initial_aircraft: vec![
            departure_aircraft(AC_DEP_ID, CALLSIGN_DEP, GroundState::DepReady),
            departure_aircraft(AC_PARKED_ID, CALLSIGN_PARKED, GroundState::New),
        ],
    };
    let created: CreateSessionResponse = trainer_client
        .http
        .post(format!("{}/api/v1/sessions", trainer_client.http_base))
        .bearer_auth(login.trainer_token.as_str())
        .json(&create_req)
        .send()
        .await
        .expect("create session")
        .error_for_status()
        .expect("201 created")
        .json()
        .await
        .expect("create response");

    let session_id = created.session.session_id.as_str().to_owned();
    let _pos = trainer_client
        .create_student_position(&session_id, StudentPositionType::Twr)
        .await
        .expect("create student position");
    let joined = student_client
        .join_student(created.session.session_hash.as_str())
        .await
        .expect("join student");
    trainer_client
        .start_session(&session_id)
        .await
        .expect("start session");

    let mut trainer_ws = trainer_client
        .connect_ws(login.trainer_token.as_str(), &session_id)
        .await
        .expect("trainer ws");
    let mut student_ws = student_client
        .connect_ws(joined.student_token.as_str(), &session_id)
        .await
        .expect("student ws");
    drain_initial(&mut trainer_ws).await;
    drain_initial(&mut student_ws).await;

    // Stop the background 1 Hz task so deterministic ticks control exact 10-second boundaries.
    let session_arc = srv
        .state
        .registry
        .get(&created.session.session_id)
        .expect("session record");
    let log_path = {
        let mut rec = session_arc.lock().expect("lock");
        if let Some(task) = rec.take_sim_task() {
            task.abort();
        }
        rec.log
            .file_path()
            .expect("TestServer configures a log directory")
            .to_path_buf()
    };

    assert_eq!(joined.position_type, StudentPositionType::Twr);

    // Student selects an active ATC position.
    send_student_cmd(
        &mut student_ws,
        &session_id,
        "c_pos",
        StudentCommand::SelectPosition {
            callsign: AtcCallsign::new(POSITION_UKBB_TWR),
        },
    )
    .await;
    let _ = recv_until_event(&mut trainer_ws, |ev| {
        matches!(ev, ServerEvent::SessionUpdated(_))
    })
    .await;

    // Instructor changes active runway, marks clearance on parked aircraft, and clears takeoff.
    send_trainer_cmd(
        &mut trainer_ws,
        &session_id,
        "c_rwy",
        TrainerCommand::SetActiveRunway {
            runway: RUNWAY_36L.into(),
        },
    )
    .await;
    let _ = recv_until_event(&mut trainer_ws, |ev| {
        matches!(ev, ServerEvent::SessionUpdated(_))
    })
    .await;

    send_trainer_cmd(
        &mut trainer_ws,
        &session_id,
        "c_clr",
        TrainerCommand::MarkClearanceReceived {
            aircraft_id: AircraftId::new(AC_PARKED_ID),
        },
    )
    .await;
    let _ = recv_until_event(&mut trainer_ws, |ev| {
        matches!(ev, ServerEvent::AircraftUpdated(ac) if ac.aircraft.aircraft_id.as_str() == AC_PARKED_ID)
    })
    .await;

    send_trainer_cmd(
        &mut trainer_ws,
        &session_id,
        "c_tkof",
        TrainerCommand::Takeoff {
            aircraft_id: AircraftId::new(AC_DEP_ID),
        },
    )
    .await;
    let _ = recv_until_event(&mut trainer_ws, |ev| {
        matches!(ev, ServerEvent::AircraftUpdated(ac) if ac.aircraft.aircraft_id.as_str() == AC_DEP_ID)
    })
    .await;

    // Step 9 seconds of 1 Hz simulation: 1 Hz broadcasts keep firing, but no 10s position track yet.
    {
        let mut rec = session_arc.lock().expect("lock");
        for _ in 0..9 {
            let emits = step_session(&mut rec, SIM_TICK_SECS);
            assert!(
                emits
                    .iter()
                    .any(|e| e.aircraft_id.as_str() == AC_DEP_ID && e.action == ACTION_SIM_TICK),
                "1 Hz simulation must continue emitting aircraft updates every second"
            );
        }
    }

    let after_9s = wait_for_log_content(&log_path, |c| {
        c.contains("action=takeoff") && c.contains("callsign=AUI101")
    })
    .await;
    assert!(
        !after_9s.contains(LOG_ACTION_SIM_TICK),
        "per-second sim_tick lines should not spam the session log"
    );
    assert!(
        !after_9s.contains(LOG_EVENT_POSITION_TRACK),
        "position_track must not fire before 10 seconds have elapsed"
    );

    // Tick 10 triggers the first 10-second position snapshot for EVERY aircraft (moving + parked).
    {
        let mut rec = session_arc.lock().expect("lock");
        let _ = step_session(&mut rec, SIM_TICK_SECS);
    }

    let after_10s = wait_for_log_content(&log_path, |c| {
        c.lines()
            .filter(|line| line.contains(LOG_EVENT_POSITION_TRACK))
            .count()
            == 2
    })
    .await;
    assert!(after_10s.contains("callsign=AUI101 event=position_track"));
    assert!(after_10s.contains("callsign=WZZ202 event=position_track phase=cleared/parked"));

    // Continue stepping until AUI101 lifts off into airborne flight (phase transitions logged)
    // and passes multiple 10-second boundaries.
    {
        let mut rec = session_arc.lock().expect("lock");
        for _ in 0..45 {
            let _ = step_session(&mut rec, SIM_TICK_SECS);
        }
    }

    // Issue airborne IFR vectoring commands and verify they appear in the log + next 10s track.
    send_trainer_cmd(
        &mut trainer_ws,
        &session_id,
        "c_hdg",
        TrainerCommand::AssignHeading {
            aircraft_id: AircraftId::new(AC_DEP_ID),
            heading_deg: 270,
            turn_direction: TurnDirection::Left,
        },
    )
    .await;
    let _ = recv_until_event(&mut trainer_ws, |ev| {
        matches!(ev, ServerEvent::AircraftUpdated(ac) if ac.aircraft.aircraft_id.as_str() == AC_DEP_ID)
    })
    .await;

    send_trainer_cmd(
        &mut trainer_ws,
        &session_id,
        "c_alt",
        TrainerCommand::AssignAltitude {
            aircraft_id: AircraftId::new(AC_DEP_ID),
            altitude_ft: 5_000,
        },
    )
    .await;
    let _ = recv_until_event(&mut trainer_ws, |ev| {
        matches!(ev, ServerEvent::AircraftUpdated(ac) if ac.aircraft.aircraft_id.as_str() == AC_DEP_ID)
    })
    .await;

    {
        let mut rec = session_arc.lock().expect("lock");
        for _ in 0..10 {
            let _ = step_session(&mut rec, SIM_TICK_SECS);
        }
    }

    let final_log = wait_for_log_content(&log_path, |c| {
        c.contains("tgt_hdg=270") && c.contains("tgt_alt=5000")
    })
    .await;

    // 1. Session start + active position
    assert!(
        final_log.contains("event=session_started name=\"UKBB Tower Log Test\" airport=UKBB"),
        "missing session_started:\n{final_log}"
    );
    assert!(
        final_log.contains(
            "event=position_active position_type=twr position_callsign=UKBB_TWR frequency=119.300 status=active"
        ),
        "missing active position selection:\n{final_log}"
    );

    // 2. Instructor commands
    assert!(final_log.contains("action=set_active_runway result=\"36L\""));
    assert!(final_log.contains("callsign=WZZ202 action=mark_clearance_received"));
    assert!(final_log.contains("callsign=AUI101 action=takeoff result=\"runway 36R\""));
    assert!(final_log.contains("callsign=AUI101 action=assign_heading result=\"270° (Left)\""));
    assert!(final_log.contains("callsign=AUI101 action=assign_altitude result=\"5000 ft\""));

    // 3. Flight phase changes (command-driven + 1 Hz sim-driven takeoff roll -> airborne)
    assert!(
        final_log.contains("callsign=WZZ202 event=phase_change from=new/parked to=cleared/parked"),
        "missing command phase change:\n{final_log}"
    );
    assert!(
        final_log.contains("callsign=AUI101 event=phase_change")
            && final_log.contains("to=dep_ready/takeoff_roll(takeoff)")
            && final_log.contains("to=flight/airborne(takeoff)"),
        "missing takeoff roll / airborne phase transitions:\n{final_log}"
    );

    // 4. Periodic 10-second position tracks (multiple intervals, all aircraft, no sim_tick spam)
    let track_lines = final_log
        .lines()
        .filter(|line| line.contains(LOG_EVENT_POSITION_TRACK))
        .count();
    assert!(
        track_lines >= 12,
        "expected >= 12 position_track lines across 65s for 2 aircraft, got {track_lines}:\n{final_log}"
    );
    assert!(!final_log.contains(LOG_ACTION_SIM_TICK));
}
