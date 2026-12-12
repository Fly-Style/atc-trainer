use std::sync::{Arc, OnceLock};

use atc_shared::ids::{PositionId, TrainerId};
use atc_shared::protocol::{
    CreateSessionRequest, CreateSessionResponse, CreateStudentPositionRequest,
    CreateStudentPositionResponse, JoinStudentRequest, JoinStudentResponse, StartSessionRequest,
    StartSessionResponse, TrainerLoginRequest, TrainerLoginResponse,
};
use atc_shared::role::Role;
use atc_shared::sector::{builtin_sector, SectorIdentity, SectorMetadata};
use atc_shared::session::{
    ConnectionState, SessionCatalog, SessionState, SessionStatus, StudentPosition,
};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;

use crate::app::AppState;
use crate::auth::{BearerToken, TokenSubject};
use crate::error::AppError;
use crate::logging::{ACTOR_STUDENT, POSITION_STATUS_JOINED, POSITION_STATUS_OPEN};
use crate::sessions::{lock_session, prefixed_id, SessionSeed};

pub async fn trainer_login(
    State(state): State<AppState>,
    Json(req): Json<TrainerLoginRequest>,
) -> Result<Json<TrainerLoginResponse>, AppError> {
    if !state.config.trainer_hashes.contains(&req.trainer_hash) {
        return Err(AppError::Unauthorized);
    }
    let trainer_id = TrainerId::new(prefixed_id("tr_", 6));
    let trainer_token = state.tokens.issue_trainer(trainer_id.clone());
    Ok(Json(TrainerLoginResponse {
        trainer_token,
        trainer_id,
        role: Role::Trainer,
    }))
}

fn require_trainer(state: &AppState, token: &BearerToken) -> Result<TrainerId, AppError> {
    match state.tokens.lookup(&token.0) {
        Some(TokenSubject::Trainer { trainer_id }) => Ok(trainer_id),
        _ => Err(AppError::Unauthorized),
    }
}

pub async fn create_session(
    State(state): State<AppState>,
    token: BearerToken,
    Json(req): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<CreateSessionResponse>), AppError> {
    let trainer_id = require_trainer(&state, &token)?;
    let sector = match (req.sector_id, req.sector_name) {
        (Some(sector_id), Some(name)) => Some(SectorIdentity { sector_id, name }),
        _ => None,
    };
    let airport_icao = req
        .airport_icao
        .map(|icao| icao.trim().to_ascii_uppercase());
    if airport_icao.as_deref() == Some("") {
        return Err(AppError::BadRequest(
            "airport_icao must not be empty".into(),
        ));
    }
    let seed = if airport_icao.is_some()
        || !req.initial_aircraft.is_empty()
        || req.active_runway.is_some()
        || req.metar.is_some()
    {
        Some(SessionSeed {
            airport_icao,
            aircraft: req.initial_aircraft,
            active_runway: req.active_runway.unwrap_or_else(|| "18".into()),
            metar: req.metar.unwrap_or_default(),
            transition_altitude_ft: atc_shared::session::DEFAULT_TRANSITION_ALTITUDE_FT,
        })
    } else {
        None
    };
    let session_arc = state.registry.create_seeded(
        &state.config,
        req.name,
        trainer_id,
        sector,
        seed,
        SessionCatalog {
            anchors: req.ground_anchors,
            atc_positions: req.atc_positions,
            traffic_patterns: req.traffic_patterns,
            vfr_points: req.vfr_points,
        },
    )?;
    let summary = lock_session(&session_arc)?.to_summary();
    Ok((
        StatusCode::CREATED,
        Json(CreateSessionResponse { session: summary }),
    ))
}

pub async fn create_student_position(
    State(state): State<AppState>,
    token: BearerToken,
    Path(session_id): Path<String>,
    Json(req): Json<CreateStudentPositionRequest>,
) -> Result<Json<CreateStudentPositionResponse>, AppError> {
    let trainer_id = require_trainer(&state, &token)?;
    let arc = state
        .registry
        .get(session_id.as_str())
        .ok_or(AppError::SessionNotFound)?;
    let (position_id, log) = {
        let mut rec = lock_session(&arc)?;
        if rec.status == SessionStatus::Ended {
            return Err(AppError::SessionEnded);
        }
        if rec.student_position.is_some() {
            return Err(AppError::StudentPositionAlreadyExists);
        }
        let position_id = PositionId::new(prefixed_id("pos_", 6));
        rec.student_position = Some(StudentPosition {
            position_id: position_id.clone(),
            position_type: req.position_type,
            position_callsign: None,
            frequency_mhz: None,
            occupied: false,
            connection_state: ConnectionState::Disconnected,
        });
        rec.status = SessionStatus::WaitingForStudent;
        rec.ensure_sim_task(&arc);
        rec.revision = rec.revision.saturating_add(1);
        (position_id, Arc::clone(&rec.log))
    };
    log.write_position_active(
        trainer_id.as_str(),
        req.position_type,
        None,
        None,
        POSITION_STATUS_OPEN,
    );
    Ok(Json(CreateStudentPositionResponse {
        position_id,
        position_type: req.position_type,
        status: POSITION_STATUS_OPEN.into(),
    }))
}

