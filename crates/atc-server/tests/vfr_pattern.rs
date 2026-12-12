use std::time::Duration;

use atc_server::sim::{step_session, SIM_TICK_SECS};
use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LandingOption, MovementMode,
    PhysicalAircraftState, RunwayClearance, SquawkMode, StudentAircraftState,
    WakeTurbulenceCategory,
};
use atc_shared::ground::{AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState};
use atc_shared::ids::{AircraftId, GroundAnchorId};
use atc_shared::pattern::{
    PatternDeparture, PatternDirection, PatternJoinMode, PatternLeg, PatternManeuver,
    TrafficPatternDefinition, TrafficPatternGeometry, DEFAULT_BASE_EXTENSION_NM,
    DEFAULT_DOWNWIND_OFFSET_NM, DEFAULT_PATTERN_HEIGHT_FT, DEFAULT_UPWIND_EXTENSION_NM,
    UPWIND_TURN_MIN_HEIGHT_FT,
};
use atc_shared::protocol::{
    CreateSessionRequest, CreateSessionResponse, ServerEvent, TrainerCommand, WsEnvelope,
};
use atc_shared::role::StudentPositionType;
use atc_shared::session::SessionState;
use atc_shared::VfrReportingPoint;
use atc_test_support::client::{next_ws_text, TestClient, WsStream};
use atc_test_support::fixtures::{base_config, TEST_TRAINER_HASH};
use atc_test_support::server::TestServer;
use futures_util::SinkExt;
use serde_json::json;
use tokio::time::timeout;

const TORA_36L: (f64, f64) = (50.321_247_5, 30.879_337_5);
const TDZ_36L: (f64, f64) = (50.324_584_2, 30.879_592_4);
const TDZ_18R: (f64, f64) = (50.348_259_5, 30.881_309_3);
const TORA_18R: (f64, f64) = (50.351_713_9, 30.881_580_6);

fn anchor(id: &str, (lat_deg, lon_deg): (f64, f64), caps: Vec<AnchorCapability>) -> GroundAnchor {
    GroundAnchor {
        id: GroundAnchorId::new(id),
        lat_deg,
        lon_deg,
        speed_class: AnchorSpeedClass::Main,
        capabilities: caps,
    }
}

fn ukbb_anchors() -> Vec<GroundAnchor> {
    use AnchorCapability::{Taxi, Tdz, Tora};
    vec![
        anchor("RWY-36L-TORA", TORA_36L, vec![Taxi, Tora]),
        anchor("RWY-36L-TDZ", TDZ_36L, vec![Tdz]),
        anchor("RWY-18R-TDZ", TDZ_18R, vec![Tdz]),
        anchor("RWY-18R-TORA", TORA_18R, vec![Taxi, Tora]),
    ]
}

fn ukbb_patterns() -> Vec<TrafficPatternDefinition> {
    vec![
        TrafficPatternDefinition {
            runway: "36L".into(),
            direction: PatternDirection::Left,
            pattern_altitude_ft: DEFAULT_PATTERN_HEIGHT_FT,
            downwind_offset_nm: DEFAULT_DOWNWIND_OFFSET_NM,
            upwind_extension_nm: DEFAULT_UPWIND_EXTENSION_NM,
            base_extension_nm: DEFAULT_BASE_EXTENSION_NM,
        },
        TrafficPatternDefinition {
            runway: "18R".into(),
            direction: PatternDirection::Right,
            pattern_altitude_ft: DEFAULT_PATTERN_HEIGHT_FT,
            downwind_offset_nm: DEFAULT_DOWNWIND_OFFSET_NM,
            upwind_extension_nm: DEFAULT_UPWIND_EXTENSION_NM,
            base_extension_nm: DEFAULT_BASE_EXTENSION_NM,
        },
    ]
}

