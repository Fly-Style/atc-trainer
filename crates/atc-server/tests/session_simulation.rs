use std::time::Duration;

use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPath, FlightPlan, FlightRuleType, MovementMode, PathPoint,
    PhysicalAircraftState, SquawkMode, StudentAircraftState, TargetAltitude,
    WakeTurbulenceCategory,
};
use atc_shared::ground::{AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState};
use atc_shared::ids::{AircraftId, GroundAnchorId, SessionId};
use atc_shared::protocol::{
    CreateSessionRequest, CreateSessionResponse, ServerEvent, SpawnAircraftPayload, TrainerCommand,
    WsEnvelope,
};
use atc_shared::role::StudentPositionType;
use atc_shared::session::{SessionState, SessionStatus};
use atc_test_support::client::{next_ws_text, TestClient, WsStream};
use atc_test_support::fixtures::{base_config, TEST_TRAINER_HASH};
use atc_test_support::server::TestServer;
use futures_util::SinkExt;
use serde_json::json;
use tokio::time::{timeout, Instant};

const METRES_PER_DEGREE: f64 = 6_371_000.0 * std::f64::consts::PI / 180.0;

fn anchor_at(
    id: &str,
    east_m: f64,
    north_m: f64,
    speed_class: AnchorSpeedClass,
    capabilities: Vec<AnchorCapability>,
) -> GroundAnchor {
    GroundAnchor {
        id: GroundAnchorId::new(id),
        lat_deg: north_m / METRES_PER_DEGREE,
        lon_deg: east_m / METRES_PER_DEGREE,
        speed_class,
        capabilities,
    }
}

