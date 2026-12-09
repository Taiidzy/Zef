//! System status routes.

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/status", axum::routing::get(status))
        .route("/cleanup", axum::routing::post(cleanup))
}

async fn status(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
) -> ApiResult<Json<serde_json::Value>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }

    let qb_status = match state.qb.check_health().await {
        Ok(v) => json!({ "reachable": true, "version": v }),
        Err(e) => json!({ "reachable": false, "error": e.to_string() }),
    };

    let ffmpeg_ok = check_binary(&state.config.ffmpeg_path).await;
    let ffprobe_ok = check_binary(&state.config.ffprobe_path).await;

    let films: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM films")
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    let series: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM series")
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    let episodes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM episodes")
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);

    let data_exists = state.data_dir.exists();

    Ok(Json(json!({
        "qbittorrent": qb_status,
        "ffmpeg_available": ffmpeg_ok,
        "ffprobe_available": ffprobe_ok,
        "data_dir": state.data_dir.display().to_string(),
        "data_dir_exists": data_exists,
        "counts": {
            "films": films,
            "series": series,
            "episodes": episodes,
            "users": users,
        }
    })))
}

async fn check_binary(program: &str) -> bool {
    // `GET /system/status` must answer even if the binary wedges: without
    // a timeout the whole status page would hang with it.
    let mut command = tokio::process::Command::new(program);
    command
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    tokio::time::timeout(std::time::Duration::from_secs(10), command.status())
        .await
        .ok()
        .and_then(Result::ok)
        .map(|s| s.success())
        .unwrap_or(false)
}

#[derive(Debug, Deserialize)]
struct CleanupPayload {
    /// `full` — everything except users; `partial` — also keep downloads.
    scope: String,
}

async fn cleanup(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Json(req): Json<CleanupPayload>,
) -> ApiResult<Json<serde_json::Value>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    let keep_downloads = match req.scope.as_str() {
        "partial" => true,
        "full" => false,
        other => {
            return Err(ApiError::bad_request(format!(
                "Unknown cleanup scope: {other} (expected 'full' or 'partial')"
            )));
        }
    };
    // Stop live workers first: a running import/variant would otherwise keep
    // writing into the storage being wiped and repopulate the library with
    // half-deleted files.
    crate::services::import_jobs::cancel_all_active(&state).await;
    let res = crate::services::storage::cleanup(&state.pool, &state.data_dir, keep_downloads).await?;
    Ok(Json(res))
}
