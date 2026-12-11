//! Loopback HTTP + WebSocket tests for position login, emulated neighbors,
//! and the bidirectional artificial-neighbor transfer handshake.

use atc_shared::aircraft::{LabelControlState, PendingTransfer, StudentStatus};
use atc_shared::ids::{AtcCallsign, SessionId};
use atc_shared::protocol::{
    ClientEvent, CreateSessionRequest, CreateSessionResponse, ServerEvent, StudentAircraftChanges,
    StudentCommand, StudentCommandEnvelope, TrainerCommand, TrainerCommandEnvelope, WsEnvelope,
};
use atc_shared::role::StudentPositionType;
use atc_shared::session::{AtcPosition, SessionState};
use atc_test_support::client::{next_ws_text, TestClient, WsStream};
use atc_test_support::fixtures::{base_config, TEST_TRAINER_HASH};
use atc_test_support::server::TestServer;
use futures_util::SinkExt;
use reqwest::StatusCode;
use time::OffsetDateTime;
use tokio::time::{timeout, Duration};

const WS_TIMEOUT: Duration = Duration::from_secs(3);

async fn drain_initial(stream: &mut WsStream) -> SessionState {
    let hello: WsEnvelope<ServerEvent> = serde_json::from_str(
        &timeout(WS_TIMEOUT, next_ws_text(stream))
            .await
            .expect("hello timeout")
            .expect("hello frame"),
    )
    .unwrap();
    assert!(matches!(hello.payload, ServerEvent::Hello(_)));

    let snap: WsEnvelope<ServerEvent> = serde_json::from_str(
        &timeout(WS_TIMEOUT, next_ws_text(stream))
            .await
            .expect("snapshot timeout")
            .expect("snapshot frame"),
    )
    .unwrap();
    match snap.payload {
        ServerEvent::SessionState(state) => *state,
        other => panic!("expected SessionState, got {other:?}"),
    }
}

async fn recv_event(stream: &mut WsStream) -> ServerEvent {
    let text = timeout(WS_TIMEOUT, next_ws_text(stream))
        .await
        .expect("ws event timeout")
        .expect("ws frame");
    serde_json::from_str::<WsEnvelope<ServerEvent>>(&text)
        .unwrap()
        .payload
}

async fn send_student(
    stream: &mut WsStream,
    session_id: &SessionId,
    correlation_id: &str,
    command: StudentCommand,
) {
    let env = WsEnvelope {
        type_: "student_command".into(),
        message_id: format!("msg_{correlation_id}"),
        session_id: session_id.clone(),
        sent_at: OffsetDateTime::now_utc(),
        payload: ClientEvent::StudentCommand(StudentCommandEnvelope {
            correlation_id: correlation_id.into(),
            command,
        }),
    };
    stream
        .send(serde_json::to_string(&env).unwrap().into())
        .await
        .unwrap();
}

async fn send_trainer(
    stream: &mut WsStream,
    session_id: &SessionId,
    correlation_id: &str,
    command: TrainerCommand,
) {
    let env = WsEnvelope {
        type_: "trainer_command".into(),
        message_id: format!("msg_{correlation_id}"),
        session_id: session_id.clone(),
        sent_at: OffsetDateTime::now_utc(),
        payload: ClientEvent::TrainerCommand(TrainerCommandEnvelope {
            correlation_id: correlation_id.into(),
            command,
        }),
    };
    stream
        .send(serde_json::to_string(&env).unwrap().into())
        .await
        .unwrap();
}