fn test_aircraft(
    id: &str,
    callsign: &str,
    [east_m, north_m]: [f64; 2],
    heading_deg: f32,
    ground_state: GroundState,
    movement_mode: MovementMode,
    altitude_ft: f32,
) -> AircraftState {
    AircraftState {
        aircraft_id: AircraftId::new(id),
        origin: AircraftOrigin::Scenario,
        callsign: callsign.to_owned(),
        aircraft_type: "A320".to_owned(),
        wake_turbulence: WakeTurbulenceCategory::Medium,
        flight_plan: FlightPlan {
            flight_rules: FlightRuleType::Ifr,
            departure_airfield: "UKBB".to_owned(),
            destination_airfield: "EPWA".to_owned(),
            alternate_airfield: None,
            cruise_altitude_ft: Some(34_000),
            route: String::new(),
            remarks: String::new(),
        },
        physical: PhysicalAircraftState {
            lat_deg: north_m / METRES_PER_DEGREE,
            lon_deg: east_m / METRES_PER_DEGREE,
            heading_deg,
            altitude_ft,
            ground_speed_kt: if movement_mode == MovementMode::Airborne {
                140.0
            } else {
                0.0
            },
            air_speed_kt: (movement_mode == MovementMode::Airborne).then_some(140.0),
            vertical_speed_fpm: 0.0,
            movement_mode,
            squawk_mode: SquawkMode::Standby,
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
        student: StudentAircraftState::default(),
        draft_path: None,
        active_path: None,
        revision: 1,
    }
}

async fn create_running_session(
    client: &mut TestClient,
    name: &str,
    initial_aircraft: Vec<AircraftState>,
    ground_anchors: Vec<GroundAnchor>,
) -> (String, String, String) {
    let login = client.trainer_login(TEST_TRAINER_HASH).await.unwrap();
    let created: CreateSessionResponse = client
        .http
        .post(format!("{}/api/v1/sessions", client.http_base))
        .bearer_auth(login.trainer_token.as_str())
        .json(&CreateSessionRequest {
            name: name.to_owned(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("UKBB".to_owned()),
            active_runway: Some("36".to_owned()),
            metar: None,
            initial_aircraft,
            ground_anchors,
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
        .create_student_position(&sid, StudentPositionType::Gnd)
        .await
        .unwrap();
    let joined = client
        .join_student(created.session.session_hash.as_str())
        .await
        .unwrap();
    client.start_session(&sid).await.unwrap();
    (
        sid,
        login.trainer_token.as_str().to_owned(),
        joined.student_token.as_str().to_owned(),
    )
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

async fn connect_and_drain(client: &TestClient, token: &str, sid: &str) -> WsStream {
    let mut ws = client.connect_ws(token, sid).await.unwrap();
    assert!(matches!(
        next_event(&mut ws, Duration::from_secs(3)).await,
        ServerEvent::Hello(_)
    ));
    assert!(matches!(
        next_event(&mut ws, Duration::from_secs(3)).await,
        ServerEvent::SessionState(_)
    ));
    ws
}

async fn send_trainer_cmd(
    ws: &mut WsStream,
    sid: &str,
    correlation_id: &str,
    command: TrainerCommand,
) {
    let envelope = json!({
        "type": "trainer_command",
        "message_id": format!("msg-{correlation_id}"),
        "session_id": sid,
        "sent_at": "2026-12-04T12:00:00Z",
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

#[tokio::test]
async fn live_1hz_loop_broadcasts_pushback_taxi_and_airborne_flight_paths() {
    let server = TestServer::start(base_config()).await;
    let mut client = TestClient::new(server.http_base(), server.ws_base());

    let anchors = vec![
        anchor_at(
            "PB",
            0.0,
            6.0,
            AnchorSpeedClass::Standard,
            vec![AnchorCapability::PushbackFacing(180)],
        ),
        anchor_at(
            "TX_END",
            15.0,
            100.0,
            AnchorSpeedClass::Standard,
            vec![AnchorCapability::Taxi],
        ),
    ];
    let wp_lat = 680.0 / METRES_PER_DEGREE;
    let aircraft = vec![
        test_aircraft(
            "ac_pb",
            "AUI101",
            [0.0, 0.0],
            180.0,
            GroundState::Cleared,
            MovementMode::Parked,
            0.0,
        ),
        test_aircraft(
            "ac_tx",
            "AUI202",
            [0.0, 100.0],
            90.0,
            GroundState::Startup,
            MovementMode::Holding,
            0.0,
        ),
        test_aircraft(
            "ac_air",
            "AUI303",
            [0.0, 500.0],
            360.0,
            GroundState::Flight,
            MovementMode::Airborne,
            1500.0,
        ),
    ];

    let (sid, trainer_token, student_token) =
        create_running_session(&mut client, "live-1hz-unified", aircraft, anchors).await;
    let mut trainer_ws = connect_and_drain(&client, &trainer_token, &sid).await;
    let mut student_ws = connect_and_drain(&client, &student_token, &sid).await;

    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "pb",
        TrainerCommand::StartPushback {
            aircraft_id: AircraftId::new("ac_pb"),
            anchor_id: GroundAnchorId::new("PB"),
            facing_deg: 180,
            with_startup: true,
        },
    )
    .await;
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "tx-route",
        TrainerCommand::SetGroundRoute {
            aircraft_id: AircraftId::new("ac_tx"),
            anchor_ids: vec![GroundAnchorId::new("TX_END")],
        },
    )
    .await;
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "tx-move",
        TrainerCommand::MoveGroundAircraft {
            aircraft_id: AircraftId::new("ac_tx"),
        },
    )
    .await;
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "air-path",
        TrainerCommand::SetPath {
            aircraft_id: AircraftId::new("ac_air"),
            path: FlightPath {
                points: vec![PathPoint {
                    seq: 1,
                    lat_deg: wp_lat,
                    lon_deg: 0.0,
                    target_speed_kt: 140.0,
                    target_altitude: TargetAltitude::MslFt { value_ft: 2000 },
                }],
                launched: false,
            },
        },
    )
    .await;
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "air-launch",
        TrainerCommand::LaunchPath {
            aircraft_id: AircraftId::new("ac_air"),
        },
    )
    .await;

    let mut pb_moved = false;
    let mut pb_done = false;
    let mut tx_moved = false;
    let mut tx_done = false;
    let mut air_climbed = false;
    let mut air_done = false;
    let deadline = Instant::now() + Duration::from_secs(12);

    while !(pb_done && tx_done && air_done) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for unified 1 Hz arrivals: pb=({pb_moved},{pb_done}), tx=({tx_moved},{tx_done}), air=({air_climbed},{air_done})"
        );
        let ServerEvent::AircraftUpdated(payload) = next_event(&mut student_ws, remaining).await
        else {
            continue;
        };
        let ac = &payload.aircraft;
        match ac.aircraft_id.as_str() {
            "ac_pb" => {
                if ac.physical.lat_deg > 0.0 && ac.physical.ground_speed_kt > 0.0 {
                    pb_moved = true;
                }
                if ac.physical.ground_state == GroundState::Startup
                    && ac.physical.active_pushback.is_none()
                    && ac.physical.movement_mode == MovementMode::Holding
                    && ac.physical.ground_speed_kt == 0.0
                {
                    pb_done = true;
                }
            }
            "ac_tx" => {
                if ac.physical.lon_deg > 0.0 && ac.physical.ground_speed_kt > 0.0 {
                    tx_moved = true;
                }
                if tx_moved
                    && ac.physical.active_ground_route.is_empty()
                    && ac.physical.movement_mode == MovementMode::Holding
                    && ac.physical.ground_speed_kt == 0.0
                {
                    tx_done = true;
                }
            }
            "ac_air" => {
                if ac.physical.altitude_ft > 1500.0
                    && ac.physical.lat_deg > 500.0 / METRES_PER_DEGREE
                {
                    air_climbed = true;
                }
                if air_climbed && ac.active_path.is_none() && ac.physical.altitude_ft == 2000.0 {
                    assert_eq!(ac.physical.lat_deg, wp_lat);
                    air_done = true;
                }
            }
            _ => {}
        }
    }

    assert!(pb_moved && pb_done);
    assert!(tx_moved && tx_done);
    assert!(air_climbed && air_done);

    // Also verify TriggerGoAround and airborne SpawnAircraft initial paths run on the unified 1 Hz loop.
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "go-around",
        TrainerCommand::TriggerGoAround {
            aircraft_id: AircraftId::new("ac_air"),
        },
    )
    .await;
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "spawn-air",
        TrainerCommand::SpawnAircraft(Box::new(SpawnAircraftPayload {
            callsign: "SPWN404".to_owned(),
            aircraft_type: "B738".to_owned(),
            wake_turbulence: WakeTurbulenceCategory::Medium,
            flight_plan: FlightPlan {
                flight_rules: FlightRuleType::Ifr,
                departure_airfield: "EPWA".to_owned(),
                destination_airfield: "UKBB".to_owned(),
                alternate_airfield: None,
                cruise_altitude_ft: Some(32_000),
                route: String::new(),
                remarks: String::new(),
            },
            lat_deg: 0.0,
            lon_deg: 0.0,
            heading_deg: 90.0,
            movement_mode: MovementMode::Airborne,
            squawk_mode: SquawkMode::Charlie,
            initial_path: Some(FlightPath {
                points: vec![PathPoint {
                    seq: 1,
                    lat_deg: 0.0,
                    lon_deg: 500.0 / METRES_PER_DEGREE,
                    target_speed_kt: 160.0,
                    target_altitude: TargetAltitude::MslFt { value_ft: 2500 },
                }],
                launched: false,
            }),
        })),
    )
    .await;

    let go_around_deadline = Instant::now() + Duration::from_secs(4);
    let mut saw_go_around_climb = false;
    let mut spawned_id: Option<AircraftId> = None;
    let mut saw_spawned_motion = false;
    while !(saw_go_around_climb && saw_spawned_motion) {
        let remaining = go_around_deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for TriggerGoAround ({saw_go_around_climb}) and SpawnAircraft ({saw_spawned_motion}) 1 Hz updates"
        );
        match next_event(&mut student_ws, remaining).await {
            ServerEvent::AircraftCreated(payload) if payload.aircraft.callsign == "SPWN404" => {
                assert!(payload.aircraft.active_path.is_some());
                spawned_id = Some(payload.aircraft.aircraft_id);
            }
            ServerEvent::AircraftUpdated(payload) => {
                if payload.aircraft.aircraft_id.as_str() == "ac_air"
                    && payload.aircraft.physical.altitude_ft > 2000.0
                    && payload.aircraft.physical.lat_deg > wp_lat
                {
                    saw_go_around_climb = true;
                }
                if spawned_id.as_ref() == Some(&payload.aircraft.aircraft_id)
                    && payload.aircraft.physical.lon_deg > 0.0
                    && payload.aircraft.physical.altitude_ft > 0.0
                {
                    saw_spawned_motion = true;
                }
            }
            _ => {}
        }
    }
    assert!(saw_go_around_climb && saw_spawned_motion);
}

