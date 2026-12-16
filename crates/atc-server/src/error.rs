use atc_shared::protocol::{ApiError, ApiErrorBody};
use atc_shared::rules::Refusal;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

impl From<Refusal> for AppError {
    fn from(refusal: Refusal) -> Self {
        Self::BadRequest(refusal.to_string())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("unauthorized")]
    Unauthorized,
    #[error("forbidden")]
    Forbidden,
    #[error("session not found")]
    SessionNotFound,
    #[error("invalid session hash")]
    InvalidSessionHash,
    #[error("student position missing")]
    StudentPositionMissing,
    #[error("student position occupied")]
    StudentPositionOccupied,
    #[error("student position already exists")]
    StudentPositionAlreadyExists,
    #[error("aircraft not found")]
    AircraftNotFound,
    #[error("session already ended")]
    SessionEnded,
    #[error("bad request: {0}")]
    BadRequest(String),
    #[error("internal error: {0}")]
    Internal(String),
}

impl AppError {
    pub(crate) const fn code(&self) -> &'static str {
        match self {
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::SessionNotFound => "session_not_found",
            Self::InvalidSessionHash => "invalid_session_hash",
            Self::StudentPositionMissing => "student_position_missing",
            Self::StudentPositionOccupied => "student_position_occupied",
            Self::StudentPositionAlreadyExists => "student_position_already_exists",
            Self::AircraftNotFound => "aircraft_not_found",
            Self::SessionEnded => "session_ended",
            Self::BadRequest(_) => "bad_request",
            Self::Internal(_) => "internal_error",
        }
    }

    const fn status(&self) -> StatusCode {
        match self {
            Self::Unauthorized | Self::InvalidSessionHash => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::SessionNotFound | Self::AircraftNotFound => StatusCode::NOT_FOUND,
            Self::StudentPositionMissing | Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::StudentPositionOccupied
            | Self::StudentPositionAlreadyExists
            | Self::SessionEnded => StatusCode::CONFLICT,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let body = ApiError {
            error: ApiErrorBody {
                code: self.code().to_string(),
                message: self.to_string(),
            },
        };
        (self.status(), Json(body)).into_response()
    }
}
