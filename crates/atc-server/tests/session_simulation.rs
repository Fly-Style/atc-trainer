use std::time::Duration;

use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPath, FlightPlan, FlightRuleType, MovementMode, PathPoint,
    PhysicalAircraftState, SquawkMode, StudentAircraftState, TargetAltitude,
    WakeTurbulenceCategory,
};
use atc_shared::fixtures::ground_anchor;
use atc_shared::ground::{AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState};
use atc_shared::ids::{AircraftId, GroundAnchorId, SessionId};
use atc_shared::protocol::{
    CreateSessionRequest, CreateSessionResponse, ServerEvent, SpawnAircraftPayload, TrainerCommand,
};
use atc_shared::role::StudentPositionType;
use atc_shared::session::{SessionState, SessionStatus};
use atc_test_support::client::{
    connect_and_drain, next_server_event, next_ws_text, send_trainer_command, TestClient, WsStream,
};
use atc_test_support::fixtures::{base_config, TEST_TRAINER_HASH};
use atc_test_support::server::TestServer;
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
        speed_class,
        ..ground_anchor(
            id,
            north_m / METRES_PER_DEGREE,
            east_m / METRES_PER_DEGREE,
            capabilities,
        )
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
            altitude_ft,
            ground_speed_kt: if movement_mode == MovementMode::Airborne {
                140.0
            } else {
                0.0
            },
            air_speed_kt: (movement_mode == MovementMode::Airborne).then_some(140.0),
            movement_mode,
            ground_state,
            ..PhysicalAircraftState::parked_at(
                north_m / METRES_PER_DEGREE,
                east_m / METRES_PER_DEGREE,
                heading_deg,
            )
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
    next_server_event(ws, wait).await
}

async fn send_trainer_cmd(
    ws: &mut WsStream,
    sid: &str,
    correlation_id: &str,
    command: TrainerCommand,
) {
    send_trainer_command(ws, sid, correlation_id, command).await;
}

async fn snapshot(client: &TestClient, sid: &str) -> SessionState {
    client.session_snapshot(sid).await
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
        anchor_at(
            "RWY-36-TDZ",
            4_000.0,
            500.0,
            AnchorSpeedClass::Main,
            vec![AnchorCapability::Tdz],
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

    // Also verify TriggerGoAround (from an active landing clearance) and airborne SpawnAircraft
    // initial paths run on the unified 1 Hz loop.
    send_trainer_cmd(
        &mut trainer_ws,
        &sid,
        "land-before-ga",
        TrainerCommand::Land {
            aircraft_id: AircraftId::new("ac_air"),
            anchor_id: GroundAnchorId::new("RWY-36-TDZ"),
            option: atc_shared::aircraft::LandingOption::FullStop,
        },
    )
    .await;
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
async fn sim_loop_stays_silent_when_idle_pauses_resumes_and_exits_on_session_end() {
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
        create_running_session(&mut client, "sim-lifecycle", aircraft, anchors).await;
    let mut trainer_ws = connect_and_drain(&client, &trainer_token, &sid).await;
    let mut student_ws = connect_and_drain(&client, &student_token, &sid).await;

    // 1. Before any movement commands, the idle 1 Hz loop emits zero broadcasts.
    let before_idle = snapshot(&client, &sid).await;
    assert!(
        timeout(Duration::from_millis(1300), next_ws_text(&mut student_ws))
            .await
            .is_err(),
        "idle session emitted unexpected WebSocket message"
    );
    let after_idle = snapshot(&client, &sid).await;
    assert_eq!(after_idle.revision, before_idle.revision);
    assert_eq!(after_idle.aircraft, before_idle.aircraft);

    // 2. Start ground and airborne motion and confirm both advance on live 1 Hz ticks.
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

    // 3. Pause freezes both aircraft with zero broadcasts, then Resume continues smoothly.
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

    assert!(
        timeout(Duration::from_millis(1300), next_ws_text(&mut student_ws))
            .await
            .is_err(),
        "received unexpected broadcast while session was paused"
    );
    assert_eq!(snapshot(&client, &sid).await.aircraft, frozen.aircraft);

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

    // 4. Ending the session terminates the 1 Hz simulation task cleanly with no further broadcasts.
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
    // Drain any tick frame queued just before Ended, then confirm silence across >1 tick.
    while timeout(Duration::from_millis(100), next_ws_text(&mut student_ws))
        .await
        .is_ok()
    {}
    assert!(
        timeout(Duration::from_millis(1200), next_ws_text(&mut student_ws))
            .await
            .is_err(),
        "ended session emitted unexpected events"
    );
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
        let mut ac = test_aircraft(
            "ac_air",
            "EMB1",
            [0.0, 0.0],
            0.0,
            GroundState::Flight,
            MovementMode::Airborne,
            1000.0,
        );
        ac.physical.runway_clearance = Some(atc_shared::aircraft::RunwayClearance::Landing {
            runway: "36".into(),
            option: atc_shared::aircraft::LandingOption::FullStop,
        });
        rec.aircraft = vec![ac];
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
