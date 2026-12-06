//! Download routes: list, add, control, and import completed torrents.

use crate::error::{ApiError, ApiResult};
use crate::models::download::{AddMagnetRequest, DeleteDownloadRequest, Download, DownloadView};
use crate::services::media::importer::{self, ForceKind};
use crate::state::AppState;
use axum::body::Bytes;
use axum::extract::{Multipart, Path, Query, State};
use axum::Json;
use serde::Deserialize;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/", axum::routing::get(list).post(add_magnet))
        .route("/file", axum::routing::post(add_file))
        .route("/jobs", axum::routing::get(jobs_list))
        .route("/jobs/{id}", axum::routing::get(job_status))
        .route("/{hash}/files", axum::routing::get(torrent_files))
        .route("/{hash}/files/priority", axum::routing::post(set_file_priority))
        .route("/{hash}/pause", axum::routing::post(pause))
        .route("/{hash}/resume", axum::routing::post(resume))
        .route("/{hash}/preview", axum::routing::get(preview_import))
        .route("/{hash}/import", axum::routing::post(import_one))
        .route("/{hash}/cleanup", axum::routing::post(cleanup_one))
        .route("/{hash}", axum::routing::delete(delete_one))
        .route("/sync", axum::routing::post(sync_now))
}

async fn list(
    State(state): State<Arc<AppState>>,
) -> ApiResult<Json<Vec<DownloadView>>> {
    // qBittorrent may be offline: still return the local download records.
    if let Err(e) = sync_downloads(&state).await {
        tracing::debug!("downloads sync skipped: {e}");
    }
    let rows: Vec<Download> = sqlx::query_as("SELECT * FROM downloads ORDER BY added_at DESC LIMIT 200")
        .fetch_all(&state.pool)
        .await?;
    Ok(Json(rows.iter().map(DownloadView::from_download).collect()))
}

#[derive(Debug, Deserialize)]
struct AddMagnetQuery {
    category: Option<String>,
}

async fn add_magnet(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Query(q): Query<AddMagnetQuery>,
    Json(req): Json<AddMagnetRequest>,
) -> ApiResult<axum::http::StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    if req.urls.is_empty() {
        return Err(ApiError::bad_request("No URLs provided"));
    }
    state.qb.add_magnets(&req.urls, q.category.as_deref().or(req.category.as_deref())).await?;
    Ok(axum::http::StatusCode::ACCEPTED)
}

async fn add_file(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    mut mp: Multipart,
) -> ApiResult<axum::http::StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    let mut uploaded: Option<(String, Bytes)> = None;
    while let Some(field) = mp.next_field().await.map_err(|e| ApiError::bad_request(e.to_string()))? {
        if field.name() == Some("file") {
            let name = field.file_name().unwrap_or("torrent.torrent").to_string();
            let data = field.bytes().await.map_err(|e| ApiError::bad_request(e.to_string()))?;
            uploaded = Some((name, data));
        }
    }
    let Some((name, data)) = uploaded else {
        return Err(ApiError::bad_request("No file uploaded"));
    };
    state.qb.add_torrent_file(data.to_vec(), &name, None).await?;
    Ok(axum::http::StatusCode::ACCEPTED)
}

async fn pause(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(hash): Path<String>,
) -> ApiResult<axum::http::StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    state.qb.pause(&[hash]).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

async fn resume(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(hash): Path<String>,
) -> ApiResult<axum::http::StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    state.qb.resume(&[hash]).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// List files of a torrent for selective download.
async fn torrent_files(
    State(state): State<Arc<AppState>>,
    Path(hash): Path<String>,
) -> ApiResult<Json<Vec<crate::services::torrent::TorrentFile>>> {
    let files = state.qb.files(&hash).await?;
    Ok(Json(files))
}

#[derive(Debug, Deserialize)]
struct FilePriorityPayload {
    ids: Vec<i64>,
    priority: i64,
}

/// Set download priority for selected files (0 = skip, 1 = normal, …).
async fn set_file_priority(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(hash): Path<String>,
    Json(req): Json<FilePriorityPayload>,
) -> ApiResult<axum::http::StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    if req.ids.is_empty() {
        return Err(ApiError::bad_request("No file ids provided"));
    }
    if !matches!(req.priority, 0 | 1 | 6 | 7) {
        return Err(ApiError::bad_request("Unsupported file priority"));
    }
    state.qb.set_file_priority(&hash, &req.ids, req.priority).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

async fn delete_one(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(hash): Path<String>,
    Query(q): Query<DeleteDownloadRequest>,
) -> ApiResult<axum::http::StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    // Zef only ever removes what it added itself. A torrent added by hand in
    // the qBittorrent UI (an ISO, a seedbox sync, …) must be untouchable
    // through Zef in *any* deletion scenario — and an unknown hash fails
    // closed rather than reaching qBittorrent.
    let zef_added: Option<i64> = sqlx::query_scalar("SELECT zef_added FROM downloads WHERE hash = ?1")
        .bind(&hash)
        .fetch_optional(&state.pool)
        .await?;
    match zef_added {
        Some(1) => {}
        Some(_) => {
            return Err(ApiError::bad_request(
                "This torrent was not added through Zef and cannot be deleted here",
            ));
        }
        None => return Err(ApiError::NotFound),
    }
    state.qb.delete(&[hash], q.delete_files.unwrap_or(false)).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct ImportPayload {
    kind: Option<String>,
    title: Option<String>,
    description: Option<String>,
}

