use crate::core::session::ws_base_from_http;
use std::time::Duration;

use atc_shared::{
    ids::{SessionHash, SessionId},
    protocol::{ApiError, JoinStudentRequest, JoinStudentResponse},
};

use crate::transport::{
    http::{parse_http_origin, HttpClient, HttpError},
    ws::{self, WsSession},
};

const INVALID_HOST_ADDRESS_MSG: &str = "Enter a host address, for example http://127.0.0.1:8080.";
const UNSUPPORTED_HTTPS_MSG: &str = "HTTPS is not supported yet. Use an http:// host address.";

/// Normalizes a host authority into an HTTP origin.
///
/// # Errors
///
/// Returns an error for malformed addresses, unsupported schemes (including `https://`), or extra URL parts.
pub fn host_address(address: &str) -> Result<String, &'static str> {
    parse_http_origin(address, false)
        .map(|origin| origin.origin_string())
        .map_err(|error| match error {
            HttpError::UnsupportedScheme => UNSUPPORTED_HTTPS_MSG,
            _ => INVALID_HOST_ADDRESS_MSG,
        })
}

/// Requests a student seat using an invitation.
///
/// # Errors
///
/// Returns the user-facing error for a timeout, connection failure, or rejected request.
pub async fn join(address: String, invitation: String) -> Result<JoinStudentResponse, String> {
    let client = HttpClient::new(address);
    let request = JoinStudentRequest {
        session_hash: SessionHash::new(invitation),
    };
    tokio::time::timeout(Duration::from_secs(15), client.join_student(&request))
        .await
        .map_err(|_| "The host did not respond in time.".to_owned())?
        .map_err(|error| match error {
            HttpError::Status { status, body } => {
                match serde_json::from_str::<ApiError>(&body)
                    .ok()
                    .as_ref()
                    .map(|body| body.error.code.as_str())
                {
                    Some("invalid_session_hash") => "Invalid student invitation.".into(),
                    Some("student_position_occupied") => {
                        "The student position is already occupied.".into()
                    }
                    Some("student_position_missing") => "The host has no student position.".into(),
                    _ => format!("The host rejected the join request (HTTP {status})."),
                }
            }
            HttpError::UnsupportedScheme => UNSUPPORTED_HTTPS_MSG.into(),
            HttpError::InvalidAddress(_) => INVALID_HOST_ADDRESS_MSG.into(),
            HttpError::Transport(_) => {
                "Could not reach the host. Check the address and try again.".into()
            }
            HttpError::ResponseTooLarge | HttpError::InvalidResponse(_) | HttpError::Parse(_) => {
                "The host returned an incompatible join response.".into()
            }
        })
}

