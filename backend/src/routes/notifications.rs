//! In-app notification history and live stream.
//!
//! Every handler is scoped to the session's user: rows are never readable or
//! mutable across accounts. The SSE stream carries the full payload so a
//! toast can render without a refetch, while the durable state lives in the
//! table (a reconnect refetches it).

use crate::error::ApiResult;
use crate::services::notifications::{self, NotificationView};
use crate::state::AppState;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::sse::{Event, KeepAlive, Sse},
    Json,
};
use futures::{stream, StreamExt};
use serde::Serialize;
use std::{convert::Infallible, sync::Arc, time::Duration};

const PAGE_SIZE: i64 = 50;

#[derive(Serialize)]
pub struct NotificationPage {
    items: Vec<NotificationView>,
    unread: i64,
}

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/", axum::routing::get(list))
        .route("/events", axum::routing::get(events))
        .route("/read-all", axum::routing::post(read_all))
        .route("/{id}/read", axum::routing::post(read_one))
}

async fn list(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
) -> ApiResult<Json<NotificationPage>> {
    let items = notifications::list(&state.pool, auth.user.id, PAGE_SIZE).await?;
    let unread = notifications::unread_count(&state.pool, auth.user.id).await?;
    Ok(Json(NotificationPage { items, unread }))
}

async fn read_one(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    // Already read or not the caller's row: the UI refetches either way, so
    // both cases answer the same way.
    let _ = notifications::mark_read(&state.pool, auth.user.id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn read_all(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
) -> ApiResult<Json<serde_json::Value>> {
    let count = notifications::mark_all_read(&state.pool, auth.user.id).await?;
    Ok(Json(serde_json::json!({ "marked": count })))
}

async fn events(
    State(state): State<Arc<AppState>>,
) -> Sse<impl futures::Stream<Item = Result<Event, Infallible>>> {
    let rx = state.notify.subscribe();
    let initial = Event::default().event("ready").data("{}");
    let updates = stream::unfold(rx, |mut rx| async move {
        match rx.recv().await {
            Ok(ev) => {
                let data = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".into());
                Some((Ok(Event::default().event("notification").data(data)), rx))
            }
            // A bounded sender may drop events for a slow client; the client
            // resyncs its history on `resync`.
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                Some((Ok(Event::default().event("resync").data("{}")), rx))
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => None,
        }
    });
    Sse::new(stream::once(async { Ok(initial) }).chain(updates))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("heartbeat"))
}
