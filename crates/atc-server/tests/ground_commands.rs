use std::time::Duration;

use atc_shared::{
    AnchorCapability, GroundAnchor, GroundState, ServerEvent, SessionState, StudentPositionType,
    WsEnvelope,
};
use atc_test_support::client::{next_ws_text, TestClient, WsStream};
use atc_test_support::fixtures::{base_config, TEST_TRAINER_HASH};
use atc_test_support::server::TestServer;
use futures_util::SinkExt;
use serde_json::{json, Value};

async fn next_event(ws: &mut WsStream) -> ServerEvent {
    let text = tokio::time::timeout(Duration::from_secs(3), next_ws_text(ws))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str::<WsEnvelope<ServerEvent>>(&text)
        .unwrap()
        .payload
}

async fn connect(client: &TestClient, token: &str, sid: &str) -> WsStream {
    let mut ws = client.connect_ws(token, sid).await.unwrap();
    assert!(matches!(next_event(&mut ws).await, ServerEvent::Hello(_)));
    assert!(matches!(
        next_event(&mut ws).await,
        ServerEvent::SessionState(_)
    ));
    ws
}

async fn command(ws: &mut WsStream, sid: &str, mut cmd: Value) -> ServerEvent {
    cmd["aircraft_id"] = json!("ac_002");
    let envelope = json!({
        "type": "trainer_command", "message_id": "client-message", "session_id": sid,
        "sent_at": "2026-11-30T12:00:00Z", "payload": {
            "type": "trainer_command", "correlation_id": cmd["kind"], "command": cmd
        }
    });
    ws.send(envelope.to_string().into()).await.unwrap();
    next_event(ws).await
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

async fn rejected(ws: &mut WsStream, client: &TestClient, sid: &str, cmd: Value, code: &str) {
    let before = snapshot(client, sid).await;
    let kind = cmd["kind"].as_str().unwrap().to_owned();
    let result = command(ws, sid, cmd).await;
    let ServerEvent::CommandRejected(err) = result else {
        panic!("Expected rejection for {kind}, got {result:?}")
    };
    assert_eq!(err.correlation_id, kind);
    assert_eq!(err.code, code);
    let after = snapshot(client, sid).await;
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.aircraft, before.aircraft);
}

#[tokio::test]
async fn session_catalog_and_roles_govern_ground_commands_over_websocket() {
    // Put the first aircraft at a taxi anchor 20 m ahead of the second.
    let mut config = base_config();
    config.builtin_scenario_toml = config
        .builtin_scenario_toml
        .map(|s| s.replace("lat = 55.99625", "lat = 55.997263"));
    let server = TestServer::start(config).await;
    let mut client = TestClient::new(server.http_base(), server.ws_base());
    let login = client.trainer_login(TEST_TRAINER_HASH).await.unwrap();
    let anchor = GroundAnchor {
        id: "Apron".into(),
        lat_deg: 55.997263,
        lon_deg: 23.99418805,
        speed_class: Default::default(),
        capabilities: vec![AnchorCapability::Taxi],
    };
    let mut pushback = anchor.clone();
    pushback.id = "PB".into();
    pushback.capabilities = vec![AnchorCapability::PushbackFacing(90)];
    let mut clear = anchor.clone();
    clear.id = "Exit".into();
    clear.lon_deg += 0.01;
    let session = client
        .create_session_with_sector_and_anchors("Ground", None, vec![anchor, pushback, clear])
        .await
        .unwrap()
        .session;
    let sid = session.session_id.as_str();
    client
        .create_student_position(sid, StudentPositionType::Gnd)
        .await
        .unwrap();
    let joined = client
        .join_student(session.session_hash.as_str())
        .await
        .unwrap();
    let mut trainer = connect(&client, login.trainer_token.as_str(), sid).await;
    let mut student = connect(&client, joined.student_token.as_str(), sid).await;
    rejected(
        &mut student,
        &client,
        sid,
        json!({"kind":"mark_clearance_received"}),
        "forbidden",
    )
    .await;

    let original_student = snapshot(&client, sid).await.aircraft[1].student.clone();
    let clearance = command(&mut trainer, sid, json!({"kind":"mark_clearance_received"})).await;
    assert!(
        matches!(clearance, ServerEvent::AircraftUpdated(p) if p.aircraft.physical.ground_state == GroundState::Cleared)
    );
    for (id, facing) in [("missing", 90), ("Apron", 90), ("PB", 270)] {
        rejected(&mut trainer, &client, sid, json!({"kind":"start_pushback","anchor_id":id,"facing_deg":facing,"with_startup":false}), "bad_request").await;
    }
    assert!(
        matches!(command(&mut trainer, sid, json!({"kind":"approve_startup"})).await, ServerEvent::AircraftUpdated(p) if p.aircraft.physical.ground_state == GroundState::Startup)
    );
    rejected(
        &mut trainer,
        &client,
        sid,
        json!({"kind":"move_ground_aircraft"}),
        "bad_request",
    )
    .await;
    let draft = command(
        &mut trainer,
        sid,
        json!({"kind":"set_ground_route","anchor_ids":["aPRon"]}),
    )
    .await;
    assert!(
        matches!(draft, ServerEvent::AircraftUpdated(p) if p.aircraft.physical.draft_ground_route == ["Apron".into()])
    );
    for id in ["missing", "PB"] {
        rejected(
            &mut trainer,
            &client,
            sid,
            json!({"kind":"set_ground_route","anchor_ids":["Exit",id]}),
            "bad_request",
        )
        .await;
    }
    rejected(
        &mut trainer,
        &client,
        sid,
        json!({"kind":"move_ground_aircraft"}),
        "bad_request",
    )
    .await;
    assert!(matches!(
        command(
            &mut trainer,
            sid,
            json!({"kind":"set_ground_route","anchor_ids":["Exit"]})
        )
        .await,
        ServerEvent::AircraftUpdated(_)
    ));
    let moving = command(&mut trainer, sid, json!({"kind":"move_ground_aircraft"})).await;
    assert!(
        matches!(moving, ServerEvent::AircraftUpdated(p) if p.aircraft.physical.ground_state == GroundState::TaxiOut && p.aircraft.student == original_student)
    );
    rejected(
        &mut trainer,
        &client,
        sid,
        json!({"kind":"mark_dep_ready"}),
        "bad_request",
    )
    .await;
    // A sender-only rejection must never precede the instructor's first broadcast on the other socket.
    assert!(
        matches!(next_event(&mut student).await, ServerEvent::AircraftUpdated(p) if p.aircraft.physical.ground_state == GroundState::Cleared)
    );
}

