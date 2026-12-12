use std::time::Duration;

use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LandingOption, MovementMode,
    PhysicalAircraftState, RunwayClearance, SquawkMode, StudentAircraftState,
    WakeTurbulenceCategory,
};
use atc_shared::ground::{AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState};
use atc_shared::ids::{AircraftId, GroundAnchorId};
use atc_shared::protocol::{
    CreateSessionRequest, CreateSessionResponse, ServerEvent, TrainerCommand, WsEnvelope,
};
use atc_shared::role::StudentPositionType;
use atc_shared::session::SessionState;
use atc_test_support::client::{next_ws_text, TestClient, WsStream};
use atc_test_support::fixtures::{base_config, TEST_TRAINER_HASH};
use atc_test_support::server::TestServer;
use futures_util::SinkExt;
use serde_json::json;
use tokio::time::{timeout, Instant};

const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;

fn anchor(id: &str, north_m: f64, capabilities: Vec<AnchorCapability>) -> GroundAnchor {
    GroundAnchor {
        id: GroundAnchorId::new(id),
        lat_deg: north_m / METRES_PER_DEGREE,
        lon_deg: 0.0,
        speed_class: AnchorSpeedClass::Main,
        capabilities,
    }
}

/// Runway 36/18 on the meridian: the 36 `TORA` at the origin, the `TDZ` anchors 300 m in.
fn runway_anchors() -> Vec<GroundAnchor> {
    vec![
        anchor(
            "RWY-36-TORA",
            0.0,
            vec![AnchorCapability::Taxi, AnchorCapability::Tora],
        ),
        anchor("RWY-36-TDZ", 300.0, vec![AnchorCapability::Tdz]),
        anchor("RWY-18-TDZ", 2_700.0, vec![AnchorCapability::Tdz]),
    ]
}