#[tokio::test]
async fn pause_freezes_ground_and_airborne_motion_and_resume_continues_smoothly() {
    let server = TestServer::start(base_config()).await;
    let mut client = TestClient::new(server.http_base(), server.ws_base());

    let anchors = vec![anchor_at(
        "FAR",
        500.0,
        0.0,
        AnchorSpeedClass::Standard,
        vec![AnchorCapability::Taxi],
    )];
    let aircraft = vec![
        test_aircraft(
            "ac_tx",
            "TX1",
            [0.0, 0.0],
            90.0,
            GroundState::Startup,
            MovementMode::Holding,
            0.0,
        ),
        test_aircraft(
            "ac_air",
            "AIR1",
            [0.0, 500.0],
            360.0,
            GroundState::Flight,
            MovementMode::Airborne,
            2000.0,
        ),
    ];
    let (sid, trainer_token, student_token) =
        create_running_session(&mut client, "pause-resume", aircraft, anchors).await;
    let mut trainer_ws = connect_and_drain(&client, &trainer_token, &sid).await;
    let mut student_ws = connect_and_drain(&client, &student_token, &sid).await;

    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "tx-route",
        TrainerCommand::SetGroundRoute {
            aircraft_id: AircraftId::new("ac_tx"),
            anchor_ids: vec![GroundAnchorId::new("FAR")],
        },
    )
    .await;
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "tx-move",
        TrainerCommand::MoveGroundAircraft {
            aircraft_id: AircraftId::new("ac_tx"),
        },
    )
    .await;
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "air-path",
        TrainerCommand::SetPath {
            aircraft_id: AircraftId::new("ac_air"),
            path: FlightPath {
                points: vec![PathPoint {
                    seq: 1,
                    lat_deg: 5500.0 / METRES_PER_DEGREE,
                    lon_deg: 0.0,
                    target_speed_kt: 160.0,
                    target_altitude: TargetAltitude::MslFt { value_ft: 5000 },
                }],
                launched: false,
            },
        },
    )
    .await;
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "air-launch",
        TrainerCommand::LaunchPath {
            aircraft_id: AircraftId::new("ac_air"),
        },
    )
    .await;

    // Wait until both aircraft have advanced on at least one live 1 Hz tick.
    let mut tx_ticked = false;
    let mut air_ticked = false;
    let start_deadline = Instant::now() + Duration::from_secs(4);
    while !(tx_ticked && air_ticked) {
        let remaining = start_deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for initial motion");
        if let ServerEvent::AircraftUpdated(payload) = next_event(&mut student_ws, remaining).await
        {
            match payload.aircraft.aircraft_id.as_str() {
                "ac_tx" if payload.aircraft.physical.lon_deg > 0.0 => tx_ticked = true,
                "ac_air" if payload.aircraft.physical.altitude_ft > 2000.0 => air_ticked = true,
                _ => {}
            }
        }
    }

    // Pause session and drain up to the SessionUpdated(Paused) broadcast.
    send_trainer_cmd(&mut trainer_ws, &sid, "pause", TrainerCommand::PauseSession).await;
    loop {
        if let ServerEvent::SessionUpdated(u) =
            next_event(&mut student_ws, Duration::from_secs(3)).await
        {
            if u.status == Some(SessionStatus::Paused) {
                break;
            }
        }
    }

    let frozen = snapshot(&client, &sid).await;
    let frozen_tx_lon = frozen.aircraft[0].physical.lon_deg;
    let frozen_air_lat = frozen.aircraft[1].physical.lat_deg;
    let frozen_air_alt = frozen.aircraft[1].physical.altitude_ft;

    // Over > 1 full tick while paused, zero events should be emitted and state stays frozen.
    assert!(
        timeout(Duration::from_millis(1600), next_ws_text(&mut student_ws))
            .await
            .is_err(),
        "received unexpected broadcast while session was paused"
    );
    let still_frozen = snapshot(&client, &sid).await;
    assert_eq!(still_frozen.aircraft, frozen.aircraft);

    // Resume and confirm both ground and airborne traffic continue advancing.
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "resume",
        TrainerCommand::ResumeSession,
    )
    .await;
    let mut tx_resumed = false;
    let mut air_resumed = false;
    let resume_deadline = Instant::now() + Duration::from_secs(4);
    while !(tx_resumed && air_resumed) {
        let remaining = resume_deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for resumed motion: tx={tx_resumed}, air={air_resumed}"
        );
        if let ServerEvent::AircraftUpdated(payload) = next_event(&mut student_ws, remaining).await
        {
            match payload.aircraft.aircraft_id.as_str() {
                "ac_tx" if payload.aircraft.physical.lon_deg > frozen_tx_lon => tx_resumed = true,
                "ac_air"
                    if payload.aircraft.physical.lat_deg > frozen_air_lat
                        && payload.aircraft.physical.altitude_ft > frozen_air_alt =>
                {
                    air_resumed = true;
                }
                _ => {}
            }
        }
    }
    assert!(tx_resumed && air_resumed);
}

