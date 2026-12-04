//! Durable task snapshots plus authenticated server-sent notifications.
//!
//! SSE deliberately carries a job id, not a speculative progress payload: the
//! client fetches the committed row and can therefore recover from reconnects,
//! a full broadcast buffer, or an older server that has no retained event log.

use crate::error::ApiResult;
use crate::services::import_jobs::{self, ImportJobView, TaskKind};
use crate::state::AppState;
use axum::{extract::{Path, State}, http::StatusCode, response::sse::{Event, KeepAlive, Sse}, Json};
use futures::{stream, StreamExt};
use std::{convert::Infallible, sync::Arc, time::Duration};

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/", axum::routing::get(list))
        .route("/events", axum::routing::get(events))
        .route("/{id}/pause", axum::routing::post(pause))
        .route("/{id}/resume", axum::routing::post(resume))
        .route("/{id}/cancel", axum::routing::post(cancel))
}

async fn transition(state: &AppState, id: i64, from: &[&str], to: &str) -> ApiResult<()> {
    let current: Option<String> = sqlx::query_scalar("SELECT status FROM import_jobs WHERE id=?1").bind(id).fetch_optional(&state.pool).await?;
    let Some(current) = current else { return Err(crate::error::ApiError::NotFound) };
    if !from.contains(&current.as_str()) { return Err(crate::error::ApiError::bad_request("Invalid task state transition")); }
    // Compare-and-set makes duplicate control requests and races benign.
    if sqlx::query("UPDATE import_jobs SET status=?1, phase=?1, updated_at=datetime('now') WHERE id=?2 AND status=?3")
        .bind(to).bind(id).bind(&current).execute(&state.pool).await?.rows_affected() == 0 {
        return Err(crate::error::ApiError::Conflict("Task state changed; retry".into()));
    }
    import_jobs::emit(&state.pool, &state.task_events, id).await;
    Ok(())
}

async fn pause(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    if !auth.user.is_admin() { return Err(crate::error::ApiError::Forbidden); }
    let control = state.task_processes.get(TaskKind::Import, id).ok_or(crate::error::ApiError::NotFound)?;
    control.pause()?;
    transition(&state, id, &["queued", "running"], "paused").await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn resume(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    if !auth.user.is_admin() { return Err(crate::error::ApiError::Forbidden); }
    let control = state.task_processes.get(TaskKind::Import, id).ok_or(crate::error::ApiError::NotFound)?;
    control.resume()?;
    transition(&state, id, &["paused"], "running").await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn cancel(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    if !auth.user.is_admin() { return Err(crate::error::ApiError::Forbidden); }
    let control = state.task_processes.get(TaskKind::Import, id).ok_or(crate::error::ApiError::NotFound)?;
    control.cancel()?;
    transition(&state, id, &["queued", "running", "paused"], "cancelled").await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list(State(state): State<Arc<AppState>>) -> ApiResult<Json<Vec<ImportJobView>>> {
    Ok(Json(import_jobs::list_jobs(&state.pool).await?))
}

async fn events(State(state): State<Arc<AppState>>) -> Sse<impl futures::Stream<Item = Result<Event, Infallible>>> {
    let rx = state.task_events.subscribe();
    let initial = Event::default().event("ready").data("{}");
    let updates = stream::unfold(rx, |mut rx| async move {
        match rx.recv().await {
            Ok(id) => Some((Ok(Event::default().event("task").id(id.to_string()).data(id.to_string())), rx)),
            // A bounded sender may drop events for a disconnected/slow
            // client. `resync` tells it to fetch the complete snapshot.
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) =>
                Some((Ok(Event::default().event("resync").data("{}")), rx)),
            Err(tokio::sync::broadcast::error::RecvError::Closed) => None,
        }
    });
    Sse::new(stream::once(async { Ok(initial) }).chain(updates))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("heartbeat"))
}