fn aircraft(id: &str, north_m: f64, ground_state: GroundState) -> AircraftState {
    let airborne = ground_state == GroundState::Flight;
    AircraftState {
        aircraft_id: AircraftId::new(id),
        origin: AircraftOrigin::Scenario,
        callsign: id.to_ascii_uppercase(),
        aircraft_type: "A320".to_owned(),
        wake_turbulence: WakeTurbulenceCategory::Medium,
        flight_plan: FlightPlan {
            flight_rules: FlightRuleType::Ifr,
            departure_airfield: "UKBB".to_owned(),
            destination_airfield: "UKBB".to_owned(),
            alternate_airfield: None,
            cruise_altitude_ft: Some(6_000),
            route: String::new(),
            remarks: String::new(),
        },
        physical: PhysicalAircraftState {
            lat_deg: north_m / METRES_PER_DEGREE,
            lon_deg: 0.0,
            heading_deg: 0.0,
            altitude_ft: if airborne { 2_000.0 } else { 0.0 },
            ground_speed_kt: if airborne { 160.0 } else { 0.0 },
            air_speed_kt: airborne.then_some(160.0),
            vertical_speed_fpm: 0.0,
            movement_mode: if airborne {
                MovementMode::Airborne
            } else {
                MovementMode::Holding
            },
            squawk_mode: SquawkMode::Charlie,
            squawk_code: None,
            stand_label: None,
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
        student: StudentAircraftState {
            scratchpad: Some("RWY".to_owned()),
            ..StudentAircraftState::default()
        },
        draft_path: None,
        active_path: None,
        revision: 1,
    }
}

struct Session {
    client: TestClient,
    sid: String,
    trainer: WsStream,
    student: WsStream,
    _server: TestServer,
}

async fn running_session() -> Session {
    let server = TestServer::start(base_config()).await;
    let mut client = TestClient::new(server.http_base(), server.ws_base());
    let login = client.trainer_login(TEST_TRAINER_HASH).await.unwrap();
    let created: CreateSessionResponse = client
        .http
        .post(format!("{}/api/v1/sessions", client.http_base))
        .bearer_auth(login.trainer_token.as_str())
        .json(&CreateSessionRequest {
            name: "Tower".to_owned(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("UKBB".to_owned()),
            active_runway: Some("36".to_owned()),
            metar: None,
            initial_aircraft: vec![
                aircraft("ac_dep", 0.0, GroundState::TaxiOut),
                aircraft("ac_arr", -11_000.0, GroundState::Flight),
            ],
            ground_anchors: runway_anchors(),
            atc_positions: Vec::new(),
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
    client
        .create_student_position(&sid, StudentPositionType::Twr)
        .await
        .unwrap();
    let joined = client
        .join_student(created.session.session_hash.as_str())
        .await
        .unwrap();
    client.start_session(&sid).await.unwrap();
    let trainer = connect(&client, login.trainer_token.as_str(), &sid).await;
    let student = connect(&client, joined.student_token.as_str(), &sid).await;
    Session {
        client,
        sid,
        trainer,
        student,
        _server: server,
    }
}

async fn next_event(ws: &mut WsStream, wait: Duration) -> ServerEvent {
    let text = timeout(wait, next_ws_text(ws))
        .await
        .expect("timed out waiting for WebSocket event")
        .expect("WebSocket closed unexpectedly");
    serde_json::from_str::<WsEnvelope<ServerEvent>>(&text)
        .unwrap()
        .payload
}

async fn connect(client: &TestClient, token: &str, sid: &str) -> WsStream {
    let mut ws = client.connect_ws(token, sid).await.unwrap();
    let wait = Duration::from_secs(3);
    assert!(matches!(
        next_event(&mut ws, wait).await,
        ServerEvent::Hello(_)
    ));
    assert!(matches!(
        next_event(&mut ws, wait).await,
        ServerEvent::SessionState(_)
    ));
    ws
}

async fn send(ws: &mut WsStream, sid: &str, correlation_id: &str, command: TrainerCommand) {
    let envelope = json!({
        "type": "trainer_command",
        "message_id": format!("msg-{correlation_id}"),
        "session_id": sid,
        "sent_at": "2026-12-08T12:00:00Z",
        "payload": {
            "type": "trainer_command",
            "correlation_id": correlation_id,
            "command": command,
        }
    });
    ws.send(envelope.to_string().into()).await.unwrap();
}

async fn snapshot(client: &TestClient, sid: &str) -> SessionState {
    client
        .get_session_raw(sid, client.trainer_token.as_ref().unwrap())
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

/// Send a command that the server must reject with `code`. The session must not change,
/// apart from aircraft that the 1 Hz loop moves.
async fn assert_rejected(
    session: &mut Session,
    from_student: bool,
    command: TrainerCommand,
    code: &str,
) {
    let before = snapshot(&session.client, &session.sid).await;
    let ws = if from_student {
        &mut session.student
    } else {
        &mut session.trainer
    };
    send(ws, &session.sid, "rejected", command).await;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match next_event(ws, remaining).await {
            ServerEvent::CommandRejected(err) => {
                assert_eq!(err.correlation_id, "rejected");
                assert_eq!(err.code, code);
                break;
            }
            ServerEvent::AircraftUpdated(_) => {}
            other => panic!("expected a rejection, got {other:?}"),
        }
    }
    let after = snapshot(&session.client, &session.sid).await;
    for (old, new) in before.aircraft.iter().zip(&after.aircraft) {
        assert_eq!(new.physical.runway_clearance, old.physical.runway_clearance);
        assert_eq!(new.physical.ground_state, old.physical.ground_state);
        assert_eq!(new.student, old.student);
    }
}

#[tokio::test]
async fn runway_commands_are_instructor_only_and_reject_invalid_targets() {
    let mut session = running_session().await;
    let takeoff = TrainerCommand::Takeoff {
        aircraft_id: AircraftId::new("ac_dep"),
    };
    assert_rejected(&mut session, true, takeoff, "forbidden").await;
    assert_rejected(
        &mut session,
        true,
        TrainerCommand::Land {
            aircraft_id: AircraftId::new("ac_arr"),
            anchor_id: GroundAnchorId::new("RWY-36-TDZ"),
            option: LandingOption::FullStop,
        },
        "forbidden",
    )
    .await;
    for option in [
        LandingOption::FullStop,
        LandingOption::StopAndGo,
        LandingOption::TouchAndGo,
        LandingOption::LowPass,
    ] {
        assert_rejected(
            &mut session,
            false,
            TrainerCommand::Land {
                aircraft_id: AircraftId::new("ac_arr"),
                anchor_id: GroundAnchorId::new("RWY-36-TORA"),
                option,
            },
            "bad_request",
        )
        .await;
    }
    assert_rejected(
        &mut session,
        false,
        TrainerCommand::Takeoff {
            aircraft_id: AircraftId::new("ac_arr"),
        },
        "bad_request",
    )
    .await;
    assert_rejected(
        &mut session,
        false,
        TrainerCommand::Land {
            aircraft_id: AircraftId::new("ac_dep"),
            anchor_id: GroundAnchorId::new("RWY-36-TDZ"),
            option: LandingOption::FullStop,
        },
        "bad_request",
    )
    .await;
}

#[tokio::test]
async fn takeoff_and_landing_clearances_drive_the_1hz_runway_simulation() {
    let mut session = running_session().await;
    let sid = session.sid.clone();
    send(
        &mut session.trainer,
        &sid,
        "takeoff",
        TrainerCommand::Takeoff {
            aircraft_id: AircraftId::new("ac_dep"),
        },
    )
    .await;
    send(
        &mut session.trainer,
        &sid,
        "land",
        TrainerCommand::Land {
            aircraft_id: AircraftId::new("ac_arr"),
            anchor_id: GroundAnchorId::new("RWY-36-TDZ"),
            option: LandingOption::FullStop,
        },
    )
    .await;

    // The student sees the clearances and then the 1 Hz takeoff roll and approach.
    let mut rolling = false;
    let mut approaching = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(rolling && approaching) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out: rolling={rolling}, approaching={approaching}"
        );
        let ServerEvent::AircraftUpdated(payload) =
            next_event(&mut session.student, remaining).await
        else {
            continue;
        };
        let aircraft = payload.aircraft;
        assert_eq!(aircraft.student.scratchpad.as_deref(), Some("RWY"));
        match aircraft.aircraft_id.as_str() {
            "ac_dep" => {
                assert_eq!(
                    aircraft.physical.runway_clearance,
                    Some(RunwayClearance::Takeoff {
                        runway: "36".to_owned()
                    })
                );
                assert_eq!(aircraft.physical.ground_state, GroundState::DepReady);
                rolling |= aircraft.physical.movement_mode == MovementMode::TakeoffRoll
                    && aircraft.physical.ground_speed_kt > 0.0;
            }
            "ac_arr" => {
                assert_eq!(
                    aircraft.physical.runway_clearance,
                    Some(RunwayClearance::Landing {
                        runway: "36".to_owned(),
                        option: LandingOption::FullStop,
                    })
                );
                approaching |= aircraft.physical.lat_deg > -11_000.0 / METRES_PER_DEGREE;
            }
            _ => {}
        }
    }
}