#[tokio::test]
async fn server_validates_and_preserves_tora_and_tdz_anchors_without_breaking_taxi_routing() {
    let server = TestServer::start(base_config()).await;
    let mut client = TestClient::new(server.http_base(), server.ws_base());
    let login = client.trainer_login(TEST_TRAINER_HASH).await.unwrap();

    // Reject duplicate TORA, TDZ, and TAXI capabilities at session creation.
    for duplicate in [
        vec![AnchorCapability::Tora, AnchorCapability::Tora],
        vec![AnchorCapability::Tdz, AnchorCapability::Tdz],
        vec![AnchorCapability::Taxi, AnchorCapability::Taxi],
    ] {
        let err = client
            .create_session_with_sector_and_anchors(
                "Invalid",
                None,
                vec![GroundAnchor {
                    id: "RWY-36R-TORA".into(),
                    lat_deg: 50.3246194444,
                    lon_deg: 30.9038333333,
                    speed_class: atc_shared::AnchorSpeedClass::Main,
                    capabilities: duplicate,
                }],
            )
            .await
            .expect_err("duplicate capability must be rejected");
        assert!(
            matches!(
                err,
                atc_test_support::client::HttpError::Status { status, .. } if status.as_u16() == 400
            ),
            "expected HTTP 400, got {err}"
        );
    }

    // Valid TORA (coexisting with TAXI) and standalone TDZ anchors are accepted and preserved.
    let session = client
        .create_session_with_sector_and_anchors(
            "Tower",
            None,
            vec![
                GroundAnchor {
                    id: "RWY-36R-TORA".into(),
                    lat_deg: 50.3246194444,
                    lon_deg: 30.9038333333,
                    speed_class: atc_shared::AnchorSpeedClass::Main,
                    capabilities: vec![AnchorCapability::Taxi, AnchorCapability::Tora],
                },
                GroundAnchor {
                    id: "RWY-36R-TDZ".into(),
                    lat_deg: 50.3273144486,
                    lon_deg: 30.9040313268,
                    speed_class: atc_shared::AnchorSpeedClass::Main,
                    capabilities: vec![AnchorCapability::Tdz],
                },
            ],
        )
        .await
        .unwrap()
        .session;
    let sid = session.session_id.as_str();
    let mut trainer = connect(&client, login.trainer_token.as_str(), sid).await;
    assert!(matches!(
        command(
            &mut trainer,
            sid,
            json!({"kind": "mark_clearance_received"})
        )
        .await,
        ServerEvent::AircraftUpdated(_)
    ));
    assert!(matches!(
        command(&mut trainer, sid, json!({"kind": "approve_startup"})).await,
        ServerEvent::AircraftUpdated(_)
    ));

    // A TORA anchor with TAXI capability is valid in ground taxi routes.
    assert!(matches!(
        command(
            &mut trainer,
            sid,
            json!({"kind": "set_ground_route", "anchor_ids": ["RWY-36R-TORA"]})
        )
        .await,
        ServerEvent::AircraftUpdated(p)
            if p.aircraft.physical.draft_ground_route == ["RWY-36R-TORA".into()]
    ));

    // A TDZ-only anchor is rejected for ground taxi routes without mutating aircraft state.
    rejected(
        &mut trainer,
        &client,
        sid,
        json!({"kind": "set_ground_route", "anchor_ids": ["RWY-36R-TDZ"]}),
        "bad_request",
    )
    .await;
}