#[tokio::test]
async fn embedded_session_created_outside_tokio_simulates_when_connected() {
    let server = TestServer::start(base_config()).await;
    let mut client = TestClient::new(server.http_base(), server.ws_base());
    let login = client.trainer_login(TEST_TRAINER_HASH).await.unwrap();
    let state = server.state.clone();
    let sid = std::thread::spawn(move || {
        let arc = state
            .registry
            .create(&state.config, "embedded".into(), login.trainer_id, None)
            .unwrap();
        let mut rec = arc.lock().unwrap();
        rec.status = SessionStatus::WaitingForStudent;
        rec.aircraft = vec![test_aircraft(
            "ac_air",
            "EMB1",
            [0.0, 0.0],
            0.0,
            GroundState::Flight,
            MovementMode::Airborne,
            1000.0,
        )];
        rec.session_id.clone()
    })
    .join()
    .unwrap();
    let sid = sid.as_str();
    let mut ws = connect_and_drain(&client, login.trainer_token.as_str(), sid).await;
    send_trainer_cmd(
        &mut ws,
        sid,
        "go-around",
        TrainerCommand::TriggerGoAround {
            aircraft_id: AircraftId::new("ac_air"),
        },
    )
    .await;
    assert!(matches!(next_event(&mut ws, Duration::from_secs(2)).await,
        ServerEvent::AircraftUpdated(payload) if payload.aircraft.physical.altitude_ft == 1000.0));
    assert!(matches!(next_event(&mut ws, Duration::from_secs(2)).await,
        ServerEvent::AircraftUpdated(payload) if payload.aircraft.physical.altitude_ft > 1000.0));
}

