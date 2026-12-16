//! In-process embedded session startup seam used by `atc-client`'s local host.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use atc_shared::ids::{SessionId, TrainerId, TrainerToken};
use atc_shared::role::StudentPositionType;
use atc_shared::scenario::ResolvedScenario;
use atc_shared::sector::SectorIdentity;
use atc_shared::session::SessionCatalog;
use axum::Router;

use crate::app::{build_router, ServerConfig};
use crate::error::AppError;
use crate::logging::{LogActor, PositionEvent};
use crate::sessions::{lock_session, prefixed_id};

/// Prepared in-process server router and initial session invitation credentials.
#[derive(Debug)]
pub struct EmbeddedSession {
    pub session_id: SessionId,
    pub join_string: String,
    pub trainer_token: TrainerToken,
    pub log_path: Option<PathBuf>,
    pub router: Router,
}

/// Create an in-process session, open its student position through [`SessionRecord`]'s
/// lifecycle checks, emit the initial session log entries, and return the bound router.
///
/// # Errors
///
/// Returns [`AppError`] if catalog validation, session creation, or student position opening fails.
pub fn open(
    config: ServerConfig,
    identity: &SectorIdentity,
    scenario: Option<ResolvedScenario>,
    catalog: SessionCatalog,
) -> Result<EmbeddedSession, AppError> {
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
        trainer_id,
        identity.clone(),
        scenario,
        catalog,
    )?;
    let (session_id, join_string, log_path, log, start_log, position) = {
        let mut record = lock_session(&session)?;
        let position = record.open_student_position(&session, position_type)?;
        (
            record.session_id.clone(),
            record.session_hash.as_str().to_owned(),
            record.log.file_path().map(Path::to_path_buf),
            Arc::clone(&record.log),
            record.session_start_log(),
            position,
        )
    };
    log.write_session_started(&start_log);
    log.write_position_active(LogActor::Instructor, &position, PositionEvent::Opened);
    Ok(EmbeddedSession {
        session_id,
        join_string,
        trainer_token,
        log_path,
        router,
    })
}
