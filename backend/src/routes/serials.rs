//! Series routes: list, view, update metadata, poster upload, delete.

use crate::error::{ApiError, ApiResult};
use crate::models::series::{Episode, EpisodeView, SeriesDetail, SeriesList};
use crate::services::{media, posters, storage};
use crate::state::AppState;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Multipart, Path, State};
use serde::Deserialize;
use std::sync::Arc;
use uuid::Uuid;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/", axum::routing::get(list))
        .route(
            "/{id}",
            axum::routing::get(get_one)
                .patch(update_one)
                .delete(delete_one),
        )
        .route("/{id}/poster", axum::routing::post(upload_poster))
        .route("/{id}/backdrop", axum::routing::post(upload_backdrop))
        .route(
            "/{id}/episodes/{episode_id}/poster",
            axum::routing::post(regenerate_episode_poster),
        )
        .route(
            "/{id}/posters",
            axum::routing::post(regenerate_series_posters),
        )
        .route(
            "/{id}/posters/status",
            axum::routing::get(series_posters_status),
        )
}

/// Progress of the background poster batch for one series. Admin-only,
/// matching the endpoint that starts it.
async fn series_posters_status(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<crate::services::poster_batch::PosterBatch>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    Ok(Json(state.poster_batches.get(&id)))
}

async fn list(State(state): State<Arc<AppState>>) -> ApiResult<Json<Vec<SeriesList>>> {
    Ok(Json(media::list_series(&state.pool).await?))
}

async fn get_one(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<SeriesDetail>> {
    let detail = media::get_series_detail(&state.pool, &id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(detail))
}

#[derive(Debug, Deserialize)]
struct UpdateSeriesPayload {
    title: Option<String>,
    description: Option<String>,
    year: Option<i64>,
}

async fn update_one(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateSeriesPayload>,
) -> ApiResult<Json<SeriesDetail>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    let series = media::get_series_row(&state.pool, &id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let title = req
        .title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(series.title);
    let description = req.description.or(series.description);
    let year = req.year.or(series.year);

    sqlx::query("UPDATE series SET title=?1, description=?2, year=?3 WHERE id=?4")
        .bind(&title)
        .bind(&description)
        .bind(year)
        .bind(&id)
        .execute(&state.pool)
        .await?;

    let updated = media::get_series_detail(&state.pool, &id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(updated))
}

fn poster_extension(ctype: Option<&str>) -> &'static str {
    match ctype.unwrap_or("") {
        "image/png" => "png",
        "image/webp" => "webp",
        _ => "jpg",
    }
}

/// Saves an uploaded image and returns its relative storage filename.
async fn save_image(state: &AppState, data: Bytes, ctype: String) -> ApiResult<String> {
    let ext = poster_extension(Some(&ctype));
    let rel = format!("{}.{ext}", Uuid::new_v4());
    let posters_dir = state.data_dir.join("posters");
    tokio::fs::create_dir_all(&posters_dir)
        .await
        .map_err(ApiError::Io)?;
    tokio::fs::write(posters_dir.join(&rel), &data)
        .await
        .map_err(ApiError::Io)?;
    Ok(rel)
}

async fn upload_poster(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    mut mp: Multipart,
) -> ApiResult<Json<SeriesDetail>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    media::get_series_row(&state.pool, &id)
        .await?
        .ok_or(ApiError::NotFound)?;

    let mut uploaded: Option<(Bytes, String)> = None;
    while let Some(field) = mp
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        if field.name() == Some("poster") {
            let ctype = field.content_type().map(|s| s.to_string());
            let data = field
                .bytes()
                .await
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
            if data.is_empty() {
                return Err(ApiError::bad_request("Empty poster file"));
            }
            uploaded = Some((data, ctype.unwrap_or_default()));
        }
    }
    let Some((data, ctype)) = uploaded else {
        return Err(ApiError::bad_request("Missing poster file"));
    };

    // Persist the new poster first and drop the old blob only afterwards
    // (see the film poster handler): a failed write must not lose the old file.
    let rel = save_image(&state, data, ctype).await?;
    let old = media::get_series_row(&state.pool, &id).await?.and_then(|s| s.poster_path);
    if let Err(e) = sqlx::query("UPDATE series SET poster_path=?1 WHERE id=?2")
        .bind(&rel)
        .bind(&id)
        .execute(&state.pool)
        .await
    {
        posters::remove_poster(&state.data_dir.join("posters"), &rel).await;
        return Err(e.into());
    }
    if let Some(old) = old.filter(|o| *o != rel) {
        posters::remove_poster(&state.data_dir.join("posters"), &old).await;
    }

    let updated = media::get_series_detail(&state.pool, &id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(updated))
}