#[tokio::test]
async fn ended_session_terminates_simulation_tick_task_cleanly() {
    let server = TestServer::start(base_config()).await;
    let mut client = TestClient::new(server.http_base(), server.ws_base());

    let anchors = vec![anchor_at(
        "FAR",
        500.0,
        0.0,
        AnchorSpeedClass::Standard,
        vec![AnchorCapability::Taxi],
    )];
    let aircraft = vec![test_aircraft(
        "ac_tx",
        "END1",
        [0.0, 0.0],
        90.0,
        GroundState::Startup,
        MovementMode::Holding,
        0.0,
    )];
    let (sid, trainer_token, student_token) =
        create_running_session(&mut client, "end-session", aircraft, anchors).await;
    let mut trainer_ws = connect_and_drain(&client, &trainer_token, &sid).await;
    let mut student_ws = connect_and_drain(&client, &student_token, &sid).await;

    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "tx-route",
        TrainerCommand::SetGroundRoute {
            aircraft_id: AircraftId::new("ac_tx"),
            anchor_ids: vec![GroundAnchorId::new("FAR")],
        },
    )
    .await;
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "tx-move",
        TrainerCommand::MoveGroundAircraft {
            aircraft_id: AircraftId::new("ac_tx"),
        },
    )
    .await;
    // Drain command acknowledgments on student socket.
    for _ in 0..2 {
        assert!(matches!(
            next_event(&mut student_ws, Duration::from_secs(3)).await,
            ServerEvent::AircraftUpdated(_)
        ));
    }

    let arc = server
        .state
        .registry
        .get(&SessionId::new(sid.clone()))
        .expect("session registered");
    let sim_task = {
        let mut rec = arc.lock().unwrap();
        rec.status = SessionStatus::Ended;
        rec.take_sim_task().expect("1 Hz sim task must be spawned")
    };

    let join_result = timeout(Duration::from_secs(3), sim_task)
        .await
        .expect("1 Hz sim task did not exit after SessionStatus::Ended");
    assert!(join_result.is_ok(), "sim task panicked: {join_result:?}");

    assert!(
        timeout(Duration::from_millis(1200), next_ws_text(&mut student_ws))
            .await
            .is_err(),
        "ended session emitted unexpected events"
    );
}

