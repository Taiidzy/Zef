//! Admin routes for the separate transcoder service: live status, active
//! sessions and explicit stop controls.

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/status", axum::routing::get(status))
        .route("/sessions/{job_id}/stop", axum::routing::post(stop_session))
        .route("/sessions/stop", axum::routing::post(stop_all))
}

async fn status(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
) -> ApiResult<Json<serde_json::Value>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    Ok(Json(state.transcoder.status_json().await))
}

async fn stop_session(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(job_id): Path<String>,
) -> ApiResult<StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    state.transcoder.stop_job(&job_id).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn stop_all(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
) -> ApiResult<StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    state.transcoder.stop_all().await;
    Ok(StatusCode::NO_CONTENT)
}
