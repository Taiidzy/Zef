//! Routes for lower-resolution variant conversion ("convert to smaller quality").
//!
//! Listing/create describe media renditions; job controls re-use the same
//! process-group signalling as import jobs.

use crate::error::{ApiError, ApiResult};
use crate::services::import_jobs::TaskKind;
use crate::services::variants;
use crate::state::AppState;
use axum::{extract::{Path, State}, http::StatusCode, Json};
use serde::Deserialize;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/{media_type}/{media_id}", axum::routing::get(list).post(create))
        .route("/series/{id}", axum::routing::post(create_series))
        .route("/jobs", axum::routing::get(jobs))
        .route("/jobs/{id}", axum::routing::get(job_status))
        .route("/jobs/{id}/pause", axum::routing::post(pause))
        .route("/jobs/{id}/resume", axum::routing::post(resume))
        .route("/jobs/{id}/cancel", axum::routing::post(cancel))
}

async fn list(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id)): Path<(String, String)>,
) -> ApiResult<Json<Vec<variants::VariantView>>> {
    Ok(Json(variants::list_variants(&state, &media_type, &media_id).await?))
}

#[derive(Deserialize)]
struct CreateVariant { height: u32 }

async fn create(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path((media_type, media_id)): Path<(String, String)>,
    Json(req): Json<CreateVariant>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    if !auth.user.is_admin() { return Err(ApiError::Forbidden); }
    let job_id = variants::start_conversion(&state, &media_type, &media_id, req.height).await?;
    Ok((StatusCode::ACCEPTED, Json(serde_json::json!({ "job_id": job_id }))))
}

async fn jobs(State(state): State<Arc<AppState>>) -> ApiResult<Json<Vec<variants::VariantJobView>>> {
    Ok(Json(variants::list_jobs(&state.pool).await?))
}

async fn create_series(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    Json(req): Json<CreateVariant>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    if !auth.user.is_admin() { return Err(ApiError::Forbidden); }
    let created = variants::start_series_conversion(&state, &id, req.height).await?;
    Ok((StatusCode::ACCEPTED, Json(serde_json::json!({ "created": created }))))
}

async fn job_status(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> ApiResult<Json<variants::VariantJobView>> {
    Ok(Json(variants::get_job(&state.pool, id).await?))
}

async fn transition(state: &AppState, id: i64, from: &[&str], to: &str) -> ApiResult<()> {
    let current: Option<String> = sqlx::query_scalar("SELECT status FROM variant_jobs WHERE id=?1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
    let Some(current) = current else { return Err(ApiError::NotFound) };
    if !from.contains(&current.as_str()) {
        return Err(ApiError::bad_request("Invalid task state transition"));
    }
    if sqlx::query("UPDATE variant_jobs SET status=?1, phase=?1, updated_at=datetime('now') WHERE id=?2 AND status=?3")
        .bind(to).bind(id).bind(&current).execute(&state.pool).await?.rows_affected() == 0
    {
        return Err(ApiError::Conflict("Task state changed; retry".into()));
    }
    Ok(())
}

async fn pause(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    if !auth.user.is_admin() { return Err(ApiError::Forbidden); }
    let control = state.task_processes.get(TaskKind::Variant, id).ok_or(ApiError::NotFound)?;
    control.pause()?;
    transition(&state, id, &["queued", "running"], "paused").await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn resume(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    if !auth.user.is_admin() { return Err(ApiError::Forbidden); }
    let control = state.task_processes.get(TaskKind::Variant, id).ok_or(ApiError::NotFound)?;
    control.resume()?;
    transition(&state, id, &["paused"], "running").await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn cancel(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    if !auth.user.is_admin() { return Err(ApiError::Forbidden); }
    let control = state.task_processes.get(TaskKind::Variant, id).ok_or(ApiError::NotFound)?;
    control.cancel()?;
    transition(&state, id, &["queued", "running", "paused"], "cancelled").await?;
    Ok(StatusCode::NO_CONTENT)
}