async fn upload_backdrop(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    mut mp: Multipart,
) -> ApiResult<Json<SeriesDetail>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    media::get_series_row(&state.pool, &id)
        .await?
        .ok_or(ApiError::NotFound)?;

    let mut uploaded: Option<(Bytes, String)> = None;
    while let Some(field) = mp
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        if field.name() == Some("backdrop") {
            let ctype = field.content_type().map(|s| s.to_string());
            let data = field
                .bytes()
                .await
                .map_err(|e| ApiError::bad_request(e.to_string()))?;
            if data.is_empty() {
                return Err(ApiError::bad_request("Empty backdrop file"));
            }
            uploaded = Some((data, ctype.unwrap_or_default()));
        }
    }
    let Some((data, ctype)) = uploaded else {
        return Err(ApiError::bad_request("Missing backdrop file"));
    };

    // Persist first, drop the old blob afterwards (see the poster handler).
    let rel = save_image(&state, data, ctype).await?;
    let old = media::get_series_row(&state.pool, &id).await?.and_then(|s| s.backdrop_path);
    if let Err(e) = sqlx::query("UPDATE series SET backdrop_path=?1 WHERE id=?2")
        .bind(&rel)
        .bind(&id)
        .execute(&state.pool)
        .await
    {
        posters::remove_poster(&state.data_dir.join("posters"), &rel).await;
        return Err(e.into());
    }
    if let Some(old) = old.filter(|o| *o != rel) {
        posters::remove_poster(&state.data_dir.join("posters"), &old).await;
    }

    let updated = media::get_series_detail(&state.pool, &id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(updated))
}

/// Load an episode only when it really belongs to `series_id`, so the
/// regeneration endpoint cannot be used to touch another series.
async fn episode_of_series(
    state: &AppState,
    series_id: &str,
    episode_id: &str,
) -> ApiResult<Episode> {
    sqlx::query_as::<_, Episode>(
        "SELECT e.* FROM episodes e JOIN seasons s ON s.id = e.season_id
         WHERE e.id = ?1 AND s.series_id = ?2",
    )
    .bind(episode_id)
    .bind(series_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or(ApiError::NotFound)
}

/// Regenerate one poster with a fresh filename (cache-busting) and remove the
/// previous file. This is the only path that runs FFmpeg on demand; normal
/// page loads never do.
async fn regenerate_episode(
    state: &AppState,
    series_id: &str,
    episode_id: &str,
) -> ApiResult<Episode> {
    let mut episode = episode_of_series(state, series_id, episode_id).await?;
    let video = storage::owned_path(&state.data_dir, &episode.file_path)
        .filter(|p| p.is_file())
        .ok_or(ApiError::NotFound)?;
    let posters_dir = state.data_dir.join("posters");
    let filename = format!("episode-{}", Uuid::new_v4());
    let rel = posters::generate_episode_poster(
        &state.config.ffmpeg_path,
        &video,
        &posters_dir,
        &filename,
        episode.duration_seconds.map(|d| d as f64),
    )
    .await?;
    if let Some(old) = &episode.poster_path {
        posters::remove_poster(&posters_dir, old).await;
    }
    sqlx::query("UPDATE episodes SET poster_path = ?1 WHERE id = ?2")
        .bind(&rel)
        .bind(episode_id)
        .execute(&state.pool)
        .await?;
    episode.poster_path = Some(rel);
    Ok(episode)
}

async fn regenerate_episode_poster(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path((id, episode_id)): Path<(String, String)>,
) -> ApiResult<Json<EpisodeView>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    media::get_series_row(&state.pool, &id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let episode = regenerate_episode(&state, &id, &episode_id).await?;
    Ok(Json(EpisodeView::from_episode(
        &episode,
        media::POSTER_BASE,
    )))
}

#[derive(Debug, serde::Deserialize, Default)]
struct RegeneratePosters {
    /// Regenerate even episodes that already have a poster.
    #[serde(default)]
    force: bool,
}

async fn regenerate_series_posters(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    Json(req): Json<RegeneratePosters>,
) -> ApiResult<(axum::http::StatusCode, Json<serde_json::Value>)> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    media::get_series_row(&state.pool, &id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let episodes: Vec<Episode> = sqlx::query_as(
        "SELECT e.* FROM episodes e JOIN seasons s ON s.id = e.season_id
         WHERE s.series_id = ?1 ORDER BY s.number, e.number",
    )
    .bind(&id)
    .fetch_all(&state.pool)
    .await?;

    // Split into "to do" and "already has a poster" up front so the spawned
    // task knows its total and the response is meaningful immediately.
    let mut todo: Vec<Episode> = Vec::new();
    let mut skipped = 0usize;
    for episode in episodes {
        let has_file = episode
            .poster_path
            .as_ref()
            .map(|p| state.data_dir.join("posters").join(p).is_file())
            .unwrap_or(false);
        if !req.force && has_file {
            skipped += 1;
        } else {
            todo.push(episode);
        }
    }

    // One FFmpeg run per episode: a big show would hold this request open
    // for minutes and time out at the reverse proxy. Run it in the
    // background and let the client poll `GET .../posters/status`.
    let Some(token) = state.poster_batches.begin(&id, todo.len(), skipped) else {
        // Another batch for this series is already running: report it so
        // the client polls the existing one instead of starting a second.
        return Ok((
            axum::http::StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "started": false,
                "already_running": true,
                "status": state.poster_batches.get(&id),
            })),
        ));
    };
    let task_state = state.clone();
    let series_id = id.clone();
    tokio::spawn(async move {
        for episode in todo {
            let failure = match regenerate_episode(&task_state, &series_id, &episode.id).await {
                Ok(_) => None,
                Err(e) => Some(format!("{}: {e}", episode.id)),
            };
            task_state.poster_batches.record(&series_id, token, failure);
        }
        task_state.poster_batches.finish(&series_id, token);
    });
    Ok((
        axum::http::StatusCode::ACCEPTED,
        Json(serde_json::json!({
            "started": true,
            "status": state.poster_batches.get(&id),
        })),
    ))
}

