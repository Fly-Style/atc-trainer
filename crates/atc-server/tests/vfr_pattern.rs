use std::time::Duration;

use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPlan, FlightRuleType, LandingOption, MovementMode,
    PhysicalAircraftState, RunwayClearance, SquawkMode, StudentAircraftState,
    WakeTurbulenceCategory,
};
use atc_shared::fixtures::ground_anchor;
use atc_shared::ground::{AnchorCapability, GroundAnchor, GroundState};
use atc_shared::ids::{AircraftId, GroundAnchorId};
use atc_shared::pattern::{
    PatternDeparture, PatternDirection, PatternJoinMode, PatternLeg, PatternManeuver,
    TrafficPatternDefinition, DEFAULT_BASE_EXTENSION_NM, DEFAULT_DOWNWIND_OFFSET_NM,
    DEFAULT_PATTERN_HEIGHT_FT, DEFAULT_UPWIND_EXTENSION_NM,
};
use atc_shared::protocol::{
    CreateSessionRequest, CreateSessionResponse, ServerEvent, TrainerCommand,
};
use atc_shared::role::StudentPositionType;
use atc_shared::session::SessionState;
use atc_shared::VfrReportingPoint;
use atc_test_support::client::{next_server_event, send_trainer_command, TestClient, WsStream};
use atc_test_support::fixtures::{base_config, TEST_TRAINER_HASH};
use atc_test_support::server::TestServer;
use tokio::time::timeout;

const TORA_36L: (f64, f64) = (50.321_247_5, 30.879_337_5);
const TDZ_36L: (f64, f64) = (50.324_584_2, 30.879_592_4);
const TDZ_18R: (f64, f64) = (50.348_259_5, 30.881_309_3);
const TORA_18R: (f64, f64) = (50.351_713_9, 30.881_580_6);

fn ukbb_anchors() -> Vec<GroundAnchor> {
    use AnchorCapability::{Taxi, Tdz, Tora};
    vec![
        ground_anchor("RWY-36L-TORA", TORA_36L.0, TORA_36L.1, vec![Taxi, Tora]),
        ground_anchor("RWY-36L-TDZ", TDZ_36L.0, TDZ_36L.1, vec![Tdz]),
        ground_anchor("RWY-18R-TDZ", TDZ_18R.0, TDZ_18R.1, vec![Tdz]),
        ground_anchor("RWY-18R-TORA", TORA_18R.0, TORA_18R.1, vec![Taxi, Tora]),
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
            altitude_ft,
            ground_speed_kt: if airborne { 90.0 } else { 0.0 },
            air_speed_kt: airborne.then_some(90.0),
            movement_mode: if airborne {
                MovementMode::Airborne
            } else {
                MovementMode::Holding
            },
            squawk_mode: SquawkMode::Charlie,
            squawk_code: Some("7000".into()),
            ground_state,
            ..PhysicalAircraftState::parked_at(lat_deg, lon_deg, heading_deg)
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
    send_trainer_command(ws, session_id, corr, command).await;
}

async fn read_event(ws: &mut WsStream) -> ServerEvent {
    next_server_event(ws, Duration::from_secs(5)).await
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
