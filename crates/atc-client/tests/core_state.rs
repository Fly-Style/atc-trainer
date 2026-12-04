use atc_client::core::*;
use atc_shared::ids::*;
use atc_shared::protocol::{
    AircraftEventPayload, AircraftRemovedPayload, HelloPayload, ServerEvent,
    SessionUpdatedPayload, WsEnvelope,
};
use atc_shared::role::Role;
use atc_shared::session::{SessionState, SessionStatus};
use time::OffsetDateTime;

fn empty_snapshot() -> SessionState {
    SessionState {
        session_id: SessionId::new("sess_abc"),
        name: "test".into(),
        session_hash: SessionHash::new("join-X"),
        status: SessionStatus::Draft,
        sector_id: SectorId::new("airport_01"),
        sector_name: "Training Airport".into(),
        airport_icao: None,
        student_position: None,
        trainers: vec![],
        aircraft: vec![],
        active_runway: "36".into(),
        metar: String::new(),
        server_time: OffsetDateTime::now_utc(),
        revision: 1,
    }
}

fn sample_aircraft(id: &str, lon: f64, lat: f64) -> atc_shared::aircraft::AircraftState {
    use atc_shared::aircraft::*;
    AircraftState {
        aircraft_id: AircraftId::new(id),
        origin: AircraftOrigin::Manual,
        callsign: id.into(),
        aircraft_type: "A320".into(),
        wake_turbulence: WakeTurbulenceCategory::Medium,
        flight_plan: FlightPlan {
            flight_rules: FlightRuleType::Ifr,
            departure_airfield: "EVRA".into(),
            destination_airfield: "EETN".into(),
            alternate_airfield: None,
            cruise_altitude_ft: None,
            route: String::new(),
            remarks: String::new(),
        },
        physical: PhysicalAircraftState {
            lat_deg: lat,
            lon_deg: lon,
            heading_deg: 90.0,
            movement_mode: MovementMode::Taxiing,
            squawk_mode: SquawkMode::Standby,
            squawk_code: None,
            stand_label: None,
            ground_state: atc_shared::GroundState::New,
            active_ground_route: Vec::new(),
            draft_ground_route: Vec::new(),
            active_pushback: None,
            auto_stopped_for_occupancy: false,
            ground_speed_kt: 0.0,
            air_speed_kt: None,
            altitude_ft: 0.0,
        },
        student: StudentAircraftState {
            status: StudentStatus::TaxiOut,
            assigned_runway: Some("36".into()),
            ..StudentAircraftState::default()
        },
        draft_path: None,
        active_path: None,
        path_run_id: 0,
        revision: 1,
    }
}

#[test]
fn reducer_applies_session_state_snapshot() {
    let mut session = CachedSession::from_snapshot(empty_snapshot());
    let mut snap = empty_snapshot();
    snap.revision = 7;
    snap.active_runway = "18".into();
    snap.airport_icao = Some("UMMS".into());
    let changed = session.apply_event(&ServerEvent::SessionState(Box::new(snap)));
    assert!(changed);
    assert_eq!(session.state.revision, 7);
    assert_eq!(session.state.active_runway, "18");
    assert_eq!(session.state.airport_icao.as_deref(), Some("UMMS"));
}

#[test]
fn reducer_applies_session_updated_partial() {
    let mut session = CachedSession::from_snapshot(empty_snapshot());
    let changed = session.apply_event(&ServerEvent::SessionUpdated(SessionUpdatedPayload {
        status: Some(SessionStatus::Running),
        active_runway: Some("18".into()),
        revision: 12,
    }));
    assert!(changed);
    assert_eq!(session.state.status, SessionStatus::Running);
    assert_eq!(session.state.active_runway, "18");
    assert_eq!(session.state.revision, 12);
}

#[test]
fn reducer_handles_aircraft_lifecycle() {
    let mut session = CachedSession::from_snapshot(empty_snapshot());
    session.apply_event(&ServerEvent::AircraftCreated(Box::new(
        AircraftEventPayload {
            aircraft: sample_aircraft("ac1", 1.0, 2.0),
        },
    )));
    assert_eq!(session.state.aircraft.len(), 1);

    let mut updated = sample_aircraft("ac1", 5.0, 6.0);
    updated.revision = 2;
    session.apply_event(&ServerEvent::AircraftUpdated(Box::new(
        AircraftEventPayload { aircraft: updated },
    )));
    assert_eq!(session.state.aircraft[0].physical.lon_deg, 5.0);
    assert_eq!(session.state.aircraft[0].revision, 2);

    session.apply_event(&ServerEvent::AircraftRemoved(AircraftRemovedPayload {
        aircraft_id: AircraftId::new("ac1"),
        revision: 3,
    }));
    assert!(session.state.aircraft.is_empty());
    assert_eq!(session.state.revision, 3);
}

#[test]
fn reducer_ignores_hello_and_notices() {
    let mut session = CachedSession::from_snapshot(empty_snapshot());
    let r1 = session.state.revision;
    let changed = session.apply_event(&ServerEvent::Hello(HelloPayload {
        connection_id: ConnectionId::new("c1"),
        role: Role::Trainer,
    }));
    assert!(!changed);
    assert_eq!(session.state.revision, r1);
}

#[test]
fn decode_envelope_round_trips_session_updated() {
    let env = WsEnvelope {
        type_: "session_updated".into(),
        message_id: "m1".into(),
        session_id: SessionId::new("sess_x"),
        sent_at: OffsetDateTime::now_utc(),
        payload: ServerEvent::SessionUpdated(SessionUpdatedPayload {
            status: Some(SessionStatus::Running),
            active_runway: Some("18".into()),
            revision: 5,
        }),
    };
    let json = serde_json::to_string(&env).unwrap();
    let ev = atc_client::transport::ws::decode_envelope(&json).unwrap();
    match ev {
        ServerEvent::SessionUpdated(p) => {
            assert_eq!(p.revision, 5);
            assert_eq!(p.active_runway.as_deref(), Some("18"));
        }
        other => panic!("expected SessionUpdated, got {other:?}"),
    }
}

#[test]
fn ws_base_from_http_converts_http_and_https_schemes() {
    assert_eq!(
        ws_base_from_http("http://127.0.0.1:8080"),
        Ok("ws://127.0.0.1:8080".into())
    );
    assert_eq!(
        ws_base_from_http("https://atc.example.com"),
        Ok("wss://atc.example.com".into())
    );
    assert_eq!(
        ws_base_from_http("  HTTP://127.0.0.1:8080/  "),
        Ok("ws://127.0.0.1:8080".into())
    );
    assert_eq!(
        ws_base_from_http("HTTPS://atc.example.com/sub/"),
        Ok("wss://atc.example.com/sub".into())
    );
    assert!(ws_base_from_http("ftp://127.0.0.1:8080").is_err());
    assert!(ws_base_from_http("127.0.0.1:8080").is_err());
    assert!(ws_base_from_http("http://").is_err());
    assert!(ws_base_from_http("https:///").is_err());
}