#[tokio::test]
async fn live_multi_aircraft_occupied_anchor_auto_stop_and_resume_over_websocket() {
    let server = TestServer::start(base_config()).await;
    let mut client = TestClient::new(server.http_base(), server.ws_base());

    let anchors = vec![
        anchor_at(
            "B",
            65.0,
            0.0,
            AnchorSpeedClass::Standard,
            vec![AnchorCapability::Taxi],
        ),
        anchor_at(
            "C",
            120.0,
            0.0,
            AnchorSpeedClass::Standard,
            vec![AnchorCapability::Taxi],
        ),
    ];
    let aircraft = vec![
        test_aircraft(
            "ac_taxi",
            "TAXI1",
            [0.0, 0.0],
            90.0,
            GroundState::Startup,
            MovementMode::Holding,
            0.0,
        ),
        test_aircraft(
            "ac_blocker",
            "BLOCK1",
            [65.0, 10.0],
            180.0,
            GroundState::New,
            MovementMode::Parked,
            0.0,
        ),
    ];
    let (sid, trainer_token, student_token) =
        create_running_session(&mut client, "occupied-auto-stop", aircraft, anchors).await;
    let mut trainer_ws = connect_and_drain(&client, &trainer_token, &sid).await;
    let mut student_ws = connect_and_drain(&client, &student_token, &sid).await;

    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "route",
        TrainerCommand::SetGroundRoute {
            aircraft_id: AircraftId::new("ac_taxi"),
            anchor_ids: vec![GroundAnchorId::new("B"), GroundAnchorId::new("C")],
        },
    )
    .await;
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "move-1",
        TrainerCommand::MoveGroundAircraft {
            aircraft_id: AircraftId::new("ac_taxi"),
        },
    )
    .await;

    // Wait for live 1 Hz broadcasts to auto-stop ac_taxi ~35 m short of occupied anchor B.
    let deadline = Instant::now() + Duration::from_secs(12);
    let stopped = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for occupied-anchor auto-stop"
        );
        if let ServerEvent::AircraftUpdated(payload) = next_event(&mut student_ws, remaining).await
        {
            let ac = &payload.aircraft;
            if ac.aircraft_id.as_str() == "ac_taxi" && ac.physical.auto_stopped_for_occupancy {
                break ac.clone();
            }
        }
    };

    let standoff_m = 65.0 - stopped.physical.lon_deg * METRES_PER_DEGREE;
    assert!(
        (standoff_m - 35.0).abs() < 0.1,
        "expected ~35 m standoff, got {standoff_m} m"
    );
    assert_eq!(stopped.physical.ground_speed_kt, 0.0);
    assert_eq!(stopped.physical.movement_mode, MovementMode::Holding);
    assert_eq!(
        stopped.physical.active_ground_route,
        [GroundAnchorId::new("B"), GroundAnchorId::new("C")]
    );

    // Move while blocker is still occupying B must be rejected.
    // Drain any buffered events on trainer_ws first by reading until CommandRejected.
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "move-blocked",
        TrainerCommand::MoveGroundAircraft {
            aircraft_id: AircraftId::new("ac_taxi"),
        },
    )
    .await;
    let reject_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let remaining = reject_deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "expected CommandRejected for occupied Move"
        );
        if let ServerEvent::CommandRejected(err) = next_event(&mut trainer_ws, remaining).await {
            assert_eq!(err.correlation_id, "move-blocked");
            assert_eq!(err.code, "bad_request");
            break;
        }
    }

    // Clear the blocker and confirm ac_taxi stays held until explicit Move.
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "clear-blocker",
        TrainerCommand::RemoveAircraft {
            aircraft_id: AircraftId::new("ac_blocker"),
        },
    )
    .await;
    loop {
        if let ServerEvent::AircraftRemoved(removed) =
            next_event(&mut student_ws, Duration::from_secs(3)).await
        {
            if removed.aircraft_id.as_str() == "ac_blocker" {
                break;
            }
        }
    }
    assert!(
        timeout(Duration::from_millis(1400), next_ws_text(&mut student_ws))
            .await
            .is_err(),
        "auto-stopped aircraft moved without explicit Move command"
    );

    // Explicit Move now resumes smoothly past the 35 m standoff point.
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "move-resume",
        TrainerCommand::MoveGroundAircraft {
            aircraft_id: AircraftId::new("ac_taxi"),
        },
    )
    .await;
    let resume_deadline = Instant::now() + Duration::from_secs(4);
    let mut resumed_past_standoff = false;
    while !resumed_past_standoff {
        let remaining = resume_deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for resumed taxi");
        if let ServerEvent::AircraftUpdated(payload) = next_event(&mut student_ws, remaining).await
        {
            let ac = &payload.aircraft;
            if ac.aircraft_id.as_str() == "ac_taxi"
                && !ac.physical.auto_stopped_for_occupancy
                && ac.physical.lon_deg > stopped.physical.lon_deg
            {
                resumed_past_standoff = true;
            }
        }
    }
    assert!(resumed_past_standoff);
}

#[tokio::test]
async fn idle_session_emits_zero_uncommanded_aircraft_updates_over_multiple_ticks() {
    let server = TestServer::start(base_config()).await;
    let mut client = TestClient::new(server.http_base(), server.ws_base());

    let aircraft = vec![
        test_aircraft(
            "ac_parked",
            "IDLE1",
            [0.0, 0.0],
            180.0,
            GroundState::New,
            MovementMode::Parked,
            0.0,
        ),
        test_aircraft(
            "ac_air_idle",
            "IDLE2",
            [0.0, 500.0],
            360.0,
            GroundState::Flight,
            MovementMode::Airborne,
            3000.0,
        ),
    ];
    let (sid, _trainer_token, student_token) =
        create_running_session(&mut client, "idle-zero-emits", aircraft, Vec::new()).await;
    let mut student_ws = connect_and_drain(&client, &student_token, &sid).await;
    let before = snapshot(&client, &sid).await;

    assert!(
        timeout(Duration::from_millis(2300), next_ws_text(&mut student_ws))
            .await
            .is_err(),
        "idle session emitted unexpected WebSocket message across multiple 1 Hz ticks"
    );

    let after = snapshot(&client, &sid).await;
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.aircraft, before.aircraft);
}
