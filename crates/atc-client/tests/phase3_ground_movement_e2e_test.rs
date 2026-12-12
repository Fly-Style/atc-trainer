use std::time::Duration;

use atc_client::host::{self, HostStartup};
use atc_client::transport::{session, ws::WsSession};
use atc_shared::aircraft::{
    AircraftOrigin, AircraftState, FlightPath, FlightPlan, FlightRuleType, LabelControlState,
    MovementMode, PathPoint, PhysicalAircraftState, SquawkMode, StudentAircraftState,
    StudentStatus, TargetAltitude, WakeTurbulenceCategory,
};
use atc_shared::ground::{AnchorCapability, AnchorSpeedClass, GroundAnchor, GroundState};
use atc_shared::protocol::{ClientEvent, ServerEvent, TrainerCommand, TrainerCommandEnvelope};
use atc_shared::role::{Role, StudentPositionType};
use atc_shared::scenario::ResolvedScenario;
use atc_shared::sector::SectorIdentity;
use atc_shared::session::{ConnectionState, SessionState, SessionStatus};
use tokio::task::JoinHandle;
use tokio::time::timeout;

const METRES_PER_DEGREE: f64 = 111_195.0;
const EVENT_TIMEOUT: Duration = Duration::from_secs(4);

fn student_marks() -> StudentAircraftState {
    StudentAircraftState {
        label_control: LabelControlState::Assumed,
        pending_transfer: None,
        transferred_to: None,
        status: StudentStatus::Lineup,
        assigned_runway: Some("18".into()),
        assigned_sid: Some("TEST1A".into()),
        assigned_squawk: Some("4321".into()),
        assigned_altitude_ft: Some(3000),
        scratchpad: None,
    }
}