pub async fn join_student(
    State(state): State<AppState>,
    Json(req): Json<JoinStudentRequest>,
) -> Result<Json<JoinStudentResponse>, AppError> {
    let arc = state
        .registry
        .find_by_hash(&req.session_hash)
        .ok_or(AppError::InvalidSessionHash)?;
    let (
        session_id,
        position_id,
        position_type,
        position_callsign,
        frequency_mhz,
        sector_id,
        sector_name,
        airport_icao,
        log,
    ) = {
        let mut rec = lock_session(&arc)?;
        let position = rec
            .student_position
            .as_mut()
            .ok_or(AppError::StudentPositionMissing)?;
        if position.occupied {
            return Err(AppError::StudentPositionOccupied);
        }
        position.occupied = true;
        let position_id = position.position_id.clone();
        let position_type = position.position_type;
        let position_callsign = position
            .position_callsign
            .as_ref()
            .map(|c| c.as_str().to_owned());
        let frequency_mhz = position.frequency_mhz.clone();
        rec.revision = rec.revision.saturating_add(1);
        (
            rec.session_id.clone(),
            position_id,
            position_type,
            position_callsign,
            frequency_mhz,
            rec.sector_id.clone(),
            rec.sector_name.clone(),
            rec.airport_icao.clone(),
            Arc::clone(&rec.log),
        )
    };
    log.write_position_active(
        ACTOR_STUDENT,
        position_type,
        position_callsign.as_deref(),
        frequency_mhz.as_deref(),
        POSITION_STATUS_JOINED,
    );
    let student_token = state
        .tokens
        .issue_student(session_id.clone(), position_id.clone());
    Ok(Json(JoinStudentResponse {
        student_token,
        session_id,
        position_id,
        position_type,
        sector_id,
        sector_name,
        airport_icao,
    }))
}

pub async fn start_session(
    State(state): State<AppState>,
    token: BearerToken,
    Path(session_id): Path<String>,
    Json(_req): Json<StartSessionRequest>,
) -> Result<Json<StartSessionResponse>, AppError> {
    let trainer_id = require_trainer(&state, &token)?;
    let arc = state
        .registry
        .get(session_id.as_str())
        .ok_or(AppError::SessionNotFound)?;
    let (status, log, start_log) = {
        let mut rec = lock_session(&arc)?;
        if rec.student_position.is_none() {
            return Err(AppError::StudentPositionMissing);
        }
        rec.status = SessionStatus::Running;
        rec.ensure_sim_task(&arc);
        rec.revision = rec.revision.saturating_add(1);
        (rec.status, Arc::clone(&rec.log), rec.session_start_log())
    };
    log.write_session_started(trainer_id.as_str(), &start_log);
    Ok(Json(StartSessionResponse { status }))
}

pub async fn get_session(
    State(state): State<AppState>,
    token: BearerToken,
    Path(session_id): Path<String>,
) -> Result<Json<SessionState>, AppError> {
    let subject = state
        .tokens
        .lookup(&token.0)
        .ok_or(AppError::Unauthorized)?;
    let arc = state
        .registry
        .get(session_id.as_str())
        .ok_or(AppError::SessionNotFound)?;
    let snapshot = {
        let rec = lock_session(&arc)?;
        if let TokenSubject::Student {
            session_id: bound, ..
        } = &subject
        {
            if *bound != rec.session_id {
                return Err(AppError::Forbidden);
            }
        }
        rec.to_state()
    };
    Ok(Json(snapshot))
}

pub async fn get_sector(Path(_sector_id): Path<String>) -> impl IntoResponse {
    static BUILTIN: OnceLock<SectorMetadata> = OnceLock::new();
    Json(BUILTIN.get_or_init(builtin_sector))
}
