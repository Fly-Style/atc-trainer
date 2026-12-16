//! HTTP and WebSocket session handshakes.
//!
//! Covers trainer authentication, session creation, student positions for GND and TWR,
//! status transitions draft → waiting_for_student → running, scenario TOML population,
//! partial sector identity fallback, unknown session 404, and unauthenticated WS rejection.

use atc_shared::protocol::CreateSessionResponse;
use atc_shared::role::StudentPositionType;
use atc_shared::session::SessionStatus;
use atc_test_support::client::TestClient;
use atc_test_support::fixtures::TEST_TRAINER_HASH;
use atc_test_support::server::TestServer;
use reqwest::StatusCode;

async fn start_server() -> (TestServer, TestClient) {
    TestServer::start_with_client().await
}

#[tokio::test]
async fn http_session_lifecycle_populates_builtin_scenario_positions_and_sector_fallback() {
    let (_s, mut c) = start_server().await;
    let login = c.trainer_login(TEST_TRAINER_HASH).await.expect("login ok");
    assert!(!login.trainer_token.as_str().is_empty());
    assert!(!login.trainer_id.as_str().is_empty());

    // After create: Draft + bundled scenario aircraft + default active runway.
    let gnd_session = c.create_session("Evening training").await.unwrap();
    let sid = gnd_session.session.session_id.as_str().to_owned();
    assert!(!sid.is_empty());
    assert!(!gnd_session.session.session_hash.as_str().is_empty());
    let state = c.session_state(&sid, login.trainer_token.as_str()).await;
    assert_eq!(state.status, SessionStatus::Draft);
    assert!(!state.aircraft.is_empty());
    assert!(state.aircraft.iter().any(|a| a.callsign == "YL-VFR"));
    assert!(state.aircraft.iter().any(|a| a.callsign == "BTI201"));
    assert_eq!(state.active_runway, "36");

    // Creating a GND student position transitions Draft -> WaitingForStudent.
    let gnd = c
        .create_student_position(&sid, StudentPositionType::Gnd)
        .await
        .unwrap();
    assert_eq!(gnd.position_type, StudentPositionType::Gnd);
    let state = c.session_state(&sid, login.trainer_token.as_str()).await;
    assert_eq!(state.status, SessionStatus::WaitingForStudent);

    // Starting transitions WaitingForStudent -> Running.
    let started = c.start_session(&sid).await.unwrap();
    assert_eq!(started.status, SessionStatus::Running);

    // TWR student positions are also supported.
    let twr_session = c.create_session("Tower training").await.unwrap();
    let twr = c
        .create_student_position(
            twr_session.session.session_id.as_str(),
            StudentPositionType::Twr,
        )
        .await
        .unwrap();
    assert_eq!(twr.position_type, StudentPositionType::Twr);

    // Partial sector identity (sector_id without sector_name) falls back to the builtin sector.
    let response = c
        .http
        .post(format!("{}/api/v1/sessions", c.http_base))
        .bearer_auth(login.trainer_token.as_str())
        .json(&serde_json::json!({ "name": "partial", "sector_id": "sector-0123456789abcdef" }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created: CreateSessionResponse = response.json().await.unwrap();
    let fallback_state = c
        .session_state(
            created.session.session_id.as_str(),
            login.trainer_token.as_str(),
        )
        .await;
    assert_eq!(fallback_state.sector_id.as_str(), "airport_v1");
}

#[tokio::test]
async fn http_and_ws_reject_invalid_credentials_and_unknown_session() {
    let (_s, mut c) = start_server().await;

    let bad_login = c.trainer_login_raw("wrong-hash").await.unwrap();
    assert_eq!(bad_login.status(), StatusCode::UNAUTHORIZED);

    let login = c.trainer_login(TEST_TRAINER_HASH).await.unwrap();
    let unknown = c
        .get_session_raw("sess_unknown", login.trainer_token.as_str())
        .await
        .unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

    let err = c.connect_ws_raw("token=bad&session_id=sess_missing").await;
    assert!(err.is_err(), "connect without valid token must be rejected");
}
