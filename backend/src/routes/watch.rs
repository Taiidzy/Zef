//! Watch progress routes: save/load progress, continue-watching feed, next episode.

use crate::error::{ApiError, ApiResult};
use crate::models::watch::{SaveProgressRequest, WatchProgress, WatchProgressView};
use crate::services::media;
use crate::state::AppState;
use axum::Json;
use axum::extract::{Path, State};
use serde::Serialize;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/continue", axum::routing::get(continue_watching))
        .route("/progress", axum::routing::post(save_progress))
        .route(
            "/progress/{media_type}/{media_id}",
            axum::routing::get(get_progress),
        )
        .route("/{episode_id}/next", axum::routing::get(next_episode))
}

#[derive(Debug, Serialize)]
pub struct ContinueItem {
    pub media_type: String,
    pub media_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub poster_url: Option<String>,
    pub position_seconds: f64,
    pub duration_seconds: Option<f64>,
    pub last_watched_at: String,
}

async fn continue_watching(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
) -> ApiResult<Json<Vec<ContinueItem>>> {
    let rows: Vec<(String, String, f64, Option<f64>, i64, String)> = sqlx::query_as(
        "SELECT media_type, media_id, position_seconds, duration_seconds, completed, last_watched_at
         FROM watch_progress WHERE user_id = ?1 AND completed = 0
         ORDER BY last_watched_at DESC LIMIT 30",
    )
    .bind(auth.user.id)
    .fetch_all(&state.pool)
    .await?;

    let mut items = Vec::new();
    for (mtype, mid, pos, dur, _completed, last) in rows {
        let (title, subtitle, poster) = match mtype.as_str() {
            "film" => {
                if let Some(f) = media::get_film(&state.pool, &mid).await? {
                    (f.title, Some("Фильм".to_string()), f.poster_url)
                } else {
                    continue;
                }
            }
            "episode" => {
                if let Some((e, season, series)) =
                    media::get_episode_season_series(&state.pool, &mid).await?
                {
                    (
                        format!("{} — S{:02}E{:02}", series.title, season.number, e.number),
                        Some(series.title.clone()),
                        media::poster_url(&series.poster_path),
                    )
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        items.push(ContinueItem {
            media_type: mtype,
            media_id: mid,
            title,
            subtitle,
            poster_url: poster,
            position_seconds: pos,
            duration_seconds: dur,
            last_watched_at: last,
        });
    }

    Ok(Json(items))
}

async fn save_progress(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Json(req): Json<SaveProgressRequest>,
) -> ApiResult<Json<WatchProgressView>> {
    if req.media_type != "film" && req.media_type != "episode" {
        return Err(ApiError::bad_request("Invalid media type"));
    }
    if req.position_seconds < 0.0 {
        return Err(ApiError::bad_request("Invalid position"));
    }

    let completed = req
        .duration_seconds
        .map(|d| d > 0.0 && req.position_seconds >= d * 0.93)
        .unwrap_or(false) as i64;

    let now = crate::utils::now_rfc3339();

    sqlx::query(
        "INSERT INTO watch_progress (user_id, media_type, media_id, position_seconds, duration_seconds, completed, last_watched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(user_id, media_type, media_id) DO UPDATE SET
            position_seconds = excluded.position_seconds,
            duration_seconds = excluded.duration_seconds,
            completed = excluded.completed,
            last_watched_at = excluded.last_watched_at",
    )
    .bind(auth.user.id)
    .bind(&req.media_type)
    .bind(&req.media_id)
    .bind(req.position_seconds)
    .bind(req.duration_seconds)
    .bind(completed)
    .bind(&now)
    .execute(&state.pool)
    .await?;

    let row: WatchProgress = sqlx::query_as(
        "SELECT * FROM watch_progress WHERE user_id = ?1 AND media_type = ?2 AND media_id = ?3",
    )
    .bind(auth.user.id)
    .bind(&req.media_type)
    .bind(&req.media_id)
    .fetch_one(&state.pool)
    .await?;

    Ok(Json(WatchProgressView::from_row(&row)))
}

async fn get_progress(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path((media_type, media_id)): Path<(String, String)>,
) -> ApiResult<Json<Option<WatchProgressView>>> {
    let row: Option<WatchProgress> = sqlx::query_as(
        "SELECT * FROM watch_progress WHERE user_id = ?1 AND media_type = ?2 AND media_id = ?3",
    )
    .bind(auth.user.id)
    .bind(media_type)
    .bind(media_id)
    .fetch_optional(&state.pool)
    .await?;

    let view = row.as_ref().map(WatchProgressView::from_row);
    Ok(Json(view))
}

async fn next_episode(
    State(state): State<Arc<AppState>>,
    Path(episode_id): Path<String>,
) -> ApiResult<Json<Option<crate::models::series::EpisodeView>>> {
    let Some((episode, season, _series)) =
        media::get_episode_season_series(&state.pool, &episode_id).await?
    else {
        return Ok(Json(None));
    };

    // Look for next episode in the same series.
    let next_in_same: Option<crate::models::series::Episode> = sqlx::query_as(
        "SELECT e.* FROM episodes e JOIN seasons s ON e.season_id = s.id
         WHERE s.series_id = ?1 AND s.number = ?2 AND e.number > ?3 ORDER BY e.number LIMIT 1",
    )
    .bind(&season.series_id)
    .bind(season.number)
    .bind(episode.number)
    .fetch_optional(&state.pool)
    .await?;

    if let Some(ep) = next_in_same {
        return Ok(Json(Some(
            crate::models::series::EpisodeView::from_episode(&ep, media::POSTER_BASE),
        )));
    }

    // Next season first episode.
    let next_season_first: Option<crate::models::series::Episode> = sqlx::query_as(
        "SELECT e.* FROM episodes e JOIN seasons s ON e.season_id = s.id
         WHERE s.series_id = ?1 AND s.number > ?2 ORDER BY s.number, e.number LIMIT 1",
    )
    .bind(&season.series_id)
    .bind(season.number)
    .fetch_optional(&state.pool)
    .await?;

    Ok(Json(next_season_first.as_ref().map(|ep| {
        crate::models::series::EpisodeView::from_episode(ep, media::POSTER_BASE)
    })))
}
