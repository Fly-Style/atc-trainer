use std::sync::Arc;

use atc_shared::ids::TrainerId;
use atc_shared::protocol::{
    CreateSessionRequest, CreateSessionResponse, CreateStudentPositionRequest,
    CreateStudentPositionResponse, JoinStudentRequest, JoinStudentResponse, StartSessionRequest,
    StartSessionResponse, TrainerLoginRequest, TrainerLoginResponse,
};
use atc_shared::role::Role;
use atc_shared::sector::SectorIdentity;
use atc_shared::session::{SessionCatalog, SessionState};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;

use crate::app::AppState;
use crate::auth::{BearerToken, TokenSubject};
use crate::error::AppError;
use crate::logging::{LogActor, PositionEvent};
use crate::sessions::{lock_session, prefixed_id, SessionSeed};

const POSITION_OPEN_RESPONSE: &str = "open";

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
    let _trainer_id = require_trainer(&state, &token)?;
    let arc = state
        .registry
        .get(session_id.as_str())
        .ok_or(AppError::SessionNotFound)?;
    let (position, log) = {
        let mut rec = lock_session(&arc)?;
        let position = rec.open_student_position(&arc, req.position_type)?;
        (position, Arc::clone(&rec.log))
    };
    log.write_position_active(LogActor::Instructor, &position, PositionEvent::Opened);
    Ok(Json(CreateStudentPositionResponse {
        position_id: position.position_id,
        position_type: position.position_type,
        status: POSITION_OPEN_RESPONSE.into(),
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
    let (session_id, position, sector_id, sector_name, airport_icao, log) = {
        let mut rec = lock_session(&arc)?;
        let position = rec.occupy_student_position()?;
        (
            rec.session_id.clone(),
            position,
            rec.sector_id.clone(),
            rec.sector_name.clone(),
            rec.airport_icao.clone(),
            Arc::clone(&rec.log),
        )
    };
    log.write_position_active(LogActor::Student, &position, PositionEvent::Joined);
    let student_token = state
        .tokens
        .issue_student(session_id.clone(), position.position_id.clone());
    Ok(Json(JoinStudentResponse {
        student_token,
        session_id,
        position_id: position.position_id,
        position_type: position.position_type,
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
    let _trainer_id = require_trainer(&state, &token)?;
    let arc = state
        .registry
        .get(session_id.as_str())
        .ok_or(AppError::SessionNotFound)?;
    let (status, log, start_log) = {
        let mut rec = lock_session(&arc)?;
        let start_log = rec.start(&arc)?;
        (rec.status, Arc::clone(&rec.log), start_log)
    };
    log.write_session_started(&start_log);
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