fn aircraft(
    id: &str,
    east_m: f64,
    north_m: f64,
    ground_state: GroundState,
    movement_mode: MovementMode,
) -> AircraftState {
    AircraftState {
        aircraft_id: id.into(),
        origin: AircraftOrigin::Scenario,
        callsign: id.to_owned(),
        aircraft_type: "A320".into(),
        wake_turbulence: WakeTurbulenceCategory::Medium,
        flight_plan: FlightPlan {
            flight_rules: FlightRuleType::Ifr,
            departure_airfield: "ZZXY".into(),
            destination_airfield: "ZZAB".into(),
            alternate_airfield: None,
            cruise_altitude_ft: None,
            route: String::new(),
            remarks: String::new(),
        },
        physical: PhysicalAircraftState {
            lat_deg: north_m / METRES_PER_DEGREE,
            lon_deg: east_m / METRES_PER_DEGREE,
            heading_deg: 180.0,
            altitude_ft: 0.0,
            ground_speed_kt: 0.0,
            air_speed_kt: None,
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
        student: student_marks(),
        draft_path: None,
        active_path: None,
        revision: 0,
    }
}

fn anchor(id: &str, east_m: f64, north_m: f64, speed_class: AnchorSpeedClass) -> GroundAnchor {
    GroundAnchor {
        id: id.into(),
        lat_deg: north_m / METRES_PER_DEGREE,
        lon_deg: east_m / METRES_PER_DEGREE,
        speed_class,
        capabilities: vec![AnchorCapability::Taxi],
    }
}

struct HostedSession {
    instructor: WsSession,
    student: WsSession,
    server: JoinHandle<()>,
}

impl Drop for HostedSession {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl HostedSession {
    async fn start(aircraft: Vec<AircraftState>, anchors: Vec<GroundAnchor>) -> Self {
        let identity = SectorIdentity {
            sector_id: "sector-ground-verification".into(),
            name: "LOOPBACK".into(),
        };
        let scenario = ResolvedScenario {
            scenario_id: "ground-movement".into(),
            name: "Ground movement verification".into(),
            sector: identity.name.clone(),
            airport_icao: "ZZXY".into(),
            student_position_type: StudentPositionType::Gnd,
            initial_active_runway: "18".into(),
            metar: String::new(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
            aircraft,
        };
        let HostStartup {
            info,
            listener,
            router,
        } = host::prepare(
            "127.0.0.1:0",
            &identity,
            Some(scenario),
            atc_shared::session::SessionCatalog {
                anchors,
                atc_positions: Vec::new(),
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
            },
        )
        .unwrap();
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let address = session::host_address(&info.address).unwrap();
        let admission = session::join(address.clone(), info.join_string)
            .await
            .unwrap();
        assert_eq!(admission.sector_id, identity.sector_id);

        let instructor = session::connect_ws(
            address.clone(),
            info.trainer_token.as_str().to_owned(),
            info.session_id,
        )
        .await
        .unwrap();
        let student = session::connect_ws(
            address,
            admission.student_token.as_str().to_owned(),
            admission.session_id,
        )
        .await
        .unwrap();
        let mut hosted = Self {
            instructor,
            student,
            server,
        };
        let instructor = initial_snapshot(&mut hosted.instructor, Role::Trainer).await;
        let student = initial_snapshot(&mut hosted.student, Role::Student).await;
        assert_eq!(instructor.aircraft, student.aircraft);
        assert_eq!(student.status, SessionStatus::WaitingForStudent);
        assert!(student
            .student_position
            .as_ref()
            .is_some_and(|position| position.occupied
                && position.connection_state == ConnectionState::Connected));
        hosted
    }

    fn command(&self, command: TrainerCommand) {
        send(&self.instructor, "instructor-command", command);
    }

    async fn updates(&mut self) -> (ServerEvent, ServerEvent) {
        tokio::join!(next(&mut self.instructor), next(&mut self.student))
    }

    async fn aircraft(&mut self, id: &str) -> AircraftState {
        let aircraft = paired_aircraft(self.updates().await);
        assert_eq!(aircraft.aircraft_id.as_str(), id);
        aircraft
    }
}

fn paired_aircraft(events: (ServerEvent, ServerEvent)) -> AircraftState {
    let (ServerEvent::AircraftUpdated(instructor), ServerEvent::AircraftUpdated(student)) = events
    else {
        panic!("expected paired aircraft updates, got {events:?}");
    };
    assert_eq!(instructor.aircraft, student.aircraft);
    assert_eq!(student.aircraft.student, student_marks());
    student.aircraft
}

async fn next(ws: &mut WsSession) -> ServerEvent {
    timeout(EVENT_TIMEOUT, ws.events.recv())
        .await
        .expect("timed out waiting for a WebSocket event")
        .expect("WebSocket closed while waiting for an event")
}

async fn initial_snapshot(ws: &mut WsSession, role: Role) -> Box<SessionState> {
    assert!(matches!(next(ws).await, ServerEvent::Hello(hello) if hello.role == role));
    let ServerEvent::SessionState(state) = next(ws).await else {
        panic!("expected initial session snapshot for {role:?}");
    };
    state
}

fn send(ws: &WsSession, correlation_id: &str, command: TrainerCommand) {
    ws.commands
        .send(ClientEvent::TrainerCommand(TrainerCommandEnvelope {
            correlation_id: correlation_id.into(),
            command,
        }))
        .unwrap();
}

#[tokio::test]
async fn arrival_taxis_to_parking_and_shuts_down_on_both_clients() {
    let arrival = aircraft(
        "ARR1",
        0.0,
        0.0,
        GroundState::Arrived,
        MovementMode::Holding,
    );
    let parking = anchor("PARK", 12.0, 0.0, AnchorSpeedClass::Standard);
    let destination = [parking.lat_deg, parking.lon_deg];
    let mut hosted = HostedSession::start(vec![arrival], vec![parking]).await;

    hosted.command(TrainerCommand::SetGroundRoute {
        aircraft_id: "ARR1".into(),
        anchor_ids: vec!["PARK".into()],
    });
    let routed = hosted.aircraft("ARR1").await.physical;
    assert_eq!(routed.ground_state, GroundState::Arrived);
    assert_eq!(routed.draft_ground_route, ["PARK".into()]);
    let taxiing = hosted.apply(move_ground("ARR1"), "ARR1").await;
    assert_eq!(taxiing.ground_state, GroundState::TaxiIn);
    assert_eq!(taxiing.movement_mode, MovementMode::Taxiing);
    assert!(taxiing.draft_ground_route.is_empty());

    let at_parking = timeout(Duration::from_secs(12), async {
        let mut advanced = false;
        loop {
            let current = hosted.aircraft("ARR1").await.physical;
            assert_eq!(current.ground_state, GroundState::TaxiIn);
            advanced |= current.ground_speed_kt > 0.0 && current.lon_deg > taxiing.lon_deg;
            if current.movement_mode == MovementMode::Holding {
                assert!(advanced, "arrival must taxi before stopping");
                break current;
            }
        }
    })
    .await
    .expect("arrival did not reach parking");
    assert_eq!([at_parking.lat_deg, at_parking.lon_deg], destination);
    assert_eq!(at_parking.ground_speed_kt, 0.0);
    assert!(at_parking.active_ground_route.is_empty());

    hosted.command(TrainerCommand::MarkShutdown {
        aircraft_id: "ARR1".into(),
    });
    let shutdown = hosted.aircraft("ARR1").await.physical;
    assert_eq!(shutdown.ground_state, GroundState::Shutdown);
    assert_eq!(shutdown.movement_mode, MovementMode::Parked);
    assert_eq!([shutdown.lat_deg, shutdown.lon_deg], destination);
}

fn pushback_anchor() -> GroundAnchor {
    let mut pushback = anchor("PB", 0.0, 8.0, AnchorSpeedClass::Standard);
    pushback
        .capabilities
        .push(AnchorCapability::PushbackFacing(180));
    pushback
}

fn pushback(id: &str, target: &str) -> TrainerCommand {
    TrainerCommand::StartPushback {
        aircraft_id: id.into(),
        anchor_id: target.into(),
        facing_deg: 180,
        with_startup: true,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep the departure lifecycle in command order."
)]
#[tokio::test]
async fn departure_pushes_back_stops_resumes_and_holds_for_occupied_anchor() {
    use AnchorSpeedClass::Main;
    use GroundState::{Cleared, DepReady, New, Pushback, Startup, TaxiOut};

    let departure = aircraft("DEP1", 0.0, 0.0, New, MovementMode::Parked);
    let blocker = aircraft("BLOCK1", 108.0, 260.0, New, MovementMode::Parked);
    let pb = pushback_anchor();
    let pushback_lat = pb.lat_deg;
    let end = anchor("END", 100.0, 260.0, Main);
    let destination = [end.lat_deg, end.lon_deg];
    let mut hosted = HostedSession::start(
        vec![departure, blocker],
        vec![pb, anchor("CORNER", 100.0, 8.0, Main), end],
    )
    .await;

    assert_eq!(
        hosted
            .apply(
                TrainerCommand::MarkClearanceReceived {
                    aircraft_id: "DEP1".into()
                },
                "DEP1"
            )
            .await
            .ground_state,
        Cleared,
    );
    let pushed = hosted.apply(pushback("DEP1", "PB"), "DEP1").await;
    assert_eq!(pushed.ground_state, Pushback);
    let plan = pushed.active_pushback.unwrap();
    assert_eq!(plan.anchor_id.as_str(), "PB");
    assert!(plan.with_startup);
    let mut rolled_back = false;
    let startup = timeout(Duration::from_secs(15), async {
        loop {
            let current = hosted.aircraft("DEP1").await.physical;
            if current.ground_state == Startup {
                break current;
            }
            assert_eq!(current.ground_state, Pushback);
            rolled_back |= current.lat_deg > pushed.lat_deg && current.ground_speed_kt > 0.0;
        }
    })
    .await
    .expect("pushback did not complete");
    assert!(rolled_back);
    assert_eq!(startup.lat_deg, pushback_lat);
    assert!((startup.heading_deg - 180.0).abs() <= 1.0);
    assert!(startup.active_pushback.is_none());
    assert_eq!(startup.ground_speed_kt, 0.0);
    assert_eq!(startup.movement_mode, MovementMode::Holding);

    let route = vec!["CORNER".into(), "END".into()];
    let routed = hosted
        .apply(
            TrainerCommand::SetGroundRoute {
                aircraft_id: "DEP1".into(),
                anchor_ids: route.clone(),
            },
            "DEP1",
        )
        .await;
    assert_eq!(routed.draft_ground_route, route);
    let taxiing = hosted.apply(move_ground("DEP1"), "DEP1").await;
    assert_eq!(taxiing.ground_state, TaxiOut);
    assert_eq!(taxiing.active_ground_route, route);
    assert!(taxiing.draft_ground_route.is_empty());

    let mut current = taxiing;
    for _ in 0..8 {
        assert_eq!(current.active_ground_leg_speed_kt, Some(15));
        assert!((0.0..=15.0).contains(&current.ground_speed_kt));
        if current.ground_speed_kt == 15.0 {
            break;
        }
        current = hosted.aircraft("DEP1").await.physical;
    }
    assert_eq!(current.ground_speed_kt, 15.0);
    assert!(current.lon_deg > startup.lon_deg);

    hosted.command(TrainerCommand::StopGroundAircraft {
        aircraft_id: "DEP1".into(),
    });
    let mut previous_speed = current.ground_speed_kt;
    let mut slowed = false;
    let stopped = timeout(Duration::from_secs(10), async {
        loop {
            let current = hosted.aircraft("DEP1").await.physical;
            assert_eq!(current.active_ground_route, route);
            let speed = current.ground_speed_kt;
            assert!((0.0..=3.51).contains(&(previous_speed - speed)));
            if current.movement_mode == MovementMode::Holding {
                assert!(slowed, "Stop must decelerate before reaching zero");
                break current;
            }
            slowed |= (0.0..15.0).contains(&speed);
            previous_speed = speed;
        }
    })
    .await
    .expect("Stop did not bring departure to a hold");
    assert_eq!(stopped.ground_speed_kt, 0.0);
    assert!(!stopped.auto_stopped_for_occupancy);

    let resumed = hosted.apply(move_ground("DEP1"), "DEP1").await;
    assert_eq!(resumed.movement_mode, MovementMode::Taxiing);
    assert_eq!(resumed.lon_deg, stopped.lon_deg);
    assert_eq!(resumed.active_ground_route, route);

    let mut corner_samples = 0;
    let mut reached_main_speed = false;
    let occupied = timeout(Duration::from_secs(45), async {
        loop {
            let current = hosted.aircraft("DEP1").await.physical;
            assert_eq!(current.ground_state, TaxiOut);
            assert!(current.ground_speed_kt <= 30.0);
            if (1.0..89.0).contains(&current.heading_deg) {
                let east = current.lon_deg * METRES_PER_DEGREE;
                let north = current.lat_deg * METRES_PER_DEGREE;
                // The 90° fillet fits in the 20 m tangent box and misses the sharp vertex.
                assert!((79.9..100.1).contains(&east), "turn east coordinate {east}");
                assert!(
                    (7.9..28.1).contains(&north),
                    "turn north coordinate {north}"
                );
                assert!((100.0 - east).hypot(north - 8.0) > 7.0);
                assert!(current.ground_speed_kt <= 10.01);
                corner_samples += 1;
            }
            if current.ground_speed_kt == 30.0 {
                assert_eq!(current.active_ground_leg_speed_kt, Some(30));
                assert_eq!(current.active_ground_route, ["END".into()]);
                reached_main_speed = true;
            }
            if current.auto_stopped_for_occupancy {
                break current;
            }
        }
    })
    .await
    .expect("departure did not stop at the occupied anchor");
    assert!(
        corner_samples >= 2,
        "expected multiple samples of the fillet"
    );
    assert!(reached_main_speed, "main → main leg must reach 30 kt");
    assert_eq!(occupied.movement_mode, MovementMode::Holding);
    assert_eq!(occupied.ground_speed_kt, 0.0);
    assert_eq!(occupied.active_ground_route, ["END".into()]);
    let standoff = (destination[0] - occupied.lat_deg) * METRES_PER_DEGREE;
    assert!(
        (34.9..35.1).contains(&standoff),
        "occupied standoff {standoff} m"
    );

    rejected(
        &mut hosted.instructor,
        "move-occupied",
        move_ground("DEP1"),
        "bad_request",
        "Occupied anchor",
    )
    .await;
    hosted.command(TrainerCommand::RemoveAircraft {
        aircraft_id: "BLOCK1".into(),
    });
    let (instructor, student) = hosted.updates().await;
    for event in [instructor, student] {
        assert!(
            matches!(event, ServerEvent::AircraftRemoved(removed) if removed.aircraft_id.as_str() == "BLOCK1")
        );
    }
    hosted.assert_quiet().await;
    let restarted = hosted.apply(move_ground("DEP1"), "DEP1").await;
    assert_eq!(restarted.movement_mode, MovementMode::Taxiing);
    assert!(!restarted.auto_stopped_for_occupancy);
    let at_end = timeout(Duration::from_secs(15), async {
        loop {
            let current = hosted.aircraft("DEP1").await.physical;
            if current.movement_mode == MovementMode::Holding {
                break current;
            }
        }
    })
    .await
    .expect("departure did not reach the final anchor after explicit Move");
    assert_eq!([at_end.lat_deg, at_end.lon_deg], destination);
    assert_eq!(at_end.ground_speed_kt, 0.0);
    assert!(at_end.active_ground_route.is_empty());
    assert_eq!(
        hosted
            .apply(
                TrainerCommand::MarkDepReady {
                    aircraft_id: "DEP1".into()
                },
                "DEP1"
            )
            .await
            .ground_state,
        DepReady,
    );
}

fn move_ground(id: &str) -> TrainerCommand {
    TrainerCommand::MoveGroundAircraft {
        aircraft_id: id.into(),
    }
}

async fn rejected(ws: &mut WsSession, id: &str, command: TrainerCommand, code: &str, reason: &str) {
    send(ws, id, command);
    let rejection = timeout(EVENT_TIMEOUT, async {
        loop {
            match next(ws).await {
                ServerEvent::CommandRejected(rejection) => break rejection,
                ServerEvent::AircraftUpdated(_) => {}
                other => panic!("expected rejection of {id}, received {other:?}"),
            }
        }
    })
    .await
    .expect("timed out waiting for command rejection");
    assert_eq!(rejection.correlation_id, id);
    assert_eq!(rejection.code, code);
    assert!(rejection.message.contains(reason), "{rejection:?}");
}

impl HostedSession {
    async fn apply(&mut self, command: TrainerCommand, id: &str) -> PhysicalAircraftState {
        self.command(command);
        self.aircraft(id).await.physical
    }

    async fn assert_quiet(&mut self) {
        let quiet_for = Duration::from_millis(1250);
        let (instructor, student) = tokio::join!(
            timeout(quiet_for, self.instructor.events.recv()),
            timeout(quiet_for, self.student.events.recv()),
        );
        assert!(
            instructor.is_err() && student.is_err(),
            "expected no broadcasts, got {instructor:?} and {student:?}"
        );
    }
}

fn flight_path() -> FlightPath {
    FlightPath {
        points: vec![PathPoint {
            seq: 1,
            lat_deg: 2000.0 / METRES_PER_DEGREE,
            lon_deg: 0.0,
            target_speed_kt: 120.0,
            target_altitude: TargetAltitude::MslFt { value_ft: 2000 },
        }],
        launched: false,
    }
}

#[tokio::test]
async fn ground_and_airborne_paths_step_at_one_hertz_and_pause_together() {
    use TrainerCommand::{LaunchPath, PauseSession, ResumeSession, SetGroundRoute, SetPath};

    let mut flight = aircraft(
        "AIR1",
        0.0,
        0.0,
        GroundState::Flight,
        MovementMode::Airborne,
    );
    flight.physical.altitude_ft = 1000.0;
    let taxi = aircraft(
        "TAXI1",
        0.0,
        300.0,
        GroundState::Startup,
        MovementMode::Holding,
    );
    let mut hosted = HostedSession::start(
        vec![flight, taxi],
        vec![anchor("FAR", 300.0, 300.0, AnchorSpeedClass::Standard)],
    )
    .await;

    hosted.command(PauseSession);
    assert_session_status(hosted.updates().await, SessionStatus::Paused);
    hosted
        .apply(
            SetGroundRoute {
                aircraft_id: "TAXI1".into(),
                anchor_ids: vec!["FAR".into()],
            },
            "TAXI1",
        )
        .await;
    let ground = hosted.apply(move_ground("TAXI1"), "TAXI1").await;
    hosted
        .apply(
            SetPath {
                aircraft_id: "AIR1".into(),
                path: flight_path(),
            },
            "AIR1",
        )
        .await;
    hosted.command(LaunchPath {
        aircraft_id: "AIR1".into(),
    });
    let air = hosted.aircraft("AIR1").await;
    assert!(air.active_path.as_ref().is_some_and(|path| path.launched));

    hosted.command(ResumeSession);
    assert_session_status(hosted.updates().await, SessionStatus::Running);
    let first = tick_aircraft(hosted.updates().await, hosted.updates().await);
    let tick = tokio::time::Instant::now();
    assert_tick(&[air.physical, ground], &first);

    let mut last = tick_aircraft(hosted.updates().await, hosted.updates().await);
    let interval = tick.elapsed().as_secs_f64();
    assert!(
        (0.65..1.8).contains(&interval),
        "observed a {interval}s tick interval"
    );
    assert_tick(&first, &last);

    hosted.command(PauseSession);
    // Include any tick published just before the server processed PauseSession.
    timeout(EVENT_TIMEOUT, async {
        loop {
            let pair = hosted.updates().await;
            if matches!(pair.0, ServerEvent::SessionUpdated(_)) {
                assert_session_status(pair, SessionStatus::Paused);
                break;
            }
            let current = tick_aircraft(pair, hosted.updates().await);
            assert_tick(&last, &current);
            last = current;
        }
    })
    .await
    .expect("PauseSession did not freeze traffic");
    hosted.assert_quiet().await;

    hosted.command(ResumeSession);
    assert_session_status(hosted.updates().await, SessionStatus::Running);
    let resumed = tick_aircraft(hosted.updates().await, hosted.updates().await);
    assert_tick(&last, &resumed);
}

fn tick_aircraft(
    first: (ServerEvent, ServerEvent),
    second: (ServerEvent, ServerEvent),
) -> [PhysicalAircraftState; 2] {
    let mut updates = [paired_aircraft(first), paired_aircraft(second)];
    updates.sort_unstable_by(|a, b| a.aircraft_id.cmp(&b.aircraft_id));
    let [air, ground] = updates;
    assert_eq!(air.aircraft_id.as_str(), "AIR1");
    assert_eq!(ground.aircraft_id.as_str(), "TAXI1");
    [air.physical, ground.physical]
}

fn assert_session_status(events: (ServerEvent, ServerEvent), expected: SessionStatus) {
    let (ServerEvent::SessionUpdated(instructor), ServerEvent::SessionUpdated(student)) = events
    else {
        panic!("expected paired session updates for {expected:?}, got {events:?}");
    };
    assert_eq!(instructor.status, Some(expected));
    assert_eq!(student.status, instructor.status);
    assert_eq!(student.revision, instructor.revision);
}

fn assert_tick(
    [previous_air, previous_ground]: &[PhysicalAircraftState; 2],
    [air, ground]: &[PhysicalAircraftState; 2],
) {
    let air_step_m = (air.lat_deg - previous_air.lat_deg) * METRES_PER_DEGREE;
    // 120 kt is about 61.73 metres per second.
    assert!(
        (61.7..61.8).contains(&air_step_m),
        "air step {air_step_m} m"
    );
    assert!(air.altitude_ft > previous_air.altitude_ft);
    assert_eq!(air.ground_state, GroundState::Flight);
    assert!(ground.lon_deg > previous_ground.lon_deg);
    assert_eq!(
        ground.ground_speed_kt,
        previous_ground.ground_speed_kt + 2.5
    );
    assert_eq!(ground.ground_state, GroundState::TaxiOut);
}

#[tokio::test]
async fn invalid_ground_commands_are_rejected_without_changing_student_marks() {
    use TrainerCommand::{
        LaunchPath, MarkClearanceReceived, SetPath, SetSpeed, StopGroundAircraft, TriggerGoAround,
    };

    let departure = aircraft("DEP1", 0.0, 0.0, GroundState::New, MovementMode::Parked);
    let mut hosted = HostedSession::start(
        vec![departure.clone()],
        vec![
            pushback_anchor(),
            anchor("TAXI", 0.0, 15.0, AnchorSpeedClass::Standard),
        ],
    )
    .await;
    for (id, command) in [
        (
            "ground-speed",
            SetSpeed {
                aircraft_id: "DEP1".into(),
                target_speed_kt: 120.0,
            },
        ),
        (
            "ground-path",
            SetPath {
                aircraft_id: "DEP1".into(),
                path: flight_path(),
            },
        ),
        (
            "ground-launch",
            LaunchPath {
                aircraft_id: "DEP1".into(),
            },
        ),
        (
            "ground-go-around",
            TriggerGoAround {
                aircraft_id: "DEP1".into(),
            },
        ),
    ] {
        rejected(
            &mut hosted.instructor,
            id,
            command,
            "bad_request",
            "requires an aircraft in flight",
        )
        .await;
    }
    rejected(
        &mut hosted.student,
        "student-clearance",
        MarkClearanceReceived {
            aircraft_id: "DEP1".into(),
        },
        "forbidden",
        "forbidden",
    )
    .await;

    let cleared = hosted
        .apply(
            MarkClearanceReceived {
                aircraft_id: "DEP1".into(),
            },
            "DEP1",
        )
        .await;
    let mut expected = departure.physical;
    expected.ground_state = GroundState::Cleared;
    assert_eq!(cleared, expected);
    rejected(
        &mut hosted.instructor,
        "non-pushback-anchor",
        pushback("DEP1", "TAXI"),
        "bad_request",
        "does not support PushbackFacing",
    )
    .await;
    let start = hosted.apply(pushback("DEP1", "PB"), "DEP1").await;
    assert_eq!(start.ground_state, GroundState::Pushback);
    let moving = hosted.aircraft("DEP1").await.physical;
    assert_eq!(moving.ground_state, GroundState::Pushback);
    assert!(moving.ground_speed_kt > 0.0);
    assert_eq!(moving.active_pushback, start.active_pushback);
    rejected(
        &mut hosted.instructor,
        "stop-mid-pushback",
        StopGroundAircraft {
            aircraft_id: "DEP1".into(),
        },
        "bad_request",
        "unavailable in state Pushback",
    )
    .await;

    let (instructor, student) = tokio::join!(
        completed_pushback(&mut hosted.instructor),
        completed_pushback(&mut hosted.student)
    );
    assert_eq!(instructor, student);
    assert_eq!(student.student, student_marks());
    assert!(student.physical.active_pushback.is_none());
    assert_eq!(student.physical.lat_deg, pushback_anchor().lat_deg);
    assert_eq!(student.physical.ground_speed_kt, 0.0);
}

async fn completed_pushback(ws: &mut WsSession) -> AircraftState {
    timeout(Duration::from_secs(15), async {
        loop {
            let ServerEvent::AircraftUpdated(update) = next(ws).await else {
                panic!("expected pushback updates");
            };
            let aircraft = update.aircraft;
            assert_eq!(aircraft.aircraft_id.as_str(), "DEP1");
            assert_eq!(aircraft.student, student_marks());
            if aircraft.physical.ground_state == GroundState::Startup {
                break aircraft;
            }
            assert_eq!(aircraft.physical.ground_state, GroundState::Pushback);
            assert_eq!(aircraft.physical.movement_mode, MovementMode::Pushback);
        }
    })
    .await
    .expect("pushback did not complete after rejected Stop")
}