fn vfr_aircraft(
    id: &str,
    (lat_deg, lon_deg): (f64, f64),
    heading_deg: f32,
    ground_state: GroundState,
    altitude_ft: f32,
) -> AircraftState {
    let airborne = ground_state == GroundState::Flight;
    AircraftState {
        aircraft_id: AircraftId::new(id),
        origin: AircraftOrigin::Scenario,
        callsign: id.to_ascii_uppercase(),
        aircraft_type: "C172".into(),
        wake_turbulence: WakeTurbulenceCategory::Light,
        flight_plan: FlightPlan {
            flight_rules: FlightRuleType::Vfr,
            departure_airfield: "UKBB".into(),
            destination_airfield: "UKBB".into(),
            alternate_airfield: None,
            cruise_altitude_ft: Some(1_000),
            route: String::new(),
            remarks: String::new(),
        },
        physical: PhysicalAircraftState {
            lat_deg,
            lon_deg,
            heading_deg,
            altitude_ft,
            ground_speed_kt: if airborne { 90.0 } else { 0.0 },
            air_speed_kt: airborne.then_some(90.0),
            vertical_speed_fpm: 0.0,
            movement_mode: if airborne {
                MovementMode::Airborne
            } else {
                MovementMode::Holding
            },
            squawk_mode: SquawkMode::Charlie,
            squawk_code: Some("7000".into()),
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
        "sent_at": "2026-12-11T12:00:00Z",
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
    timeout(Duration::from_secs(6), async {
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

async fn wait_for_rejection(ws: &mut WsStream, corr: &str) -> String {
    timeout(Duration::from_secs(5), async {
        loop {
            if let ServerEvent::CommandRejected(rejected) = read_event(ws).await {
                if rejected.correlation_id == corr {
                    return rejected.code;
                }
            }
        }
    })
    .await
    .expect("timed out waiting for command rejection")
}

#[tokio::test]
async fn vfr_pattern_commands_sync_end_to_end_and_reject_unauthorized_or_invalid_requests() {
    let server = TestServer::start(base_config()).await;
    let mut trainer_client = TestClient::new(server.http_base(), server.ws_base());
    let trainer = trainer_client
        .trainer_login(TEST_TRAINER_HASH)
        .await
        .unwrap();

    let created: CreateSessionResponse = trainer_client
        .http
        .post(format!("{}/api/v1/sessions", trainer_client.http_base))
        .bearer_auth(trainer.trainer_token.as_str())
        .json(&CreateSessionRequest {
            name: "ukbb-vfr-pattern".into(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("UKBB".into()),
            active_runway: Some("36L".into()),
            metar: Some("UKBB 111200Z 36005KT CAVOK".into()),
            initial_aircraft: vec![
                vfr_aircraft("urvfr1", TORA_36L, 3.0, GroundState::DepReady, 0.0),
                vfr_aircraft(
                    "urvfr2",
                    (50.335, 30.848),
                    183.0,
                    GroundState::Flight,
                    1_000.0,
                ),
            ],
            ground_anchors: ukbb_anchors(),
            atc_positions: Vec::new(),
            traffic_patterns: ukbb_patterns(),
            vfr_points: vec![VfrReportingPoint {
                name: "BRAVO".into(),
                lat_deg: 50.335,
                lon_deg: 30.820,
                altitude_ft: Some(1_000),
            }],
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

    let mut student_client = TestClient::new(server.http_base(), server.ws_base());
    let student = student_client
        .join_student(created.session.session_hash.as_str())
        .await
        .unwrap();

    let mut trainer_ws = trainer_client
        .connect_ws(trainer.trainer_token.as_str(), &session_id)
        .await
        .unwrap();
    let mut student_ws = student_client
        .connect_ws(student.student_token.as_str(), &session_id)
        .await
        .unwrap();

    // Both clients receive Hello + SessionState containing the published UKBB 36L/18R patterns.
    for ws in [&mut trainer_ws, &mut student_ws] {
        assert!(matches!(read_event(ws).await, ServerEvent::Hello(_)));
        let ServerEvent::SessionState(snapshot) = read_event(ws).await else {
            panic!("expected SessionState");
        };
        assert_eq!(snapshot.traffic_patterns.len(), 2);
        assert_eq!(snapshot.traffic_patterns[0].runway, "36L");
        assert_eq!(
            snapshot.traffic_patterns[0].direction,
            PatternDirection::Left
        );
        assert_eq!(snapshot.traffic_patterns[1].runway, "18R");
        assert_eq!(
            snapshot.traffic_patterns[1].direction,
            PatternDirection::Right
        );
        assert_eq!(snapshot.vfr_points.len(), 1);
    }

    // 1. Takeoff into pattern uses UKBB published 36L left-hand direction.
    send_trainer(
        &mut trainer_ws,
        &session_id,
        "tkof_pat",
        TrainerCommand::TakeoffIntoPattern {
            aircraft_id: AircraftId::new("urvfr1"),
            direction: None,
        },
    )
    .await;
    let ac1 = wait_for_aircraft(&mut student_ws, "urvfr1", |ac| {
        ac.physical.traffic_pattern.is_some()
    })
    .await;
    let tp1 = ac1.physical.traffic_pattern.as_ref().unwrap();
    assert_eq!(tp1.runway, "36L");
    assert_eq!(tp1.direction, PatternDirection::Left);
    assert_eq!(tp1.leg, PatternLeg::Upwind);
    assert_eq!(ac1.student.scratchpad.as_deref(), Some("TWR"));

    // 2. Join airborne aircraft onto DOWNWIND -> Land rejected on DOWNWIND -> Extend Downwind ->
    //    Orbit Left -> Resume (back to DOWNWIND) -> Extend Downwind -> Resume (to BASE-TO-FINAL) ->
    //    Land accepted on BASE-TO-FINAL!
    send_trainer(
        &mut trainer_ws,
        &session_id,
        "join_dw",
        TrainerCommand::JoinTrafficPattern {
            aircraft_id: AircraftId::new("urvfr2"),
            runway: "36L".into(),
            direction: None,
            join: PatternJoinMode::Direct {
                leg: PatternLeg::Downwind,
            },
        },
    )
    .await;
    let ac2 = wait_for_aircraft(&mut student_ws, "urvfr2", |ac| {
        ac.physical
            .traffic_pattern
            .as_ref()
            .is_some_and(|tp| tp.leg == PatternLeg::Downwind)
    })
    .await;
    assert_eq!(ac2.student.scratchpad.as_deref(), Some("TWR"));

    // Landing on DOWNWIND is rejected.
    send_trainer(
        &mut trainer_ws,
        &session_id,
        "bad_land_dw",
        TrainerCommand::Land {
            aircraft_id: AircraftId::new("urvfr2"),
            anchor_id: GroundAnchorId::new("RWY-36L-TDZ"),
            option: LandingOption::FullStop,
        },
    )
    .await;
    assert_eq!(
        wait_for_rejection(&mut trainer_ws, "bad_land_dw").await,
        "bad_request"
    );

    // Extend downwind, then orbit left, then resume, then extend downwind, then resume to BASE-TO-FINAL.
    send_trainer(
        &mut trainer_ws,
        &session_id,
        "ext_dw_1",
        TrainerCommand::ExtendDownwind {
            aircraft_id: AircraftId::new("urvfr2"),
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut student_ws, "urvfr2", |ac| {
        ac.physical
            .traffic_pattern
            .as_ref()
            .is_some_and(|tp| tp.maneuver == PatternManeuver::ExtendedDownwind)
    })
    .await;

    send_trainer(
        &mut trainer_ws,
        &session_id,
        "orbit_l",
        TrainerCommand::OrbitPattern {
            aircraft_id: AircraftId::new("urvfr2"),
            direction: PatternDirection::Left,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut student_ws, "urvfr2", |ac| {
        ac.physical
            .traffic_pattern
            .as_ref()
            .is_some_and(|tp| tp.maneuver == PatternManeuver::OrbitLeft)
    })
    .await;

    send_trainer(
        &mut trainer_ws,
        &session_id,
        "resume_orbit",
        TrainerCommand::ResumePattern {
            aircraft_id: AircraftId::new("urvfr2"),
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut student_ws, "urvfr2", |ac| {
        ac.physical.traffic_pattern.as_ref().is_some_and(|tp| {
            tp.leg == PatternLeg::Downwind && tp.maneuver == PatternManeuver::Normal
        })
    })
    .await;

    send_trainer(
        &mut trainer_ws,
        &session_id,
        "ext_dw_2",
        TrainerCommand::ExtendDownwind {
            aircraft_id: AircraftId::new("urvfr2"),
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut student_ws, "urvfr2", |ac| {
        ac.physical
            .traffic_pattern
            .as_ref()
            .is_some_and(|tp| tp.maneuver == PatternManeuver::ExtendedDownwind)
    })
    .await;

    send_trainer(
        &mut trainer_ws,
        &session_id,
        "turn_base",
        TrainerCommand::ResumePattern {
            aircraft_id: AircraftId::new("urvfr2"),
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut student_ws, "urvfr2", |ac| {
        ac.physical.traffic_pattern.as_ref().is_some_and(|tp| {
            tp.leg == PatternLeg::BaseToFinal && tp.maneuver == PatternManeuver::Normal
        })
    })
    .await;

    // Now landing on BASE-TO-FINAL succeeds.
    send_trainer(
        &mut trainer_ws,
        &session_id,
        "land_bf",
        TrainerCommand::Land {
            aircraft_id: AircraftId::new("urvfr2"),
            anchor_id: GroundAnchorId::new("RWY-36L-TDZ"),
            option: LandingOption::TouchAndGo,
        },
    )
    .await;
    let cleared = wait_for_aircraft(&mut student_ws, "urvfr2", |ac| {
        ac.physical.runway_clearance
            == Some(RunwayClearance::Landing {
                runway: "36L".into(),
                option: LandingOption::TouchAndGo,
            })
    })
    .await;
    assert_eq!(cleared.student.scratchpad.as_deref(), Some("TWR"));

    // 3. Student attempting a VFR pattern TrainerCommand is rejected as forbidden without mutation.
    send_trainer(
        &mut student_ws,
        &session_id,
        "student_forbid",
        TrainerCommand::DepartTrafficPattern {
            aircraft_id: AircraftId::new("urvfr2"),
            departure: PatternDeparture::ViaVfrPoint {
                point_name: "BRAVO".into(),
            },
        },
    )
    .await;
    assert_eq!(
        wait_for_rejection(&mut student_ws, "student_forbid").await,
        "forbidden"
    );

    // 4. Trainer departs pattern toward VFR reporting point BRAVO.
    send_trainer(
        &mut trainer_ws,
        &session_id,
        "depart_vfr",
        TrainerCommand::DepartTrafficPattern {
            aircraft_id: AircraftId::new("urvfr2"),
            departure: PatternDeparture::ViaVfrPoint {
                point_name: "BRAVO".into(),
            },
        },
    )
    .await;
    let departed = wait_for_aircraft(&mut student_ws, "urvfr2", |ac| {
        ac.physical.traffic_pattern.is_none()
    })
    .await;
    assert_eq!(departed.physical.runway_clearance, None);
    assert_eq!(departed.student.scratchpad.as_deref(), Some("TWR"));

    // Snapshot confirms student state was never mutated by any VFR pattern command.
    let snapshot: SessionState = trainer_client
        .http
        .get(format!(
            "{}/api/v1/sessions/{session_id}",
            trainer_client.http_base
        ))
        .bearer_auth(trainer.trainer_token.as_str())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    for ac in &snapshot.aircraft {
        assert_eq!(ac.student.scratchpad.as_deref(), Some("TWR"));
    }
}

#[tokio::test]
async fn traffic_pattern_from_tora_with_downwind_orbit_reintegrates_and_lands() {
    let server = TestServer::start(base_config()).await;
    let mut trainer_client = TestClient::new(server.http_base(), server.ws_base());
    let trainer = trainer_client
        .trainer_login(TEST_TRAINER_HASH)
        .await
        .unwrap();

    let anchors = ukbb_anchors();
    let patterns = ukbb_patterns();
    let geom = TrafficPatternGeometry::resolve(&anchors, &patterns, "36L", None).unwrap();

    let created: CreateSessionResponse = trainer_client
        .http
        .post(format!("{}/api/v1/sessions", trainer_client.http_base))
        .bearer_auth(trainer.trainer_token.as_str())
        .json(&CreateSessionRequest {
            name: "ukbb-36l-full-circuit-orbit-land".into(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("UKBB".into()),
            active_runway: Some("36L".into()),
            metar: Some("UKBB 111200Z 36005KT CAVOK".into()),
            initial_aircraft: vec![vfr_aircraft(
                "urvfr_tp",
                TORA_36L,
                3.0,
                GroundState::DepReady,
                0.0,
            )],
            ground_anchors: anchors,
            atc_positions: Vec::new(),
            traffic_patterns: patterns,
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

    // Step the session deterministically at 1 Hz so the full ~10-minute circuit runs fast.
    let session_arc = server
        .state
        .registry
        .get(&created.session.session_id)
        .expect("created session registered");
    if let Some(task) = session_arc.lock().unwrap().take_sim_task() {
        task.abort();
    }

    let mut student_client = TestClient::new(server.http_base(), server.ws_base());
    let student = student_client
        .join_student(created.session.session_hash.as_str())
        .await
        .unwrap();

    let mut trainer_ws = trainer_client
        .connect_ws(trainer.trainer_token.as_str(), &session_id)
        .await
        .unwrap();
    let mut student_ws = student_client
        .connect_ws(student.student_token.as_str(), &session_id)
        .await
        .unwrap();
    for ws in [&mut trainer_ws, &mut student_ws] {
        assert!(matches!(read_event(ws).await, ServerEvent::Hello(_)));
        assert!(matches!(read_event(ws).await, ServerEvent::SessionState(_)));
    }

    let step_one_sec = || {
        let mut rec = session_arc.lock().unwrap();
        let _ = step_session(&mut rec, SIM_TICK_SECS);
        rec.aircraft[0].physical.clone()
    };

    // 1. Depart from RWY-36L-TORA into the published UKBB west-side left-hand traffic pattern.
    send_trainer(
        &mut trainer_ws,
        &session_id,
        "tkof_tp",
        TrainerCommand::TakeoffIntoPattern {
            aircraft_id: AircraftId::new("urvfr_tp"),
            direction: None,
        },
    )
    .await;
    let started = wait_for_aircraft(&mut student_ws, "urvfr_tp", |ac| {
        ac.physical.traffic_pattern.is_some()
    })
    .await;
    let tp = started.physical.traffic_pattern.as_ref().unwrap();
    assert_eq!(tp.runway, "36L");
    assert_eq!(tp.direction, PatternDirection::Left);
    assert_eq!(tp.leg, PatternLeg::Upwind);

    // 2. Climb on UPWIND until passing both 500 ft height and the departure threshold,
    //    then verify automatic left turn onto CROSSWIND.
    let mut lifted_off = false;
    let mut turned_crosswind = false;
    for _ in 0..250 {
        let p = step_one_sec();
        if p.ground_state == GroundState::Flight {
            lifted_off = true;
        }
        if p.traffic_pattern.as_ref().unwrap().leg == PatternLeg::Crosswind {
            let (along_m, _) = geom.to_local(p.lat_deg, p.lon_deg);
            assert!(
                p.altitude_ft >= UPWIND_TURN_MIN_HEIGHT_FT,
                "turned crosswind below 500 ft: {}",
                p.altitude_ft
            );
            assert!(
                along_m >= geom.departure_end_along_m,
                "turned crosswind before departure end ({along_m} < {})",
                geom.departure_end_along_m
            );
            turned_crosswind = true;
            break;
        }
    }
    assert!(lifted_off && turned_crosswind);

    // 3. Crosswind turns automatically onto west-side DOWNWIND at 1,000 ft.
    let mut reached_downwind = false;
    for _ in 0..200 {
        let p = step_one_sec();
        if p.traffic_pattern.as_ref().unwrap().leg == PatternLeg::Downwind {
            reached_downwind = true;
            break;
        }
    }
    assert!(reached_downwind);

    // Let aircraft stabilize on downwind heading (~183 deg) at 1,000 ft west of 36L.
    let mut on_downwind = session_arc.lock().unwrap().aircraft[0].physical.clone();
    for _ in 0..25 {
        on_downwind = step_one_sec();
    }
    assert_eq!(
        on_downwind.traffic_pattern.as_ref().unwrap().leg,
        PatternLeg::Downwind
    );
    assert!(
        (on_downwind.altitude_ft - DEFAULT_PATTERN_HEIGHT_FT).abs() < 25.0,
        "expected 1,000 ft on downwind, got {}",
        on_downwind.altitude_ft
    );
    assert!(
        on_downwind.lon_deg < geom.tdz_lon_deg - 0.015,
        "expected downwind west of UKBB 36L"
    );

    // 4. On DOWNWIND, instruct aircraft to make 1 left orbit (360°), then resume pattern.
    send_trainer(
        &mut trainer_ws,
        &session_id,
        "orbit_dw",
        TrainerCommand::OrbitPattern {
            aircraft_id: AircraftId::new("urvfr_tp"),
            direction: PatternDirection::Left,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut student_ws, "urvfr_tp", |ac| {
        ac.physical
            .traffic_pattern
            .as_ref()
            .is_some_and(|tp| tp.maneuver == PatternManeuver::OrbitLeft)
    })
    .await;

    let mut turned_deg = 0.0_f64;
    let mut prev_hdg = f64::from(on_downwind.heading_deg);
    let mut orbit_ticks = 0;
    while turned_deg < 360.0 {
        orbit_ticks += 1;
        assert!(orbit_ticks <= 200, "orbit took too long ({turned_deg} deg)");
        let p = step_one_sec();
        assert_eq!(
            p.traffic_pattern.as_ref().unwrap().leg,
            PatternLeg::Downwind
        );
        assert!(
            (p.altitude_ft - DEFAULT_PATTERN_HEIGHT_FT).abs() < 25.0,
            "orbit should maintain 1,000 ft pattern height, got {}",
            p.altitude_ft
        );
        let hdg = f64::from(p.heading_deg);
        let ccw_step = (prev_hdg - hdg).rem_euclid(360.0);
        assert!(
            ccw_step > 0.5 && ccw_step <= 3.5,
            "unexpected left turn step {ccw_step}"
        );
        turned_deg += ccw_step;
        prev_hdg = hdg;
    }

    // Resume pattern after 1 complete 360° orbit -> re-integrates into DOWNWIND.
    send_trainer(
        &mut trainer_ws,
        &session_id,
        "resume_after_orbit",
        TrainerCommand::ResumePattern {
            aircraft_id: AircraftId::new("urvfr_tp"),
        },
    )
    .await;
    let resumed = wait_for_aircraft(&mut student_ws, "urvfr_tp", |ac| {
        ac.physical.traffic_pattern.as_ref().is_some_and(|tp| {
            tp.leg == PatternLeg::Downwind && tp.maneuver == PatternManeuver::Normal
        })
    })
    .await;
    assert_eq!(
        resumed.physical.traffic_pattern.as_ref().unwrap().leg,
        PatternLeg::Downwind
    );

    // 5. Aircraft continues DOWNWIND and automatically turns onto BASE-TO-FINAL.
    let mut reached_base_to_final = false;
    for _ in 0..250 {
        let p = step_one_sec();
        if p.traffic_pattern.as_ref().unwrap().leg == PatternLeg::BaseToFinal {
            reached_base_to_final = true;
            break;
        }
    }
    assert!(
        reached_base_to_final,
        "aircraft did not turn BASE-TO-FINAL after orbit"
    );

    // 6. On BASE-TO-FINAL, issue FullStop landing clearance over WebSocket and verify touchdown + stop.
    send_trainer(
        &mut trainer_ws,
        &session_id,
        "land_36l",
        TrainerCommand::Land {
            aircraft_id: AircraftId::new("urvfr_tp"),
            anchor_id: GroundAnchorId::new("RWY-36L-TDZ"),
            option: LandingOption::FullStop,
        },
    )
    .await;
    let _ = wait_for_aircraft(&mut student_ws, "urvfr_tp", |ac| {
        ac.physical.runway_clearance
            == Some(RunwayClearance::Landing {
                runway: "36L".into(),
                option: LandingOption::FullStop,
            })
    })
    .await;

    let mut touched_down = false;
    let mut stopped_on_runway = false;
    for _ in 0..400 {
        let p = step_one_sec();
        if !touched_down && p.movement_mode == MovementMode::LandingRoll {
            touched_down = true;
            assert_eq!(p.altitude_ft, 0.0);
            assert_eq!(p.ground_state, GroundState::Arrived);
            assert_eq!(p.traffic_pattern, None);
            let (along_m, side_m) = geom.to_local(p.lat_deg, p.lon_deg);
            assert!(
                along_m.hypot(side_m) < 200.0,
                "touchdown too far from RWY-36L-TDZ: ({along_m}, {side_m})"
            );
        }
        if touched_down && p.movement_mode == MovementMode::Holding {
            assert_eq!(p.ground_speed_kt, 0.0);
            assert_eq!(p.ground_state, GroundState::Arrived);
            assert_eq!(p.runway_clearance, None);
            assert_eq!(p.traffic_pattern, None);
            stopped_on_runway = true;
            break;
        }
    }
    assert!(touched_down, "aircraft never touched down at RWY-36L-TDZ");
    assert!(
        stopped_on_runway,
        "aircraft never completed landing roll to a stop"
    );

    // 7. Canonical HTTP snapshot confirms final landed state and untouched student marks.
    let final_state: SessionState = trainer_client
        .http
        .get(format!(
            "{}/api/v1/sessions/{session_id}",
            trainer_client.http_base
        ))
        .bearer_auth(trainer.trainer_token.as_str())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let final_ac = &final_state.aircraft[0];
    assert_eq!(final_ac.physical.ground_state, GroundState::Arrived);
    assert_eq!(final_ac.physical.movement_mode, MovementMode::Holding);
    assert_eq!(final_ac.physical.altitude_ft, 0.0);
    assert_eq!(final_ac.physical.ground_speed_kt, 0.0);
    assert_eq!(final_ac.physical.traffic_pattern, None);
    assert_eq!(final_ac.physical.runway_clearance, None);
    assert_eq!(final_ac.student.scratchpad.as_deref(), Some("TWR"));
}