async fn import_one(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(hash): Path<String>,
    Json(req): Json<ImportPayload>,
) -> ApiResult<(axum::http::StatusCode, Json<serde_json::Value>)> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    let force = match req.kind.as_deref() {
        Some("film") => Some(ForceKind::Film),
        Some("series") => Some(ForceKind::Series),
        _ => None,
    };

    // Start the import in the background and return immediately; the UI polls
    // the job status for progress.
    let job_id = crate::services::import_jobs::start_import(
        &state,
        &hash,
        force,
        req.title.clone(),
        req.description.clone(),
        Some(auth.user.id),
    )
    .await?;

    Ok((
        axum::http::StatusCode::ACCEPTED,
        Json(serde_json::json!({ "job_id": job_id, "status": "running" })),
    ))
}

async fn job_status(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<crate::services::import_jobs::ImportJobView>> {
    Ok(Json(crate::services::import_jobs::get_job(&state.pool, id).await?))
}

async fn jobs_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<JobsQuery>,
) -> ApiResult<Json<Vec<crate::services::import_jobs::ImportJobView>>> {
    Ok(Json(if q.all.unwrap_or(false) { crate::services::import_jobs::list_jobs(&state.pool).await? } else { crate::services::import_jobs::active_jobs(&state.pool).await? }))
}
#[derive(Deserialize)] struct JobsQuery { all: Option<bool> }

/// Manual "delete now": removes the torrent and its files from qBittorrent
/// right away (guards: added by Zef and successfully imported).
async fn cleanup_one(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(hash): Path<String>,
) -> ApiResult<axum::http::StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    let dl: Option<Download> = sqlx::query_as("SELECT * FROM downloads WHERE hash = ?1")
        .bind(&hash)
        .fetch_optional(&state.pool)
        .await?;
    let Some(dl) = dl else { return Err(ApiError::NotFound) };
    crate::services::cleanup::cleanup_now(&state, &dl).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

async fn preview_import(
    State(state): State<Arc<AppState>>,
    Path(hash): Path<String>,
) -> ApiResult<Json<importer::ImportPreview>> {
    let id: Option<i64> = sqlx::query_scalar("SELECT id FROM downloads WHERE hash = ?1")
        .bind(&hash)
        .fetch_optional(&state.pool)
        .await?;
    let Some(id) = id else { return Err(ApiError::NotFound) };
    Ok(Json(importer::preview_download(&state.pool, &state.data_dir, id).await?))
}

async fn sync_now(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
) -> ApiResult<axum::http::StatusCode> {
    if !auth.user.is_admin() {
        return Err(crate::error::ApiError::Forbidden);
    }
    sync_downloads(&state).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// Pull live torrent state from qBittorrent into the DB.
pub async fn sync_downloads(state: &Arc<AppState>) -> ApiResult<()> {
    let torrents = match state.qb.torrents().await {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!("qb sync failed: {e}");
            return Err(e);
        }
    };

    for t in torrents {
        upsert_torrent(state, &t).await?;
    }

    // Never import automatically: filename heuristics are only a suggestion
    // and qBittorrent must retain its source files for seeding. The UI exposes
    // an explicit import action once the user has reviewed the download.

    Ok(())
}

async fn upsert_torrent(state: &Arc<AppState>, t: &crate::services::torrent::TorrentInfo) -> ApiResult<()> {
    let now = crate::utils::now_rfc3339();
    let existing: Option<i64> = sqlx::query_scalar("SELECT id FROM downloads WHERE hash = ?1")
        .bind(&t.hash)
        .fetch_optional(&state.pool)
        .await?;

    let progress = (t.progress * 100.0).min(100.0);
    let added_by_zef: i64 = i64::from(t.tags.iter().any(|tag| tag == crate::services::torrent::ZEF_TAG));
    if let Some(id) = existing {
        sqlx::query(
            "UPDATE downloads SET name=?1, save_path=?2, content_path=?3, status=?4, progress=?5,
             downloaded_size=?6, total_size=?7, download_speed=?8, upload_speed=?9, ratio=?10, category=?11, eta_seconds=?12, seeds=?13, leeches=?14, updated_at=?15,
             zef_added = CASE WHEN ?17 != 0 THEN 1 ELSE zef_added END,
             cleanup_after = CASE WHEN cleanup_state = 'deleted' THEN NULL ELSE cleanup_after END,
             cleanup_state = CASE WHEN cleanup_state = 'deleted' THEN NULL ELSE cleanup_state END
             WHERE id=?16",
        )
        .bind(&t.name)
        .bind(&t.save_path)
        .bind(&t.content_path)
        .bind(&t.state)
        .bind(progress)
        .bind(t.downloaded)
        .bind(t.size)
        .bind(t.dlspeed)
        .bind(t.upspeed)
        .bind(t.ratio)
        .bind(if t.category.is_empty() { String::new() } else { t.category.clone() })
        .bind(t.eta)
        .bind(t.num_seeds)
        .bind(t.num_leechs)
        .bind(&now)
        .bind(id)
        .bind(added_by_zef)
        .execute(&state.pool)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO downloads (hash, name, save_path, content_path, status, progress, downloaded_size, total_size, download_speed, upload_speed, ratio, category, eta_seconds, seeds, leeches, zef_added, added_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?17)",
        )
        .bind(&t.hash)
        .bind(&t.name)
        .bind(&t.save_path)
        .bind(&t.content_path)
        .bind(&t.state)
        .bind(progress)
        .bind(t.downloaded)
        .bind(t.size)
        .bind(t.dlspeed)
        .bind(t.upspeed)
        .bind(t.ratio)
        .bind(if t.category.is_empty() { String::new() } else { t.category.clone() })
        .bind(t.eta)
        .bind(t.num_seeds)
        .bind(t.num_leechs)
        .bind(added_by_zef)
        .bind(&now)
        .execute(&state.pool)
        .await?;
    }
    Ok(())
}
