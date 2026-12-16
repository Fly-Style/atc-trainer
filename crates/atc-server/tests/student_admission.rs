//! Student admission over HTTP — one invitation admits one student, the join
//! response carries the session's sector identity (never geometry), and the
//! issued credentials stay scoped to the session and the student role.

use atc_shared::ids::SectorId;
use atc_shared::protocol::{ApiError, JoinStudentResponse};
use atc_shared::role::StudentPositionType;
use atc_shared::sector::SectorIdentity;
use atc_test_support::client::TestClient;
use atc_test_support::fixtures::TEST_TRAINER_HASH;
use atc_test_support::server::TestServer;
use reqwest::StatusCode;

fn loaded_sector() -> SectorIdentity {
    SectorIdentity {
        sector_id: SectorId::new("sector-0123456789abcdef"),
        name: "UKBU".into(),
    }
}

async fn start_server() -> (TestServer, TestClient) {
    TestServer::start_with_client().await
}

#[tokio::test]
async fn student_admission_binds_sector_identity_and_rejects_invalid_or_occupied_joins() {
    let (_s, mut c) = start_server().await;

    // Invalid invitation hash is rejected with 401 invalid_session_hash.
    let invalid = c.join_student_raw("join-NOPE").await.unwrap();
    assert_eq!(invalid.status(), StatusCode::UNAUTHORIZED);
    let error: ApiError = invalid.json().await.unwrap();
    assert_eq!(error.error.code, "invalid_session_hash");

    // Bound loaded sector: raw wire payload contains only credentials & identity (no geometry).
    c.trainer_login(TEST_TRAINER_HASH).await.unwrap();
    let session = c
        .create_session_with_sector("Ground training", &loaded_sector())
        .await
        .unwrap();
    let position = c
        .create_student_position(
            session.session.session_id.as_str(),
            StudentPositionType::Gnd,
        )
        .await
        .unwrap();
    let raw_join = c
        .join_student_raw(session.session.session_hash.as_str())
        .await
        .unwrap();
    assert_eq!(raw_join.status(), StatusCode::OK);
    let wire: serde_json::Value = raw_join.json().await.unwrap();
    let mut actual_keys: Vec<&str> = wire
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut expected_keys = vec![
        "student_token",
        "session_id",
        "position_id",
        "position_type",
        "sector_id",
        "sector_name",
        "airport_icao",
    ];
    actual_keys.sort_unstable();
    expected_keys.sort_unstable();
    assert_eq!(actual_keys, expected_keys);

    let joined: JoinStudentResponse = serde_json::from_value(wire).unwrap();
    assert_eq!(joined.session_id, session.session.session_id);
    assert_eq!(joined.position_id, position.position_id);
    assert_eq!(joined.position_type, StudentPositionType::Gnd);
    assert_eq!(joined.sector_id, loaded_sector().sector_id);
    assert_eq!(joined.sector_name, "UKBU");
    let state = c
        .session_state(joined.session_id.as_str(), joined.student_token.as_str())
        .await;
    assert_eq!(state.sector_id, loaded_sector().sector_id);
    assert_eq!(state.sector_name, "UKBU");

    // Second admission to the already-occupied student position is rejected with 409.
    let duplicate = c
        .join_student_raw(session.session.session_hash.as_str())
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    let error: ApiError = duplicate.json().await.unwrap();
    assert_eq!(error.error.code, "student_position_occupied");

    // Session created without a loaded sector defaults to the builtin sector identity.
    let default_session = c.create_session("Builtin training").await.unwrap();
    c.create_student_position(
        default_session.session.session_id.as_str(),
        StudentPositionType::Gnd,
    )
    .await
    .unwrap();
    let default_joined = c
        .join_student(default_session.session.session_hash.as_str())
        .await
        .unwrap();
    assert_eq!(default_joined.sector_id.as_str(), "airport_v1");
    assert_eq!(default_joined.sector_name, "Training Airport");
}

#[tokio::test]
async fn student_token_is_scoped_to_student_role_and_its_own_session() {
    let (_s, mut c) = start_server().await;
    c.trainer_login(TEST_TRAINER_HASH).await.unwrap();
    let session = c
        .create_session_with_sector("Ground training", &loaded_sector())
        .await
        .unwrap();
    c.create_student_position(
        session.session.session_id.as_str(),
        StudentPositionType::Gnd,
    )
    .await
    .unwrap();
    let joined = c
        .join_student(session.session.session_hash.as_str())
        .await
        .unwrap();
    let student_token = joined.student_token.as_str();
    let session_id = session.session.session_id.as_str();

    // Student token cannot call instructor-only endpoints.
    for (url, body) in [
        (
            format!("{}/api/v1/sessions", c.http_base),
            serde_json::json!({ "name": "student takeover" }),
        ),
        (
            format!("{}/api/v1/sessions/{}/start", c.http_base, session_id),
            serde_json::json!({}),
        ),
        (
            format!(
                "{}/api/v1/sessions/{}/student-position",
                c.http_base, session_id
            ),
            serde_json::json!({ "position_type": "twr" }),
        ),
    ] {
        let resp = c
            .http
            .post(url)
            .bearer_auth(student_token)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let error: ApiError = resp.json().await.unwrap();
        assert_eq!(error.error.code, "unauthorized");
    }

    // Student token cannot read another session.
    let other_session = c.create_session("Other training").await.unwrap();
    let response = c
        .get_session_raw(other_session.session.session_id.as_str(), student_token)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let error: ApiError = response.json().await.unwrap();
    assert_eq!(error.error.code, "forbidden");
}