/// Opens the session event stream for the authenticated client.
///
/// # Errors
///
/// Returns the user-facing error if the URL is invalid, the upgrade fails, or it times out.
pub async fn connect_ws(
    http_address: String,
    token: String,
    session_id: SessionId,
) -> Result<WsSession, String> {
    let ws_base = ws_base_from_http(&http_address).map_err(str::to_owned)?;
    tokio::time::timeout(
        Duration::from_secs(15),
        ws::open(&ws_base, &token, &session_id),
    )
    .await
    .map_err(|_| "Timed out connecting to the session stream.".to_owned())?
    .map_err(|error| format!("Could not connect to the session stream: {error}"))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::core::session::matches_sector;
    use crate::core::traffic;
    use crate::core::CachedSession;
    use crate::host;
    use crate::sector;
    use atc_shared::ids::SectorId;
    use atc_shared::protocol::ServerEvent;
    use atc_shared::scenario::ScenarioFile;
    use atc_shared::sector::SectorIdentity;

    fn expanded_lines(item: &traffic::TrafficRenderItem<'_>) -> (String, String) {
        let label = item.label(true, atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT);
        let row = |index: usize| {
            label
                .rows
                .get(index)
                .map(|row| row.text.clone())
                .unwrap_or_default()
        };
        (row(0), row(1))
    }

    #[test]
    fn join_address_accepts_a_bare_host_or_copied_url() {
        for address in [
            "127.0.0.1:8080",
            " http://127.0.0.1:8080/ ",
            "HTTP://127.0.0.1:8080/",
        ] {
            assert_eq!(host_address(address), Ok("http://127.0.0.1:8080".into()));
        }
    }

    #[test]
    fn join_address_rejects_non_http_urls_and_paths() {
        assert_eq!(
            host_address("https://127.0.0.1:8080"),
            Err(UNSUPPORTED_HTTPS_MSG)
        );
        for address in [
            "",
            "ftp://example.test",
            "http://example.test/other",
            "http://user@example.test",
        ] {
            assert_eq!(
                host_address(address),
                Err(INVALID_HOST_ADDRESS_MSG),
                "{address}"
            );
        }
    }

    #[tokio::test]
    async fn an_admitted_student_can_correct_the_local_sector_without_rejoining() {
        let expected = SectorIdentity {
            name: "Test sector".into(),
            sector_id: SectorId::new("sector-expected"),
        };
        let wrong = SectorIdentity {
            name: expected.name.clone(),
            sector_id: SectorId::new("sector-other"),
        };
        let host = host::prepare(
            "127.0.0.1:0",
            &expected,
            None,
            atc_shared::session::SessionCatalog::default(),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::from_std(host.listener).unwrap();
        let server = tokio::spawn(async move { atc_server::serve(listener, host.router).await });
        let address = host.info.address;
        let invitation = host.info.join_string;

        assert_eq!(
            join(address.clone(), "wrong-invitation".into())
                .await
                .unwrap_err(),
            "Invalid student invitation."
        );
        let admission = join(address.clone(), invitation.clone()).await.unwrap();
        assert!(!matches_sector(&admission, None));
        assert!(!matches_sector(&admission, Some(&wrong)));
        assert!(matches_sector(&admission, Some(&expected)));
        assert_eq!(
            join(address, invitation).await.unwrap_err(),
            "The student position is already occupied."
        );

        server.abort();
    }

    #[tokio::test]
    async fn connect_ws_streams_canonical_scenario_state_to_host_and_student_without_local_scenario(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("COAST.isc");
        let include = dir.path().join("Include");
        fs::create_dir(&include).unwrap();
        fs::write(&manifest, "[GEO]\nF;zzxy.geo\n").unwrap();
        fs::write(
            include.join("zzxy.geo"),
            "-33.000;-71.000;-32.990;-70.990;RUNWAY;\n",
        )
        .unwrap();
        fs::write(
            include.join("zzxy.gts"),
            "100;ZZXY;-32.996;-70.995;\n3;ZZXY;-32.994;-70.996;\n3;ZZXY;-32.993;-70.994;\n",
        )
        .unwrap();
        let sector = sector::load(&manifest).unwrap();

        let scenario = ScenarioFile::from_toml_str(
            r#"
scenario_id = "coast_zzxy_gnd"
name = "Coast Ground"
sector = "COAST"
airport = "ZZXY"
student_position_type = "gnd"
initial_active_runway = "18"

[[aircraft]]
aircraft_id = "ac_1"
callsign = "CST101"
aircraft_type = "B738"
wake_turbulence = "M"

[aircraft.flight_plan]
flight_rules = "ifr"
departure_airfield = "ZZXY"
destination_airfield = "ZZAB"

[aircraft.physical]
ground_state = "new"
stand = "100"
heading_deg = 180.0
movement_mode = "parked"

[aircraft.student]
label_control = "assumed"
status = "cleared"
assigned_runway = "18"

[[aircraft]]
aircraft_id = "ac_2"
callsign = "CST202"
aircraft_type = "A320"
wake_turbulence = "M"

[aircraft.flight_plan]
flight_rules = "ifr"
departure_airfield = "ZZXY"
destination_airfield = "ZZCD"

[aircraft.physical]
ground_state = "new"
lat = -32.994
lon = -70.996
stand = "3"
heading_deg = 90.0
movement_mode = "parked"

[aircraft.student]
label_control = "transferred"
status = "pushback"
"#,
        )
        .unwrap();
        let (airport_idx, resolved) = sector.resolve_scenario(&scenario).unwrap();
        let airport = &sector.airports[airport_idx];

        let host = host::prepare(
            "127.0.0.1:0",
            &sector.identity,
            Some(resolved.clone()),
            atc_shared::session::SessionCatalog {
                anchors: airport.ground_anchors().unwrap(),
                atc_positions: sector.atc_positions.clone(),
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
            },
        )
        .unwrap();
        let listener = tokio::net::TcpListener::from_std(host.listener).unwrap();
        let server = tokio::spawn(async move { atc_server::serve(listener, host.router).await });

        let address = host.info.address;
        let admission = join(address.clone(), host.info.join_string).await.unwrap();
        assert!(matches_sector(&admission, Some(&sector.identity)));
        assert_eq!(admission.airport_icao.as_deref(), Some("ZZXY"));

        let mut host_ws = connect_ws(
            address.clone(),
            host.info.trainer_token.as_str().to_owned(),
            host.info.session_id.clone(),
        )
        .await
        .unwrap();
        let mut student_ws = connect_ws(
            address,
            admission.student_token.as_str().to_owned(),
            admission.session_id.clone(),
        )
        .await
        .unwrap();

        for ws in [&mut host_ws, &mut student_ws] {
            let hello = tokio::time::timeout(Duration::from_secs(3), ws.events.recv())
                .await
                .unwrap();
            assert!(matches!(hello, Some(ServerEvent::Hello(_))));
            let snapshot = tokio::time::timeout(Duration::from_secs(3), ws.events.recv())
                .await
                .unwrap();
            let Some(ServerEvent::SessionState(state)) = snapshot else {
                panic!("expected initial SessionState snapshot");
            };
            let cached = CachedSession::from_snapshot(*state);
            assert_eq!(cached.state.airport_icao.as_deref(), Some("ZZXY"));
            assert_eq!(cached.state.aircraft, resolved.aircraft);

            let items: Vec<_> = traffic::build_render_items(
                cached.state.airport_icao.as_deref(),
                airport,
                &cached.state.aircraft,
                crate::core::visibility::AircraftVisibilityPolicy::all(),
            )
            .collect();
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].position_m, airport.stands[0].position);
            assert_eq!(
                expanded_lines(&items[0]),
                ("CST101 B738/M".to_owned(), "ZZAB 18 · CLR".to_owned())
            );
            assert_eq!(items[1].position_m, airport.project_geo(-32.994, -70.996));
            assert_eq!(
                expanded_lines(&items[1]),
                ("CST202 A320/M".to_owned(), "ZZCD · PUSH".to_owned())
            );
            assert_ne!(items[0].accent_rgb, items[1].accent_rgb);
        }

        drop(student_ws);
        drop(host_ws);
        server.abort();
    }

    #[tokio::test]
    async fn connect_ws_rejects_invalid_scheme_and_unauthorized_token() {
        let bad_scheme = connect_ws(
            "ftp://127.0.0.1:8080".into(),
            "token".into(),
            SessionId::new("sess_1"),
        )
        .await;
        assert!(bad_scheme.is_err());

        let expected = SectorIdentity {
            name: "Test sector".into(),
            sector_id: SectorId::new("sector-auth-test"),
        };
        let host = host::prepare(
            "127.0.0.1:0",
            &expected,
            None,
            atc_shared::session::SessionCatalog::default(),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::from_std(host.listener).unwrap();
        let server = tokio::spawn(async move { atc_server::serve(listener, host.router).await });

        let rejected = connect_ws(
            host.info.address,
            "invalid-token".into(),
            host.info.session_id,
        )
        .await;
        assert!(rejected.is_err());

        server.abort();
    }
}
