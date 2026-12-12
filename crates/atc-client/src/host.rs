//! In-process session hosting for the instructor app: the Axum router runs on
//! a dedicated thread inside the desktop process, no separate server binary.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::{fmt, io};

use atc_server::error::AppError;
use atc_server::logging::POSITION_STATUS_OPEN;
use atc_server::sessions::prefixed_id;
use atc_server::{build_router, ServerConfig};

const LOOPBACK_EPHEMERAL_ADDR: &str = "127.0.0.1:0";
use atc_shared::ids::{PositionId, SessionId, TrainerId, TrainerToken};
use atc_shared::role::StudentPositionType;
use atc_shared::scenario::ResolvedScenario;
use atc_shared::sector::SectorIdentity;
use atc_shared::session::{ConnectionState, SessionCatalog, SessionStatus, StudentPosition};
use axum::Router;
use thiserror::Error;
use tokio::sync::oneshot;

/// The invitation and trainer connection details for a running in-app session.
pub struct HostInfo {
    pub address: String,
    pub join_string: String,
    pub session_id: SessionId,
    pub trainer_token: TrainerToken,
    pub log_path: Option<PathBuf>,
}

impl fmt::Debug for HostInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostInfo")
            .field("address", &self.address)
            .field("session_id", &self.session_id)
            .field("log_path", &self.log_path)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Error)]
