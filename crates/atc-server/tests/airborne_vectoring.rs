use std::time::Duration;

use atc_server::sim::{step_session, SIM_TICK_SECS};
use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LandingOption, MovementMode,
    PhysicalAircraftState, RunwayClearance, SquawkMode, StudentAircraftState, TurnDirection,
    WakeTurbulenceCategory,
};
use atc_shared::ground::{AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState};
use atc_shared::ids::{AircraftId, GroundAnchorId};
use atc_shared::performance::{A320_PERFORMANCE, B737_800_PERFORMANCE, C172_PERFORMANCE};
use atc_shared::protocol::{
    CreateSessionRequest, CreateSessionResponse, ServerEvent, TrainerCommand, WsEnvelope,
};
use atc_shared::role::StudentPositionType;
use atc_test_support::client::{next_ws_text, TestClient, WsStream};
use atc_test_support::fixtures::{base_config, TEST_TRAINER_HASH};
use atc_test_support::server::TestServer;
use futures_util::SinkExt;
use serde_json::json;
use tokio::time::timeout;

const TDZ_36R: (f64, f64) = (50.326_0, 30.906_0);
const TDZ_18L: (f64, f64) = (50.356_8, 30.906_0);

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
        anchor("RWY-36R-TDZ", TDZ_36R, vec![AnchorCapability::Tdz]),
        anchor("RWY-18L-TDZ", TDZ_18L, vec![AnchorCapability::Tdz]),
    ]
}

fn airborne_aircraft(
    id: &str,
    callsign: &str,
    aircraft_type: &str,
    wake: WakeTurbulenceCategory,
    flight_rules: FlightRuleType,
    (heading_deg, altitude_ft, speed_kt): (f32, f32, f32),
) -> AircraftState {
    AircraftState {
        aircraft_id: AircraftId::new(id),
        origin: AircraftOrigin::Scenario,
        callsign: callsign.into(),
        aircraft_type: aircraft_type.into(),
        wake_turbulence: wake,
        flight_plan: FlightPlan {
            flight_rules,
            departure_airfield: "UKBB".into(),
            destination_airfield: "UKLL".into(),
            alternate_airfield: None,
            cruise_altitude_ft: Some(12_000),
            route: String::new(),
            remarks: String::new(),
        },
        physical: PhysicalAircraftState {
            lat_deg: 50.365,
            lon_deg: 30.906,
            heading_deg,
            altitude_ft,
            ground_speed_kt: speed_kt,
            air_speed_kt: Some(speed_kt),
            vertical_speed_fpm: 0.0,
            movement_mode: MovementMode::Airborne,
            squawk_mode: SquawkMode::Charlie,
            squawk_code: Some("1000".into()),
            stand_label: None,
            ground_state: GroundState::Flight,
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
            assigned_altitude_ft: Some(4_000),
            scratchpad: Some("TWR".into()),
            ..StudentAircraftState::default()
        },
        draft_path: None,
        active_path: None,
        revision: 0,
    }
}

async fn send_trainer(ws: &mut WsStream, session_id: &str, corr: &str, command: TrainerCommand) {
    let envelope = json!({
        "type": "trainer_command",
        "message_id": format!("msg_{corr}"),
        "session_id": session_id,
        "sent_at": "2026-12-12T12:00:00Z",
        "payload": {
            "type": "trainer_command",
            "correlation_id": corr,
            "command": command,
        }
    });
    ws.send(envelope.to_string().into()).await.unwrap();
}

async fn read_event(ws: &mut WsStream) -> ServerEvent {
    let text = timeout(Duration::from_secs(5), next_ws_text(ws))
        .await
        .expect("timed out waiting for WebSocket event")
        .expect("WebSocket closed unexpectedly");
    serde_json::from_str::<WsEnvelope<ServerEvent>>(&text)
        .unwrap()
        .payload
}

