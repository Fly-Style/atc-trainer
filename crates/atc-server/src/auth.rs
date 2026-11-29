use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use atc_shared::ids::{PositionId, SessionId, StudentToken, TrainerId, TrainerToken};
use axum::extract::FromRequestParts;
use axum::http::request::Parts;

use crate::error::AppError;
use crate::sessions::prefixed_id;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenSubject {
    Trainer {
        trainer_id: TrainerId,
    },
    Student {
        session_id: SessionId,
        position_id: PositionId,
    },
}

#[derive(Debug, Default)]
pub struct TokenStore {
    tokens: RwLock<HashMap<Box<str>, TokenSubject>>,
}

impl TokenStore {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    #[must_use]
    pub fn issue_trainer(&self, trainer_id: TrainerId) -> TrainerToken {
        let token = prefixed_id("tok_trainer_", 20);
        let key: Box<str> = token.as_str().into();
        self.tokens
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, TokenSubject::Trainer { trainer_id });
        TrainerToken::new(token)
    }

    #[must_use]
    pub fn issue_student(&self, session_id: SessionId, position_id: PositionId) -> StudentToken {
        let token = prefixed_id("tok_student_", 20);
        let key: Box<str> = token.as_str().into();
        self.tokens
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                key,
                TokenSubject::Student {
                    session_id,
                    position_id,
                },
            );
        StudentToken::new(token)
    }

    #[must_use]
    pub fn lookup(&self, token: &str) -> Option<TokenSubject> {
        self.tokens
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(token)
            .cloned()
    }
}

/// Bearer token extractor. Returns `Unauthorized` when the header is missing or invalid.
pub struct BearerToken(pub String);

impl<S: Send + Sync> FromRequestParts<S> for BearerToken {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let auth = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or(AppError::Unauthorized)?;
        let token = auth.strip_prefix("Bearer ").ok_or(AppError::Unauthorized)?;
        Ok(Self(token.to_owned()))
    }
}