pub enum HostError {
    #[error("cannot bind {address}: {source}")]
    Bind { address: String, source: io::Error },
    #[error("cannot prepare the listener: {0}")]
    Listener(#[source] io::Error),
    #[error("cannot start the server runtime: {0}")]
    Runtime(#[source] io::Error),
    #[error("cannot start the host thread: {0}")]
    Thread(#[source] io::Error),
    #[error(transparent)]
    Session(#[from] AppError),
}

#[derive(Debug)]
pub struct HostStartup {
    pub info: HostInfo,
    pub listener: TcpListener,
    pub router: Router,
}

/// Bind the listener and create the session in-process so any failure is
/// reported before an invitation is shown.
///
/// # Errors
///
/// Returns an error if binding, listener setup, or initial session creation fails.
pub fn prepare(
    bind_address: &str,
    identity: &SectorIdentity,
    scenario: Option<ResolvedScenario>,
    catalog: SessionCatalog,
) -> Result<HostStartup, HostError> {
    prepare_with_log_dir(bind_address, identity, scenario, catalog, None)
}

/// Bind the listener and create the session in-process, writing per-session logs to
/// `log_dir` when provided.
///
/// # Errors
///
/// Returns an error if binding, listener setup, or initial session creation fails.
pub fn prepare_with_log_dir(
    bind_address: &str,
    identity: &SectorIdentity,
    scenario: Option<ResolvedScenario>,
    catalog: SessionCatalog,
    log_dir: Option<PathBuf>,
) -> Result<HostStartup, HostError> {
    let listener = TcpListener::bind(bind_address).map_err(|source| HostError::Bind {
        address: bind_address.to_owned(),
        source,
    })?;
    let addr = listener.local_addr().map_err(HostError::Listener)?;
    // tokio refuses to register a blocking socket with its runtime.
    listener
        .set_nonblocking(true)
        .map_err(HostError::Listener)?;
    let config = ServerConfig {
        bind_address: addr.to_string(),
        trainer_hashes: Vec::new(),
        log_dir,
        builtin_scenario_toml: None,
    };
    let (router, state) = build_router(config);
    let trainer_id = TrainerId::new(prefixed_id("tr_", 6));
    let trainer_token = state.tokens.issue_trainer(trainer_id.clone());
    let (name, position_type) = scenario.as_ref().map_or_else(
        || (identity.name.clone(), StudentPositionType::Gnd),
        |scenario| (scenario.name.clone(), scenario.student_position_type),
    );
    let session = state.registry.create_with_scenario(
        &state.config,
        name,
        trainer_id.clone(),
        identity.clone(),
        scenario,
        catalog,
    )?;
    let (session_id, join_string, log_path, log, start_log) = {
        let mut record = session
            .lock()
            .map_err(|_| AppError::Internal("session state poisoned".into()))?;
        // Mirrors http::create_student_position without a self-HTTP round trip.
        record.student_position = Some(StudentPosition {
            position_id: PositionId::new(prefixed_id("pos_", 6)),
            position_type,
            position_callsign: None,
            frequency_mhz: None,
            occupied: false,
            connection_state: ConnectionState::Disconnected,
        });
        record.status = SessionStatus::WaitingForStudent;
        record.revision = record.revision.saturating_add(1);
        (
            record.session_id.clone(),
            record.session_hash.as_str().to_owned(),
            record.log.file_path().map(Path::to_path_buf),
            std::sync::Arc::clone(&record.log),
            record.session_start_log(),
        )
    };
    log.write_session_started(trainer_id.as_str(), &start_log);
    log.write_position_active(
        trainer_id.as_str(),
        position_type,
        None,
        None,
        POSITION_STATUS_OPEN,
    );
    Ok(HostStartup {
        info: HostInfo {
            address: format!("http://{addr}"),
            join_string,
            session_id,
            trainer_token,
            log_path,
        },
        listener,
        router,
    })
}

/// Serve for the process lifetime on a thread owning its runtime. The startup
/// outcome is reported through the returned receiver before accepting traffic.
///
/// # Errors
///
/// Returns an error if the host thread cannot start. Startup errors are sent through the receiver.
pub fn spawn(
    identity: SectorIdentity,
    scenario: Option<ResolvedScenario>,
    catalog: SessionCatalog,
) -> Result<oneshot::Receiver<Result<HostInfo, HostError>>, HostError> {
    spawn_with_log_dir(identity, scenario, catalog, None)
}

/// Serve for the process lifetime on a thread owning its runtime, writing per-session
/// logs into `log_dir` when provided.
///
/// # Errors
///
/// Returns an error if the host thread cannot start. Startup errors are sent through the receiver.
pub fn spawn_with_log_dir(
    identity: SectorIdentity,
    scenario: Option<ResolvedScenario>,
    catalog: SessionCatalog,
    log_dir: Option<PathBuf>,
) -> Result<oneshot::Receiver<Result<HostInfo, HostError>>, HostError> {
    let (ready, receiver) = oneshot::channel();
    std::thread::Builder::new()
        .name("atc-host".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = ready.send(Err(HostError::Runtime(error)));
                    return;
                }
            };
            runtime.block_on(async move {
                let startup = match prepare_with_log_dir(
                    LOOPBACK_EPHEMERAL_ADDR,
                    &identity,
                    scenario,
                    catalog,
                    log_dir,
                ) {
                    Ok(startup) => startup,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let listener = match tokio::net::TcpListener::from_std(startup.listener) {
                    Ok(listener) => listener,
                    Err(error) => {
                        let _ = ready.send(Err(HostError::Listener(error)));
                        return;
                    }
                };
                let _ = ready.send(Ok(startup.info));
                let _ = axum::serve(listener, startup.router).await;
            });
        })
        .map_err(HostError::Thread)?;
    Ok(receiver)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::ws;
    use atc_shared::ids::{SectorId, SessionHash};
    use atc_shared::protocol::{JoinStudentRequest, JoinStudentResponse, ServerEvent};
    use atc_shared::scenario::ScenarioFile;
    use atc_shared::session::{AtcPosition, SessionState};
    use tokio::time::{timeout, Duration};

    fn identity() -> SectorIdentity {
        SectorIdentity {
            sector_id: SectorId::new("sector-0123456789abcdef"),
            name: "UKBU".into(),
        }
    }

    async fn start_hosted() -> HostInfo {
        spawn(identity(), None, SessionCatalog::default())
            .unwrap()
            .await
            .unwrap()
            .unwrap()
    }

    async fn join_student(info: &HostInfo) -> JoinStudentResponse {
        reqwest::Client::new()
            .post(format!("{}/api/v1/sessions/join-student", info.address))
            .json(&JoinStudentRequest {
                session_hash: SessionHash::new(info.join_string.clone()),
            })
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn initial_snapshot(
        address: &str,
        token: &str,
        session_id: &SessionId,
    ) -> Box<SessionState> {
        timeout(Duration::from_secs(3), async {
            let ws_base = crate::core::ws_base_from_http(address).unwrap();
            let mut connection = ws::open(&ws_base, token, session_id).await.unwrap();
            assert!(matches!(
                connection.events.recv().await,
                Some(ServerEvent::Hello(_))
            ));
            let Some(ServerEvent::SessionState(snapshot)) = connection.events.recv().await else {
                panic!("expected the initial session snapshot");
            };
            snapshot
        })
        .await
        .expect("timed out waiting for the initial session snapshot")
    }

    #[test]
    fn startup_fails_when_the_bind_address_is_invalid() {
        let error =
            prepare("not-an-address", &identity(), None, SessionCatalog::default()).unwrap_err();
        assert!(matches!(error, HostError::Bind { .. }), "{error}");
        assert!(error.to_string().contains("not-an-address"), "{error}");
    }

    #[test]
    fn startup_reports_a_loopback_address_and_join_string() {
        let startup =
            prepare("127.0.0.1:0", &identity(), None, SessionCatalog::default()).unwrap();
        assert!(
            startup.info.address.starts_with("http://127.0.0.1:"),
            "{}",
            startup.info.address
        );
        assert!(
            startup.info.join_string.starts_with("join-"),
            "{}",
            startup.info.join_string
        );
    }

    #[tokio::test]
    async fn empty_hosted_session_admits_a_student_and_sends_an_empty_snapshot() {
        let info = start_hosted().await;
        let joined = join_student(&info).await;
        assert_eq!(joined.position_type, StudentPositionType::Gnd);
        assert_eq!(joined.airport_icao, None);
        let snapshot = initial_snapshot(
            &info.address,
            joined.student_token.as_str(),
            &joined.session_id,
        )
        .await;
        assert_eq!(snapshot.airport_icao, None);
        assert_eq!(
            snapshot.aircraft.len(),
            0,
            "a new empty session must not contain traffic"
        );
    }

    #[tokio::test]
    async fn host_and_student_receive_the_same_canonical_ukbb_traffic() {
        let mut file =
            ScenarioFile::from_toml_str(include_str!("../../../docs/scenario-ukbb-gnd-36r.toml"))
                .unwrap();
        file.student_position_type = StudentPositionType::Twr;
        let scenario = file
            .resolve(|_| panic!("this UKBB exercise uses explicit coordinates"))
            .unwrap();
        let atc_positions = vec![
            AtcPosition {
                callsign: "UKBB_DEL".into(),
                frequency_mhz: "130.275".into(),
            },
            AtcPosition {
                callsign: "UKBB_GND".into(),
                frequency_mhz: "118.050".into(),
            },
        ];
        let info = spawn(
            identity(),
            Some(scenario.clone()),
            SessionCatalog {
                anchors: Vec::new(),
                atc_positions: atc_positions.clone(),
                traffic_patterns: Vec::new(),
                vfr_points: Vec::new(),
            },
        )
        .unwrap()
        .await
        .unwrap()
        .unwrap();
        let joined = join_student(&info).await;
        assert_eq!(joined.session_id, info.session_id);
        assert_eq!(joined.airport_icao.as_deref(), Some("UKBB"));
        assert_eq!(joined.position_type, StudentPositionType::Twr);

        let (host, student) = tokio::join!(
            initial_snapshot(&info.address, info.trainer_token.as_str(), &info.session_id),
            initial_snapshot(
                &info.address,
                joined.student_token.as_str(),
                &joined.session_id
            ),
        );
        for snapshot in [host, student] {
            assert_eq!(snapshot.airport_icao.as_deref(), Some("UKBB"));
            assert_eq!(snapshot.name, scenario.name);
            assert_eq!(snapshot.active_runway, scenario.initial_active_runway);
            assert_eq!(snapshot.metar, scenario.metar);
            assert_eq!(snapshot.aircraft, scenario.aircraft);
            assert_eq!(snapshot.atc_positions, atc_positions);
        }
    }

    #[tokio::test]
    async fn hosted_session_reports_the_loaded_sector_identity() {
        let info = start_hosted().await;
        let joined = join_student(&info).await;
        let state: SessionState = reqwest::Client::new()
            .get(format!(
                "{}/api/v1/sessions/{}",
                info.address, joined.session_id
            ))
            .bearer_auth(joined.student_token.as_str())
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(state.sector_id, identity().sector_id);
        assert_eq!(state.sector_name, "UKBU");
    }

    #[test]
    fn hosted_session_writes_session_log_only_when_log_dir_is_configured() {
        const EVENT_SESSION_STARTED: &str = "event=session_started";
        const EVENT_POSITION_ACTIVE: &str = "event=position_active";

        let without_log = prepare(
            LOOPBACK_EPHEMERAL_ADDR,
            &identity(),
            None,
            SessionCatalog::default(),
        )
        .unwrap();
        assert!(without_log.info.log_path.is_none());

        let log_dir = std::env::temp_dir().join(format!(
            "atc-trainer-host-log-test-{}",
            prefixed_id("run_", 8)
        ));
        let startup = prepare_with_log_dir(
            LOOPBACK_EPHEMERAL_ADDR,
            &identity(),
            None,
            SessionCatalog::default(),
            Some(log_dir.clone()),
        )
        .unwrap();
        let log_path = startup
            .info
            .log_path
            .clone()
            .expect("log path should be set when log_dir is provided");
        assert!(log_path.starts_with(&log_dir), "{}", log_path.display());

        // Drop startup so the background writer flushes and exits cleanly.
        drop(startup);
        let mut content = String::new();
        for _ in 0..50 {
            if let Ok(text) = std::fs::read_to_string(&log_path) {
                if text.contains(EVENT_SESSION_STARTED) && text.contains(EVENT_POSITION_ACTIVE) {
                    content = text;
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            content.contains(EVENT_SESSION_STARTED),
            "missing session_started in {content}"
        );
        assert!(
            content.contains("event=position_active position_type=gnd"),
            "missing position_active in {content}"
        );
        let _ = std::fs::remove_dir_all(&log_dir);
    }
}