#[tokio::test]
async fn position_login_emulated_neighbors_and_bidirectional_transfers_sync_over_websocket() {
    let server = TestServer::start(base_config()).await;
    let mut trainer_client = TestClient::new(server.http_base(), server.ws_base());
    let mut student_client = TestClient::new(server.http_base(), server.ws_base());

    let trainer = trainer_client
        .trainer_login(TEST_TRAINER_HASH)
        .await
        .unwrap();

    // Reject malformed ATC position catalog on session creation.
    let bad_resp = trainer_client
        .http
        .post(format!("{}/api/v1/sessions", trainer_client.http_base))
        .bearer_auth(trainer.trainer_token.as_str())
        .json(&CreateSessionRequest {
            name: "invalid-atc".into(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("UKBB".into()),
            active_runway: None,
            metar: None,
            initial_aircraft: Vec::new(),
            ground_anchors: Vec::new(),
            atc_positions: vec![AtcPosition {
                callsign: "BAD CALL".into(),
                frequency_mhz: "118.050".into(),
            }],
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    // Load a scenario with an aircraft having student marks and explicit coordinates.
    let scenario = atc_shared::scenario::ScenarioFile::from_toml_str(include_str!(
        "../../../docs/scenario-ukbb-gnd-36r.toml"
    ))
    .unwrap()
    .resolve(|_| panic!("UKBB fixture uses explicit coordinates"))
    .unwrap();
    let mut initial_aircraft = scenario.aircraft;
    initial_aircraft.truncate(1);
    initial_aircraft[0].student.label_control = LabelControlState::Free;
    initial_aircraft[0].student.status = StudentStatus::Cleared;
    initial_aircraft[0].student.assigned_runway = Some("36R".into());
    initial_aircraft[0].student.assigned_squawk = Some("4123".into());
    initial_aircraft[0].student.scratchpad = Some("HP B".into());

    // Reject HTTP-seeded initial_aircraft with a pre-existing pending_transfer.
    let mut bad_seed = initial_aircraft.clone();
    bad_seed[0].student.pending_transfer = Some(PendingTransfer::Inbound {
        from_position: "UKBB_DEL".into(),
    });
    let bad_seed_resp = trainer_client
        .http
        .post(format!("{}/api/v1/sessions", trainer_client.http_base))
        .bearer_auth(trainer.trainer_token.as_str())
        .json(&CreateSessionRequest {
            name: "invalid-pending-seed".into(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("UKBB".into()),
            active_runway: None,
            metar: None,
            initial_aircraft: bad_seed,
            ground_anchors: Vec::new(),
            atc_positions: Vec::new(),
            traffic_patterns: Vec::new(),
            vfr_points: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_seed_resp.status(), StatusCode::BAD_REQUEST);

    let aircraft_id = initial_aircraft[0].aircraft_id.clone();
    let initial_physical = initial_aircraft[0].physical.clone();

    let created: CreateSessionResponse = trainer_client
        .http
        .post(format!("{}/api/v1/sessions", trainer_client.http_base))
        .bearer_auth(trainer.trainer_token.as_str())
        .json(&CreateSessionRequest {
            name: "transfer-loopback".into(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("UKBB".into()),
            active_runway: Some("36R".into()),
            metar: Some("UKBB 120000Z 36005KT CAVOK".into()),
            initial_aircraft,
            ground_anchors: Vec::new(),
            atc_positions: vec![
                AtcPosition {
                    callsign: "ukbb_del".into(),
                    frequency_mhz: "130.275".into(),
                },
                AtcPosition {
                    callsign: "UKBB_GND".into(),
                    frequency_mhz: "118.050".into(),
                },
                AtcPosition {
                    callsign: "UKBB_1_TWR".into(),
                    frequency_mhz: "119.300".into(),
                },
                // Duplicate callsign in different case must be deduplicated cleanly.
                AtcPosition {
                    callsign: "UKBB_DEL".into(),
                    frequency_mhz: "130.999".into(),
                },
            ],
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

    let sid = created.session.session_id.clone();
    trainer_client
        .create_student_position(sid.as_str(), StudentPositionType::Gnd)
        .await
        .unwrap();
    let joined = student_client
        .join_student(created.session.session_hash.as_str())
        .await
        .unwrap();

    let mut ws_trainer = trainer_client
        .connect_ws(trainer.trainer_token.as_str(), sid.as_str())
        .await
        .unwrap();
    let mut ws_student = student_client
        .connect_ws(joined.student_token.as_str(), sid.as_str())
        .await
        .unwrap();

    let trainer_snap = drain_initial(&mut ws_trainer).await;
    let student_snap = drain_initial(&mut ws_student).await;
    for snap in [&trainer_snap, &student_snap] {
        assert_eq!(snap.atc_positions.len(), 3);
        assert_eq!(snap.atc_positions[0].callsign.as_str(), "UKBB_DEL");
        assert_eq!(snap.atc_positions[0].frequency_mhz, "130.275");
        assert!(snap.emulated_neighbors.is_empty());
        assert_eq!(
            snap.student_position
                .as_ref()
                .and_then(|p| p.position_callsign.as_ref()),
            None
        );
    }

    // Student logs into UKBB_GND (case-insensitive) -> both peers receive SessionUpdated.
    send_student(
        &mut ws_student,
        &sid,
        "sel-1",
        StudentCommand::SelectPosition {
            callsign: "ukbb_gnd".into(),
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::SessionUpdated(update) = recv_event(stream).await else {
            panic!("expected SessionUpdated after SelectPosition");
        };
        let pos = update.student_position.expect("student_position delta");
        assert_eq!(
            pos.position_callsign.as_ref().map(AtcCallsign::as_str),
            Some("UKBB_GND")
        );
        assert_eq!(pos.frequency_mhz.as_deref(), Some("118.050"));
        assert_eq!(pos.position_type, StudentPositionType::Gnd);
    }

    // Choosing any ATC position never elevates Student role permissions.
    send_trainer(
        &mut ws_student,
        &sid,
        "elevate-1",
        TrainerCommand::SetEmulatedNeighbors {
            positions: vec!["UKBB_1_TWR".into()],
        },
    )
    .await;
    let ServerEvent::CommandRejected(rej) = recv_event(&mut ws_student).await else {
        panic!("expected CommandRejected for student sending TrainerCommand");
    };
    assert_eq!(rej.correlation_id, "elevate-1");
    assert_eq!(rej.code, "forbidden");

    // Trainer cannot send StudentCommand::SelectPosition.
    send_student(
        &mut ws_trainer,
        &sid,
        "tr-sel-1",
        StudentCommand::SelectPosition {
            callsign: "UKBB_1_TWR".into(),
        },
    )
    .await;
    let ServerEvent::CommandRejected(rej) = recv_event(&mut ws_trainer).await else {
        panic!("expected CommandRejected for trainer sending StudentCommand");
    };
    assert_eq!(rej.correlation_id, "tr-sel-1");
    assert_eq!(rej.code, "forbidden");

    // Trainer cannot emulate student's active UKBB_GND position.
    send_trainer(
        &mut ws_trainer,
        &sid,
        "emu-bad",
        TrainerCommand::SetEmulatedNeighbors {
            positions: vec!["UKBB_GND".into()],
        },
    )
    .await;
    let ServerEvent::CommandRejected(rej) = recv_event(&mut ws_trainer).await else {
        panic!("expected CommandRejected for claiming student's position");
    };
    assert_eq!(rej.correlation_id, "emu-bad");
    assert_eq!(rej.code, "bad_request");

    // Trainer enables UKBB_DEL and UKBB_1_TWR as emulated neighbors.
    send_trainer(
        &mut ws_trainer,
        &sid,
        "emu-ok",
        TrainerCommand::SetEmulatedNeighbors {
            positions: vec!["UKBB_DEL".into(), "UKBB_1_TWR".into()],
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::SessionUpdated(update) = recv_event(stream).await else {
            panic!("expected SessionUpdated after SetEmulatedNeighbors");
        };
        assert_eq!(
            update.emulated_neighbors.as_deref(),
            Some(&[AtcCallsign::new("UKBB_DEL"), AtcCallsign::new("UKBB_1_TWR")][..])
        );
    }

    // Inbound transfer: UKBB_DEL -> student -> student accepts -> Assumed.
    send_trainer(
        &mut ws_trainer,
        &sid,
        "inb-1",
        TrainerCommand::InitiateInboundTransfer {
            aircraft_id: aircraft_id.clone(),
            from_position: "UKBB_DEL".into(),
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated for InitiateInboundTransfer");
        };
        assert_eq!(
            ev.aircraft.student.pending_transfer,
            Some(PendingTransfer::Inbound {
                from_position: "UKBB_DEL".into(),
            })
        );
        assert_eq!(ev.aircraft.student.label_control, LabelControlState::Free);
    }

    send_student(
        &mut ws_student,
        &sid,
        "acc-inb-1",
        StudentCommand::AcceptTransfer {
            aircraft_id: aircraft_id.clone(),
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated for AcceptTransfer");
        };
        assert_eq!(
            ev.aircraft.student.label_control,
            LabelControlState::Assumed
        );
        assert_eq!(ev.aircraft.student.pending_transfer, None);
    }

    // Outbound transfer: student -> UKBB_1_TWR -> trainer accepts -> Transferred.
    send_student(
        &mut ws_student,
        &sid,
        "out-1",
        StudentCommand::InitiateTransfer {
            aircraft_id: aircraft_id.clone(),
            target_position: "UKBB_1_TWR".into(),
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated for InitiateTransfer");
        };
        assert_eq!(
            ev.aircraft.student.pending_transfer,
            Some(PendingTransfer::Outbound {
                to_position: "UKBB_1_TWR".into(),
            })
        );
    }

    send_trainer(
        &mut ws_trainer,
        &sid,
        "acc-out-1",
        TrainerCommand::AcceptOutboundTransfer {
            aircraft_id: aircraft_id.clone(),
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated for AcceptOutboundTransfer");
        };
        assert_eq!(
            ev.aircraft.student.label_control,
            LabelControlState::Transferred
        );
        assert_eq!(
            ev.aircraft
                .student
                .transferred_to
                .as_ref()
                .map(AtcCallsign::as_str),
            Some("UKBB_1_TWR")
        );
        assert_eq!(ev.aircraft.student.pending_transfer, None);
    }

    // Re-offer inbound from Transferred, then take UKBB_1_TWR offline -> auto-cancels and
    // preserves Transferred + transferred_to + all student marks + physical state.
    send_trainer(
        &mut ws_trainer,
        &sid,
        "inb-2",
        TrainerCommand::InitiateInboundTransfer {
            aircraft_id: aircraft_id.clone(),
            from_position: "UKBB_1_TWR".into(),
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated for second InitiateInboundTransfer");
        };
        assert_eq!(
            ev.aircraft.student.pending_transfer,
            Some(PendingTransfer::Inbound {
                from_position: "UKBB_1_TWR".into(),
            })
        );
    }

    send_trainer(
        &mut ws_trainer,
        &sid,
        "emu-off",
        TrainerCommand::SetEmulatedNeighbors {
            positions: vec!["UKBB_DEL".into()],
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::SessionUpdated(update) = recv_event(stream).await else {
            panic!("expected SessionUpdated when taking UKBB_1_TWR offline");
        };
        assert_eq!(
            update.emulated_neighbors.as_deref(),
            Some(&[AtcCallsign::new("UKBB_DEL")][..])
        );

        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated for auto-cancelled transfer");
        };
        assert_eq!(ev.aircraft.student.pending_transfer, None);
        assert_eq!(
            ev.aircraft.student.label_control,
            LabelControlState::Transferred
        );
        assert_eq!(
            ev.aircraft
                .student
                .transferred_to
                .as_ref()
                .map(AtcCallsign::as_str),
            Some("UKBB_1_TWR")
        );
        assert_eq!(ev.aircraft.student.status, StudentStatus::Cleared);
        assert_eq!(ev.aircraft.student.assigned_runway.as_deref(), Some("36R"));
        assert_eq!(ev.aircraft.student.assigned_squawk.as_deref(), Some("4123"));
        assert_eq!(ev.aircraft.student.scratchpad.as_deref(), Some("HP B"));
        assert_eq!(ev.aircraft.physical, initial_physical);
    }
}

#[tokio::test]
async fn session_without_atc_positions_synthesizes_airport_fallback_catalog() {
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
            name: "fallback-atc".into(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("ZZXY".into()),
            active_runway: None,
            metar: None,
            initial_aircraft: Vec::new(),
            ground_anchors: Vec::new(),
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

    let resp = trainer_client
        .get_session_raw(
            created.session.session_id.as_str(),
            trainer.trainer_token.as_str(),
        )
        .await
        .unwrap();
    let state: SessionState = resp.json().await.unwrap();
    let callsigns: Vec<_> = state
        .atc_positions
        .iter()
        .map(|p| p.callsign.as_str())
        .collect();
    assert_eq!(callsigns, ["ZZXY_DEL", "ZZXY_GND", "ZZXY_TWR", "ZZXY_APP"]);
}

#[tokio::test]
async fn student_mark_updates_validate_sync_to_instructor_and_preserve_physical_state() {
    let server = TestServer::start(base_config()).await;
    let mut trainer_client = TestClient::new(server.http_base(), server.ws_base());
    let mut student_client = TestClient::new(server.http_base(), server.ws_base());

    let trainer = trainer_client
        .trainer_login(TEST_TRAINER_HASH)
        .await
        .unwrap();

    let scenario = atc_shared::scenario::ScenarioFile::from_toml_str(include_str!(
        "../../../docs/scenario-ukbb-gnd-36r.toml"
    ))
    .unwrap()
    .resolve(|_| panic!("UKBB fixture uses explicit coordinates"))
    .unwrap();
    let mut initial_aircraft = scenario.aircraft;
    initial_aircraft.truncate(1);
    initial_aircraft[0].student.label_control = LabelControlState::Free;
    let aircraft_id = initial_aircraft[0].aircraft_id.clone();
    let initial_physical = initial_aircraft[0].physical.clone();

    let created: CreateSessionResponse = trainer_client
        .http
        .post(format!("{}/api/v1/sessions", trainer_client.http_base))
        .bearer_auth(trainer.trainer_token.as_str())
        .json(&CreateSessionRequest {
            name: "mark-updates-loopback".into(),
            sector_id: None,
            sector_name: None,
            airport_icao: Some("UKBB".into()),
            active_runway: Some("36R".into()),
            metar: Some("UKBB 120000Z 36005KT CAVOK".into()),
            initial_aircraft,
            ground_anchors: Vec::new(),
            atc_positions: vec![
                AtcPosition {
                    callsign: "UKBB_GND".into(),
                    frequency_mhz: "118.050".into(),
                },
                AtcPosition {
                    callsign: "UKBB_1_TWR".into(),
                    frequency_mhz: "119.300".into(),
                },
            ],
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

    let sid = created.session.session_id.clone();
    trainer_client
        .create_student_position(sid.as_str(), StudentPositionType::Gnd)
        .await
        .unwrap();
    let joined = student_client
        .join_student(created.session.session_hash.as_str())
        .await
        .unwrap();

    let mut ws_trainer = trainer_client
        .connect_ws(trainer.trainer_token.as_str(), sid.as_str())
        .await
        .unwrap();
    let mut ws_student = student_client
        .connect_ws(joined.student_token.as_str(), sid.as_str())
        .await
        .unwrap();

    let _ = drain_initial(&mut ws_trainer).await;
    let _ = drain_initial(&mut ws_student).await;

    // 1. Update while Free is rejected as Forbidden.
    send_student(
        &mut ws_student,
        &sid,
        "upd-free",
        StudentCommand::UpdateAircraft {
            aircraft_id: aircraft_id.clone(),
            changes: StudentAircraftChanges {
                status: Some(StudentStatus::DepReady),
                ..StudentAircraftChanges::default()
            },
        },
    )
    .await;
    let ServerEvent::CommandRejected(rej) = recv_event(&mut ws_student).await else {
        panic!("expected CommandRejected while aircraft is Free");
    };
    assert_eq!(rej.correlation_id, "upd-free");
    assert_eq!(rej.code, "forbidden");

    // 2. Assume aircraft -> both peers receive Assumed.
    send_student(
        &mut ws_student,
        &sid,
        "assume-1",
        StudentCommand::AssumeAircraft {
            aircraft_id: aircraft_id.clone(),
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated after AssumeAircraft");
        };
        assert_eq!(ev.aircraft.student.label_control, LabelControlState::Assumed);
        assert_eq!(ev.aircraft.physical, initial_physical);
    }

    // 3. Valid edit with trimming, DepReady, squawk, climb, and scratchpad syncs live to instructor
    //    without mutating physical state.
    send_student(
        &mut ws_student,
        &sid,
        "upd-ok-1",
        StudentCommand::UpdateAircraft {
            aircraft_id: aircraft_id.clone(),
            changes: StudentAircraftChanges {
                status: Some(StudentStatus::DepReady),
                assigned_runway: Some(Some("  36L  ".into())),
                assigned_sid: Some(Some("  BASO1S  ".into())),
                assigned_altitude_ft: Some(Some(5_000)),
                assigned_squawk: Some(Some("4123".into())),
                scratchpad: Some(Some("  HP B  ".into())),
            },
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated after valid mark update");
        };
        assert_eq!(ev.aircraft.student.status, StudentStatus::DepReady);
        assert_eq!(ev.aircraft.student.assigned_runway.as_deref(), Some("36L"));
        assert_eq!(ev.aircraft.student.assigned_sid.as_deref(), Some("BASO1S"));
        assert_eq!(ev.aircraft.student.assigned_altitude_ft, Some(5_000));
        assert_eq!(ev.aircraft.student.assigned_squawk.as_deref(), Some("4123"));
        assert_eq!(ev.aircraft.student.scratchpad.as_deref(), Some("HP B"));
        assert_eq!(ev.aircraft.physical, initial_physical);
    }

    // 4. Invalid edits over WS are rejected with bad_request and leave state unchanged.
    let invalid_cases = [
        (
            "bad-rwy-empty",
            StudentAircraftChanges {
                assigned_runway: Some(Some("   ".into())),
                ..StudentAircraftChanges::default()
            },
        ),
        (
            "bad-rwy-len",
            StudentAircraftChanges {
                assigned_runway: Some(Some("12345678901234567".into())),
                ..StudentAircraftChanges::default()
            },
        ),
        (
            "bad-rwy-ctrl",
            StudentAircraftChanges {
                assigned_runway: Some(Some("36L\n".into())),
                ..StudentAircraftChanges::default()
            },
        ),
        (
            "bad-sid-empty",
            StudentAircraftChanges {
                assigned_sid: Some(Some("".into())),
                ..StudentAircraftChanges::default()
            },
        ),
        (
            "bad-sid-nonascii",
            StudentAircraftChanges {
                assigned_sid: Some(Some("BASO1Я".into())),
                ..StudentAircraftChanges::default()
            },
        ),
        (
            "bad-squawk",
            StudentAircraftChanges {
                assigned_squawk: Some(Some("8888".into())),
                ..StudentAircraftChanges::default()
            },
        ),
        (
            "bad-rmk-len",
            StudentAircraftChanges {
                scratchpad: Some(Some("123456789".into())),
                ..StudentAircraftChanges::default()
            },
        ),
        (
            "bad-alt",
            StudentAircraftChanges {
                assigned_altitude_ft: Some(Some(70_000)),
                ..StudentAircraftChanges::default()
            },
        ),
    ];
    for (corr_id, changes) in invalid_cases {
        send_student(
            &mut ws_student,
            &sid,
            corr_id,
            StudentCommand::UpdateAircraft {
                aircraft_id: aircraft_id.clone(),
                changes,
            },
        )
        .await;
        let ServerEvent::CommandRejected(rej) = recv_event(&mut ws_student).await else {
            panic!("expected CommandRejected for {corr_id}");
        };
        assert_eq!(rej.correlation_id, corr_id);
        assert_eq!(rej.code, "bad_request");
    }

    // 5. Trainer cannot mutate student marks directly (Forbidden).
    send_student(
        &mut ws_trainer,
        &sid,
        "tr-upd",
        StudentCommand::UpdateAircraft {
            aircraft_id: aircraft_id.clone(),
            changes: StudentAircraftChanges {
                status: Some(StudentStatus::Parked),
                ..StudentAircraftChanges::default()
            },
        },
    )
    .await;
    let ServerEvent::CommandRejected(rej) = recv_event(&mut ws_trainer).await else {
        panic!("expected CommandRejected for trainer UpdateAircraft");
    };
    assert_eq!(rej.correlation_id, "tr-upd");
    assert_eq!(rej.code, "forbidden");

    // 6. Explicit clears + Parked status sync live to instructor; physical movement remains
    //    independent of student marks.
    send_student(
        &mut ws_student,
        &sid,
        "upd-clear",
        StudentCommand::UpdateAircraft {
            aircraft_id: aircraft_id.clone(),
            changes: StudentAircraftChanges {
                status: Some(StudentStatus::Parked),
                assigned_runway: Some(None),
                assigned_sid: Some(None),
                assigned_altitude_ft: Some(None),
                assigned_squawk: Some(None),
                scratchpad: Some(None),
            },
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated after explicit clear");
        };
        assert_eq!(ev.aircraft.student.status, StudentStatus::Parked);
        assert_eq!(ev.aircraft.student.assigned_runway, None);
        assert_eq!(ev.aircraft.student.assigned_sid, None);
        assert_eq!(ev.aircraft.student.assigned_altitude_ft, None);
        assert_eq!(ev.aircraft.student.assigned_squawk, None);
        assert_eq!(ev.aircraft.student.scratchpad, None);
        assert_eq!(ev.aircraft.physical, initial_physical);
    }

    // 7. Trainer physical command leaves student marks intact.
    send_trainer(
        &mut ws_trainer,
        &sid,
        "tr-clr",
        TrainerCommand::MarkClearanceReceived {
            aircraft_id: aircraft_id.clone(),
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated after MarkClearanceReceived");
        };
        assert_eq!(
            ev.aircraft.physical.ground_state,
            atc_shared::ground::GroundState::Cleared
        );
        assert_eq!(ev.aircraft.student.status, StudentStatus::Parked);
        assert_eq!(ev.aircraft.student.label_control, LabelControlState::Assumed);
    }

    // 8. Releasing aircraft makes further UpdateAircraft Forbidden.
    send_student(
        &mut ws_student,
        &sid,
        "rel-1",
        StudentCommand::ReleaseAircraft {
            aircraft_id: aircraft_id.clone(),
        },
    )
    .await;
    for stream in [&mut ws_trainer, &mut ws_student] {
        let ServerEvent::AircraftUpdated(ev) = recv_event(stream).await else {
            panic!("expected AircraftUpdated after ReleaseAircraft");
        };
        assert_eq!(ev.aircraft.student.label_control, LabelControlState::Free);
    }

    send_student(
        &mut ws_student,
        &sid,
        "upd-after-rel",
        StudentCommand::UpdateAircraft {
            aircraft_id,
            changes: StudentAircraftChanges {
                scratchpad: Some(Some("LATE".into())),
                ..StudentAircraftChanges::default()
            },
        },
    )
    .await;
    let ServerEvent::CommandRejected(rej) = recv_event(&mut ws_student).await else {
        panic!("expected CommandRejected after ReleaseAircraft");
    };
    assert_eq!(rej.correlation_id, "upd-after-rel");
    assert_eq!(rej.code, "forbidden");
}
