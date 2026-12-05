//! Unified API error type and HTTP response conversion.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Unauthorized")]
    Unauthorized,

    #[error("Forbidden")]
    Forbidden,

    #[error("Not found")]
    NotFound,

    #[error("{0}")]
    BadRequest(String),

    #[error("Conflict: {0}")]
    Conflict(String),

    #[error("Database error: {0}")]
    Db(#[from] sqlx::Error),

    #[error("External service error: {0}")]
    External(String),

    #[error("{0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Other(String),
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::BadRequest(msg.into())
    }
}

impl From<zef_media::MediaError> for ApiError {
    fn from(e: zef_media::MediaError) -> Self {
        match e {
            // Same shape as the local pipeline's own cancel error, so the
            // job runner treats local and remote cancellations alike.
            zef_media::MediaError::Cancelled => Self::bad_request("Task cancelled"),
            zef_media::MediaError::External(m) => Self::External(m),
            zef_media::MediaError::Io(io) => Self::Io(io),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message) = match &self {
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, self.to_string()),
            Self::Forbidden => (StatusCode::FORBIDDEN, self.to_string()),
            Self::NotFound => (StatusCode::NOT_FOUND, self.to_string()),
            Self::BadRequest(m) => (StatusCode::BAD_REQUEST, m.clone()),
            Self::Conflict(m) => (StatusCode::CONFLICT, m.clone()),
            Self::External(m) => (StatusCode::BAD_GATEWAY, m.clone()),
            Self::Io(_) | Self::Other(_) => {
                (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error".into())
            }
            Self::Db(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error".into()),
        };
        tracing::error!("api error: {self}");
        (status, Json(json!({ "error": message }))).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