async fn wait_for_aircraft(
    ws: &mut WsStream,
    aircraft_id: &str,
    mut predicate: impl FnMut(&AircraftState) -> bool,
) -> AircraftState {
    timeout(Duration::from_secs(5), async {
        loop {
            if let ServerEvent::AircraftUpdated(payload) = read_event(ws).await {
                if payload.aircraft.aircraft_id.as_str() == aircraft_id
                    && predicate(&payload.aircraft)
                {
                    return payload.aircraft;
                }
            }
        }
    })
    .await
    .expect("timed out waiting for expected aircraft update")
}

async fn wait_for_rejection(ws: &mut WsStream, corr: &str) -> (String, String) {
    timeout(Duration::from_secs(5), async {
        loop {
            if let ServerEvent::CommandRejected(rejected) = read_event(ws).await {
                if rejected.correlation_id == corr {
                    return (rejected.code, rejected.message);
                }
            }
        }
    })
    .await
    .expect("timed out waiting for command rejection")
}

async fn create_deterministic_session(
    server: &TestServer,
    trainer_client: &mut TestClient,
    trainer_token: &str,
    name: &str,
    aircraft: Vec<AircraftState>,
) -> (
    CreateSessionResponse,
    std::sync::Arc<std::sync::Mutex<atc_server::sessions::SessionRecord>>,
) {
    let created: CreateSessionResponse = trainer_client
        .http
        .post(format!("{}/api/v1/sessions", trainer_client.http_base))
        .bearer_auth(trainer_token)
        .json(&CreateSessionRequest {
            name: name.into(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("UKBB".into()),
            active_runway: Some("36R".into()),
            metar: Some("UKBB 121200Z 36005KT CAVOK".into()),
            initial_aircraft: aircraft,
            ground_anchors: ukbb_runway_anchors(),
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

    let session_id = created.session.session_id.as_str().to_owned();
    trainer_client
        .create_student_position(&session_id, StudentPositionType::Twr)
        .await
        .unwrap();
    trainer_client.start_session(&session_id).await.unwrap();

    let session_arc = server
        .state
        .registry
        .get(&created.session.session_id)
        .expect("created session registered");
    if let Some(task) = session_arc.lock().unwrap().take_sim_task() {
        task.abort();
    }
    (created, session_arc)
}

#[tokio::test]
async fn ifr_heading_altitude_speed_commands_fly_smoothly_within_envelopes_without_touching_student_marks(
) {
    let server = TestServer::start(base_config()).await;
    let mut trainer_client = TestClient::new(server.http_base(), server.ws_base());
    let trainer = trainer_client
        .trainer_login(TEST_TRAINER_HASH)
        .await
        .unwrap();

    let a320_id = "ac_a320";
    let b738_id = "ac_b738";
    let c172_ifr_id = "ac_c172_ifr";
    let (created, session_arc) = create_deterministic_session(
        &server,
        &mut trainer_client,
        trainer.trainer_token.as_str(),
        "airborne-vectoring",
        vec![
            airborne_aircraft(
                a320_id,
                "AUI101",
                "A320",
                WakeTurbulenceCategory::Medium,
                FlightRuleType::Ifr,
                (360.0, 2_000.0, 180.0),
            ),
            airborne_aircraft(
                b738_id,
                "RYR202",
                "B738",
                WakeTurbulenceCategory::Medium,
                FlightRuleType::Ifr,
                (90.0, 5_000.0, 240.0),
            ),
            airborne_aircraft(
                c172_ifr_id,
                "URIFR1",
                "C172",
                WakeTurbulenceCategory::Light,
                FlightRuleType::Ifr,
                (180.0, 2_500.0, 95.0),
            ),
        ],
    )
    .await;
    let session_id = created.session.session_id.as_str().to_owned();

    let mut ws = trainer_client
        .connect_ws(trainer.trainer_token.as_str(), &session_id)
        .await
        .unwrap();
    assert!(matches!(read_event(&mut ws).await, ServerEvent::Hello(_)));
    assert!(matches!(
        read_event(&mut ws).await,
        ServerEvent::SessionState(_)
    ));

    // A320: force RIGHT turn from 360° to 270°, climb to 4,000 ft, accel to 220 kt.
    send_trainer(
        &mut ws,
        &session_id,
        "h1",
        TrainerCommand::AssignHeading {
            aircraft_id: AircraftId::new(a320_id),
            heading_deg: 270,
            turn_direction: TurnDirection::Right,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, a320_id, |a| {
        a.physical.airborne_targets.and_then(|t| t.heading_deg) == Some(270)
    })
    .await;

    send_trainer(
        &mut ws,
        &session_id,
        "a1",
        TrainerCommand::AssignAltitude {
            aircraft_id: AircraftId::new(a320_id),
            altitude_ft: 4_000,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, a320_id, |a| {
        a.physical.airborne_targets.and_then(|t| t.altitude_ft) == Some(4_000)
    })
    .await;

    send_trainer(
        &mut ws,
        &session_id,
        "s1",
        TrainerCommand::AssignSpeed {
            aircraft_id: AircraftId::new(a320_id),
            speed_kt: Some(220),
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, a320_id, |a| {
        a.physical.airborne_targets.and_then(|t| t.speed_kt) == Some(220)
    })
    .await;

    // B738: descend to 3,000 ft and slow to 170 kt.
    send_trainer(
        &mut ws,
        &session_id,
        "a2",
        TrainerCommand::AssignAltitude {
            aircraft_id: AircraftId::new(b738_id),
            altitude_ft: 3_000,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, b738_id, |a| {
        a.physical.airborne_targets.and_then(|t| t.altitude_ft) == Some(3_000)
    })
    .await;

    send_trainer(
        &mut ws,
        &session_id,
        "s2",
        TrainerCommand::AssignSpeed {
            aircraft_id: AircraftId::new(b738_id),
            speed_kt: Some(170),
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, b738_id, |a| {
        a.physical.airborne_targets.and_then(|t| t.speed_kt) == Some(170)
    })
    .await;

    // C172 (IFR): turn left to 090°, climb to 3,500 ft, speed 110 kt.
    send_trainer(
        &mut ws,
        &session_id,
        "h3",
        TrainerCommand::AssignHeading {
            aircraft_id: AircraftId::new(c172_ifr_id),
            heading_deg: 90,
            turn_direction: TurnDirection::Left,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, c172_ifr_id, |a| {
        a.physical.airborne_targets.and_then(|t| t.heading_deg) == Some(90)
    })
    .await;

    send_trainer(
        &mut ws,
        &session_id,
        "a3",
        TrainerCommand::AssignAltitude {
            aircraft_id: AircraftId::new(c172_ifr_id),
            altitude_ft: 3_500,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, c172_ifr_id, |a| {
        a.physical.airborne_targets.and_then(|t| t.altitude_ft) == Some(3_500)
    })
    .await;

    send_trainer(
        &mut ws,
        &session_id,
        "s3",
        TrainerCommand::AssignSpeed {
            aircraft_id: AircraftId::new(c172_ifr_id),
            speed_kt: Some(110),
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, c172_ifr_id, |a| {
        a.physical.airborne_targets.and_then(|t| t.speed_kt) == Some(110)
    })
    .await;

    let step_ticks = |ticks: usize| {
        let mut rec = session_arc.lock().unwrap();
        for _ in 0..ticks {
            let _ = step_session(&mut rec, SIM_TICK_SECS);
        }
    };
    let snapshot_aircraft = |id: &str| {
        let rec = session_arc.lock().unwrap();
        rec.aircraft
            .iter()
            .find(|a| a.aircraft_id.as_str() == id)
            .cloned()
            .expect("aircraft present")
    };

    // Step 5 seconds: verify monotonic multi-tick motion (no single-tick snapping) & right turn.
    step_ticks(5);
    let a320_mid = snapshot_aircraft(a320_id);
    assert!(
        a320_mid.physical.heading_deg > 5.0 && a320_mid.physical.heading_deg < 45.0,
        "A320 right turn from 360° should sweep clockwise into 005..045°, got {}",
        a320_mid.physical.heading_deg
    );
    assert!(
        a320_mid.physical.altitude_ft > 2_050.0 && a320_mid.physical.altitude_ft < 2_400.0,
        "A320 climb should be finite over 5s, got {}",
        a320_mid.physical.altitude_ft
    );
    assert!(
        a320_mid.physical.ground_speed_kt > 185.0 && a320_mid.physical.ground_speed_kt < 205.0,
        "A320 speed should accelerate smoothly at {} kt/s, got {}",
        A320_PERFORMANCE.accel_kt_per_sec,
        a320_mid.physical.ground_speed_kt
    );
    assert_eq!(
        a320_mid.physical.air_speed_kt,
        Some(a320_mid.physical.ground_speed_kt)
    );
    // Student marks must remain completely untouched (§5).
    assert_eq!(a320_mid.student.assigned_altitude_ft, Some(4_000));
    assert_eq!(a320_mid.student.scratchpad.as_deref(), Some("TWR"));

    let b738_mid = snapshot_aircraft(b738_id);
    assert!(
        b738_mid.physical.altitude_ft < 4_950.0 && b738_mid.physical.altitude_ft > 4_600.0,
        "B738 descent should be finite at {} fpm, got {}",
        B737_800_PERFORMANCE.descent_fpm,
        b738_mid.physical.altitude_ft
    );
    assert!(
        b738_mid.physical.ground_speed_kt < 235.0 && b738_mid.physical.ground_speed_kt > 220.0,
        "B738 speed should decelerate finitely at {} kt/s, got {}",
        B737_800_PERFORMANCE.decel_kt_per_sec,
        b738_mid.physical.ground_speed_kt
    );

    let c172_mid = snapshot_aircraft(c172_ifr_id);
    assert!(
        c172_mid.physical.heading_deg < 175.0 && c172_mid.physical.heading_deg > 140.0,
        "C172 left turn from 180° to 090° should decrease heading smoothly, got {}",
        c172_mid.physical.heading_deg
    );
    assert!(
        c172_mid.physical.ground_speed_kt > 98.0 && c172_mid.physical.ground_speed_kt < 108.0,
        "C172 speed should accelerate smoothly at {} kt/s, got {}",
        C172_PERFORMANCE.accel_kt_per_sec,
        c172_mid.physical.ground_speed_kt
    );

    // Step 120 more ticks to complete turns, climbs, descents, and speed changes.
    step_ticks(120);
    let a320_end = snapshot_aircraft(a320_id);
    assert!((a320_end.physical.heading_deg - 270.0).abs() < 0.5);
    assert!((a320_end.physical.altitude_ft - 4_000.0).abs() < 1.0);
    assert!((a320_end.physical.ground_speed_kt - 220.0).abs() < 0.5);

    // Resume normal phase speed on A320 at 4,000 ft -> smoothly accelerates to 250 kt (FL100 cap).
    send_trainer(
        &mut ws,
        &session_id,
        "s_resume",
        TrainerCommand::AssignSpeed {
            aircraft_id: AircraftId::new(a320_id),
            speed_kt: None,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, a320_id, |a| {
        a.physical
            .airborne_targets
            .and_then(|t| t.speed_kt)
            .is_none()
    })
    .await;
    step_ticks(25);
    let a320_resumed = snapshot_aircraft(a320_id);
    assert!((a320_resumed.physical.ground_speed_kt - 250.0).abs() < 0.5);
}

#[tokio::test]
async fn heading_vector_cancels_approach_and_works_smoothly_after_go_around() {
    let server = TestServer::start(base_config()).await;
    let mut trainer_client = TestClient::new(server.http_base(), server.ws_base());
    let trainer = trainer_client
        .trainer_login(TEST_TRAINER_HASH)
        .await
        .unwrap();

    let id = "ac_ga";
    let (created, session_arc) = create_deterministic_session(
        &server,
        &mut trainer_client,
        trainer.trainer_token.as_str(),
        "go-around-vectoring",
        vec![airborne_aircraft(
            id,
            "AUI505",
            "B738",
            WakeTurbulenceCategory::Medium,
            FlightRuleType::Ifr,
            (360.0, 1_800.0, 165.0),
        )],
    )
    .await;
    let session_id = created.session.session_id.as_str().to_owned();

    let mut ws = trainer_client
        .connect_ws(trainer.trainer_token.as_str(), &session_id)
        .await
        .unwrap();
    assert!(matches!(read_event(&mut ws).await, ServerEvent::Hello(_)));
    assert!(matches!(
        read_event(&mut ws).await,
        ServerEvent::SessionState(_)
    ));

    // 1. Start landing approach -> then heading vector cancels landing clearance cleanly.
    send_trainer(
        &mut ws,
        &session_id,
        "land1",
        TrainerCommand::Land {
            aircraft_id: AircraftId::new(id),
            anchor_id: GroundAnchorId::new("RWY-36R-TDZ"),
            option: LandingOption::FullStop,
        },
    )
    .await;
    let on_approach = wait_for_aircraft(&mut ws, id, |a| {
        matches!(
            a.physical.runway_clearance,
            Some(RunwayClearance::Landing { .. })
        )
    })
    .await;
    assert!(on_approach.physical.runway_clearance.is_some());

    send_trainer(
        &mut ws,
        &session_id,
        "vec1",
        TrainerCommand::AssignHeading {
            aircraft_id: AircraftId::new(id),
            heading_deg: 0, // normalized to 360
            turn_direction: TurnDirection::Shortest,
        },
    )
    .await;
    let vectored = wait_for_aircraft(&mut ws, id, |a| {
        a.physical.runway_clearance.is_none()
            && a.physical.airborne_targets.and_then(|t| t.heading_deg) == Some(360)
    })
    .await;
    assert_eq!(vectored.physical.runway_clearance, None);

    // 2. Trigger go-around, then assign left turn heading 275° and climb to 3,000 ft.
    send_trainer(
        &mut ws,
        &session_id,
        "ga1",
        TrainerCommand::TriggerGoAround {
            aircraft_id: AircraftId::new(id),
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, id, |a| {
        a.physical.airborne_targets.and_then(|t| t.altitude_ft) == Some(2_800)
    })
    .await;

    send_trainer(
        &mut ws,
        &session_id,
        "vec_ga",
        TrainerCommand::AssignHeading {
            aircraft_id: AircraftId::new(id),
            heading_deg: 275,
            turn_direction: TurnDirection::Left,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, id, |a| {
        a.physical.airborne_targets.and_then(|t| t.heading_deg) == Some(275)
    })
    .await;

    send_trainer(
        &mut ws,
        &session_id,
        "alt_ga",
        TrainerCommand::AssignAltitude {
            aircraft_id: AircraftId::new(id),
            altitude_ft: 3_000,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut ws, id, |a| {
        a.physical.airborne_targets.and_then(|t| t.altitude_ft) == Some(3_000)
    })
    .await;

    {
        let mut rec = session_arc.lock().unwrap();
        for _ in 0..60 {
            let _ = step_session(&mut rec, SIM_TICK_SECS);
        }
    }
    let after_ga = session_arc.lock().unwrap().aircraft[0].clone();
    assert!((after_ga.physical.heading_deg - 275.0).abs() < 0.5);
    assert!((after_ga.physical.altitude_ft - 3_000.0).abs() < 5.0);
}

#[tokio::test]
async fn accepts_vfr_vectoring_and_rejects_out_of_envelope_inputs_and_student_commands() {
    let server = TestServer::start(base_config()).await;
    let mut trainer_client = TestClient::new(server.http_base(), server.ws_base());
    let trainer = trainer_client
        .trainer_login(TEST_TRAINER_HASH)
        .await
        .unwrap();

    let ifr_id = "ac_ifr";
    let vfr_id = "ac_vfr";
    let (created, _session_arc) = create_deterministic_session(
        &server,
        &mut trainer_client,
        trainer.trainer_token.as_str(),
        "vector-validation",
        vec![
            airborne_aircraft(
                ifr_id,
                "AUI777",
                "A320",
                WakeTurbulenceCategory::Medium,
                FlightRuleType::Ifr,
                (360.0, 3_000.0, 200.0),
            ),
            airborne_aircraft(
                vfr_id,
                "URVFR1",
                "C172",
                WakeTurbulenceCategory::Light,
                FlightRuleType::Vfr,
                (360.0, 1_500.0, 90.0),
            ),
        ],
    )
    .await;
    let session_id = created.session.session_id.as_str().to_owned();

    let mut trainer_ws = trainer_client
        .connect_ws(trainer.trainer_token.as_str(), &session_id)
        .await
        .unwrap();
    assert!(matches!(
        read_event(&mut trainer_ws).await,
        ServerEvent::Hello(_)
    ));
    assert!(matches!(
        read_event(&mut trainer_ws).await,
        ServerEvent::SessionState(_)
    ));

    // VFR aircraft outside a pattern accept all three airborne vectoring commands.
    for (corr, cmd) in [
        (
            "vfr_h",
            TrainerCommand::AssignHeading {
                aircraft_id: AircraftId::new(vfr_id),
                heading_deg: 270,
                turn_direction: TurnDirection::Shortest,
            },
        ),
        (
            "vfr_a",
            TrainerCommand::AssignAltitude {
                aircraft_id: AircraftId::new(vfr_id),
                altitude_ft: 2_500,
            },
        ),
        (
            "vfr_s",
            TrainerCommand::AssignSpeed {
                aircraft_id: AircraftId::new(vfr_id),
                speed_kt: Some(100),
            },
        ),
    ] {
        send_trainer(&mut trainer_ws, &session_id, corr, cmd).await;
        timeout(Duration::from_secs(5), async {
            loop {
                match read_event(&mut trainer_ws).await {
                    ServerEvent::AircraftUpdated(payload)
                        if payload.aircraft.aircraft_id.as_str() == vfr_id =>
                    {
                        break;
                    }
                    ServerEvent::CommandRejected(rejected) => panic!("{corr}: {rejected:?}"),
                    _ => {}
                }
            }
        })
        .await
        .expect("timed out waiting for the VFR aircraft update");
    }

    // Out-of-bounds heading, altitude, and speed for IFR A320 must be rejected.
    for (corr, cmd) in [
        (
            "bad_h",
            TrainerCommand::AssignHeading {
                aircraft_id: AircraftId::new(ifr_id),
                heading_deg: 365,
                turn_direction: TurnDirection::Shortest,
            },
        ),
        (
            "bad_a_neg",
            TrainerCommand::AssignAltitude {
                aircraft_id: AircraftId::new(ifr_id),
                altitude_ft: -100,
            },
        ),
        (
            "bad_a_high",
            TrainerCommand::AssignAltitude {
                aircraft_id: AircraftId::new(ifr_id),
                altitude_ft: 50_000,
            },
        ),
        (
            "bad_s_low",
            TrainerCommand::AssignSpeed {
                aircraft_id: AircraftId::new(ifr_id),
                speed_kt: Some(90),
            },
        ),
        (
            "bad_s_high",
            TrainerCommand::AssignSpeed {
                aircraft_id: AircraftId::new(ifr_id),
                speed_kt: Some(550),
            },
        ),
    ] {
        send_trainer(&mut trainer_ws, &session_id, corr, cmd).await;
        let (code, _) = wait_for_rejection(&mut trainer_ws, corr).await;
        assert_eq!(code, "bad_request");
    }

    // Student sending TrainerCommand::AssignHeading must be rejected with FORBIDDEN.
    let mut student_client = TestClient::new(server.http_base(), server.ws_base());
    let student = student_client
        .join_student(created.session.session_hash.as_str())
        .await
        .unwrap();
    let mut student_ws = student_client
        .connect_ws(student.student_token.as_str(), &session_id)
        .await
        .unwrap();
    assert!(matches!(
        read_event(&mut student_ws).await,
        ServerEvent::Hello(_)
    ));
    assert!(matches!(
        read_event(&mut student_ws).await,
        ServerEvent::SessionState(_)
    ));

    send_trainer(
        &mut student_ws,
        &session_id,
        "stu_h",
        TrainerCommand::AssignHeading {
            aircraft_id: AircraftId::new(ifr_id),
            heading_deg: 180,
            turn_direction: TurnDirection::Shortest,
        },
    )
    .await;
    let (code, _) = wait_for_rejection(&mut student_ws, "stu_h").await;
    assert_eq!(code, "forbidden");
}