async fn delete_one(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
) -> ApiResult<axum::http::StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    let series = media::get_series_row(&state.pool, &id)
        .await?
        .ok_or(ApiError::NotFound)?;
    // Poster/backdrop blobs live in `data/posters/` while the row stores
    // only the bare filename (see the film delete handler).
    if let Some(poster) = &series.poster_path {
        posters::remove_poster(&state.data_dir.join("posters"), poster).await;
    }
    if let Some(backdrop) = &series.backdrop_path {
        posters::remove_poster(&state.data_dir.join("posters"), backdrop).await;
    }

    // Generated episode posters and HLS packages are not FK-bound to the
    // series row; remove them explicitly so deleting a show frees its cache.
    let episodes: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT e.id, e.poster_path FROM episodes e
         JOIN seasons s ON s.id = e.season_id WHERE s.series_id = ?1",
    )
    .bind(&id)
    .fetch_all(&state.pool)
    .await?;

    // The retained originals are Zef's own imported files: deleting the show
    // must free them instead of leaking them on disk (a shared multi-episode
    // source is removed once, escaping paths are refused).
    media::remove_series_sources(&state.pool, &state.data_dir, &id).await?;

    // Live conversions of these episodes write back into their HLS package:
    // cancel them before the folders and job rows disappear below, or the
    // worker recreates the package as an orphan.
    let episode_ids: Vec<String> = episodes.iter().map(|(eid, _)| eid.clone()).collect();
    crate::services::variants::cancel_active_variants(&state, "episode", &episode_ids).await;

    let hls_paths: Vec<String> = sqlx::query_scalar(
        "SELECT pm.hls_path FROM prepared_media pm
         JOIN episodes e ON e.id = pm.media_id
         JOIN seasons s ON s.id = e.season_id
         WHERE pm.media_type = 'episode' AND s.series_id = ?1",
    )
    .bind(&id)
    .fetch_all(&state.pool)
    .await?;
    let posters_dir = state.data_dir.join("posters");
    for (_, poster) in &episodes {
        if let Some(poster) = poster {
            posters::remove_poster(&posters_dir, poster).await;
        }
    }
    for hls in &hls_paths {
        storage::remove_owned_dir(&state.data_dir, hls).await;
    }
    sqlx::query(
        "DELETE FROM prepared_media WHERE media_type = 'episode' AND media_id IN
         (SELECT e.id FROM episodes e JOIN seasons s ON s.id = e.season_id WHERE s.series_id = ?1)",
    )
    .bind(&id)
    .execute(&state.pool)
    .await?;
    sqlx::query(
        "DELETE FROM prepared_variants WHERE media_type = 'episode' AND media_id IN
         (SELECT e.id FROM episodes e JOIN seasons s ON s.id = e.season_id WHERE s.series_id = ?1)",
    )
    .bind(&id)
    .execute(&state.pool)
    .await?;
    sqlx::query(
        "DELETE FROM variant_jobs WHERE media_type = 'episode' AND media_id IN
         (SELECT e.id FROM episodes e JOIN seasons s ON s.id = e.season_id WHERE s.series_id = ?1)",
    )
    .bind(&id)
    .execute(&state.pool)
    .await?;

    media::delete_series(&state.pool, &id).await?;

    // The show's own folder holds only empty season directories by now
    // (sources, HLS and posters were all removed above): drop the whole
    // tree so deleted shows do not accumulate. `remove_owned_dir` refuses
    // paths outside the data directory.
    storage::remove_owned_dir(&state.data_dir, &format!("serials/{id}")).await;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
