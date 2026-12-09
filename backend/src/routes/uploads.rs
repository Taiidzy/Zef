//! Bounded, resumable browser media uploads. A chunk is the only request body
//! held in memory; completed files are fed into the existing torrent importer.

use crate::error::{ApiError, ApiResult};
use crate::services::media::importer::ForceKind;
use crate::state::AppState;
use axum::{body::Bytes, extract::{DefaultBodyLimit, Path, State}, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::{Path as FsPath, PathBuf}, sync::Arc};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

const CHUNK_SIZE: i64 = 8 * 1024 * 1024;
const MAX_FILE_SIZE: i64 = 200 * 1024 * 1024 * 1024;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/", axum::routing::post(create))
        .route("/{id}", axum::routing::get(status).delete(cancel))
        .route("/{id}/chunks/{index}", axum::routing::put(put_chunk))
        .route("/{id}/complete", axum::routing::post(complete))
        // The server never accepts a whole media file in a request. Keep a
        // strict per-chunk ceiling slightly above the advertised chunk size.
        .layer(DefaultBodyLimit::max((CHUNK_SIZE + 1024) as usize))
}

#[derive(Deserialize)] struct Create { filename: String, total_size: i64, kind: Option<String>, title: Option<String>, description: Option<String> }
#[derive(Serialize)] struct Created { id: String, chunk_size: i64, chunks_total: i64, required_bytes: i64, available_bytes: i64 }
#[derive(Serialize)] struct UploadStatus { id: String, filename: String, total_size: i64, chunk_size: i64, chunks_total: i64, received_bytes: i64, status: String, received_chunks: Vec<i64>, error: Option<String> }

fn safe_name(name: &str) -> ApiResult<String> {
    let p = FsPath::new(name);
    let valid = p.file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty() && *n != "." && *n != "..");
    if p.components().count() != 1 { return Err(ApiError::bad_request("Invalid filename")); }
    valid.map(str::to_owned).ok_or_else(|| ApiError::bad_request("Invalid filename"))
}
fn root(state: &AppState, id: &str) -> PathBuf { state.data_dir.join("uploads").join(id) }

async fn create(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Json(req): Json<Create>) -> ApiResult<(StatusCode, Json<Created>)> {
    if !auth.user.is_admin() { return Err(ApiError::Forbidden); }
    let filename = safe_name(&req.filename)?;
    if !(1..=MAX_FILE_SIZE).contains(&req.total_size) { return Err(ApiError::bad_request("File size exceeds upload limit")); }
    if let Some(k) = req.kind.as_deref() { if !matches!(k, "film" | "series") { return Err(ApiError::bad_request("Invalid media kind")); } }
    let id = Uuid::new_v4().to_string(); let chunks_total = (req.total_size + CHUNK_SIZE - 1) / CHUNK_SIZE;
    // Original + assembled file + conservative HLS temporary/output budget,
    // plus an invariant 1 GiB safety floor. This is a reservation, not a
    // browser hint, and includes all unfinished sessions.
    let required = req.total_size.saturating_mul(3).saturating_add(1024 * 1024 * 1024);
    let active_reservations: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(reserved_bytes), 0) FROM upload_sessions WHERE status IN ('uploading','assembling','importing')")
        .fetch_one(&state.pool).await?;
    let available = free_bytes(state.data_dir.clone()).await?;
    if available.saturating_sub(active_reservations) < required {
        return Err(ApiError::bad_request(format!("Insufficient storage: requires {required} bytes, {available} bytes available")));
    }
    sqlx::query("INSERT INTO upload_sessions (id, filename, total_size, chunk_size, chunks_total, kind, title, description, reserved_bytes) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)")
        .bind(&id).bind(filename).bind(req.total_size).bind(CHUNK_SIZE).bind(chunks_total).bind(req.kind).bind(req.title).bind(req.description).bind(required).execute(&state.pool).await?;
    if let Err(e) = tokio::fs::create_dir_all(root(&state, &id).join("chunks")).await {
        let _ = sqlx::query("DELETE FROM upload_sessions WHERE id=?1").bind(&id).execute(&state.pool).await;
        return Err(ApiError::Io(e));
    }
    Ok((StatusCode::CREATED, Json(Created { id, chunk_size: CHUNK_SIZE, chunks_total, required_bytes: required, available_bytes: available })))
}

/// `df -Pk` is portable across the Unix targets Zef currently supports. It is
/// intentionally run off the Tokio worker; unsupported hosts fail closed
/// instead of silently accepting an upload without a storage check.
async fn free_bytes(path: PathBuf) -> ApiResult<i64> {
    tokio::task::spawn_blocking(move || -> ApiResult<i64> {
        let out = std::process::Command::new("df").args(["-Pk", path.to_string_lossy().as_ref()]).output()
            .map_err(ApiError::Io)?;
        if !out.status.success() { return Err(ApiError::External("Cannot determine free storage".into())); }
        let line = String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or_default().to_owned();
        let free_kib = line.split_whitespace().nth(3).and_then(|v| v.parse::<i64>().ok())
            .ok_or_else(|| ApiError::External("Cannot parse free storage".into()))?;
        Ok(free_kib.saturating_mul(1024))
    }).await.map_err(|_| ApiError::External("Storage check task failed".into()))?
}

async fn session(pool: &sqlx::SqlitePool, id: &str) -> ApiResult<(String,i64,i64,i64,String,Option<String>)> {
    sqlx::query_as("SELECT filename,total_size,chunk_size,chunks_total,status,error FROM upload_sessions WHERE id=?1").bind(id).fetch_optional(pool).await?.ok_or(ApiError::NotFound)
}
async fn status(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Path(id): Path<String>) -> ApiResult<Json<UploadStatus>> {
    if !auth.user.is_admin() { return Err(ApiError::Forbidden); }
    let (filename,total_size,chunk_size,chunks_total,state_name,error) = session(&state.pool,&id).await?;
    let received_chunks: Vec<i64> = sqlx::query_scalar("SELECT chunk_index FROM upload_chunks WHERE upload_id=?1 ORDER BY chunk_index").bind(&id).fetch_all(&state.pool).await?;
    let received_bytes: i64 = sqlx::query_scalar("SELECT received_bytes FROM upload_sessions WHERE id=?1").bind(&id).fetch_one(&state.pool).await?;
    Ok(Json(UploadStatus { id,filename,total_size,chunk_size,chunks_total,received_bytes,status:state_name,received_chunks,error }))
}
async fn put_chunk(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Path((id,index)): Path<(String,i64)>, body: Bytes) -> ApiResult<StatusCode> {
    if !auth.user.is_admin() { return Err(ApiError::Forbidden); }
    let (_filename,total,chunk_size,chunks,status,_error) = session(&state.pool,&id).await?;
    if status != "uploading" { return Err(ApiError::bad_request("Upload is not accepting chunks")); }
    if index < 0 || index >= chunks { return Err(ApiError::bad_request("Invalid chunk index")); }
    let expected = if index + 1 == chunks { total - index * chunk_size } else { chunk_size };
    if body.len() as i64 != expected { return Err(ApiError::bad_request("Unexpected chunk length")); }
    // Re-check before every write. `df` may have changed because another
    // service shares the volume even when all Zef reservations are correct.
    if free_bytes(state.data_dir.clone()).await? < expected.saturating_add(64 * 1024 * 1024) {
        return Err(ApiError::bad_request("Insufficient storage while receiving upload; uploaded chunks were retained for resume"));
    }
    let digest = Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect::<String>();
    let path = root(&state,&id).join("chunks").join(format!("{index:09}.part"));
    if let Some((old_size,old_hash)) = sqlx::query_as::<_,(i64,String)>("SELECT byte_size,sha256 FROM upload_chunks WHERE upload_id=?1 AND chunk_index=?2").bind(&id).bind(index).fetch_optional(&state.pool).await? {
        return if old_size == expected && old_hash == digest { Ok(StatusCode::NO_CONTENT) } else { Err(ApiError::bad_request("Conflicting chunk already uploaded")) };
    }
    // `create_new` prevents two racing PUTs from overwriting the on-disk part
    // between the duplicate lookup above and the UNIQUE database insert.
    let mut file = match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&path).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if let Some((old_size, old_hash)) = sqlx::query_as::<_, (i64, String)>("SELECT byte_size,sha256 FROM upload_chunks WHERE upload_id=?1 AND chunk_index=?2")
                .bind(&id).bind(index).fetch_optional(&state.pool).await? {
                return if old_size == expected && old_hash == digest { Ok(StatusCode::NO_CONTENT) } else { Err(ApiError::bad_request("Conflicting chunk already uploaded")) };
            }
            return Err(ApiError::Conflict("Chunk is being written; retry safely".into()));
        }
        Err(e) => return Err(ApiError::Io(e)),
    };
    if let Err(e) = file.write_all(&body).await {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(ApiError::Io(e));
    }
    if let Err(e) = file.sync_all().await {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(ApiError::Io(e));
    }
    // The chunk file is already on disk: if the database transaction fails,
    // remove it again, otherwise the retry hits `create_new` → AlreadyExists
    // forever and the upload can never be completed.
    let recorded: ApiResult<()> = async {
        let mut tx = state.pool.begin().await?;
        sqlx::query("INSERT INTO upload_chunks (upload_id,chunk_index,byte_size,sha256) VALUES (?1,?2,?3,?4)").bind(&id).bind(index).bind(expected).bind(digest).execute(&mut *tx).await?;
        sqlx::query("UPDATE upload_sessions SET received_bytes=received_bytes+?1,updated_at=datetime('now') WHERE id=?2").bind(expected).bind(&id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if let Err(e) = recorded {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(e);
    }
    Ok(StatusCode::NO_CONTENT)
}
async fn complete(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Path(id): Path<String>) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    if !auth.user.is_admin() { return Err(ApiError::Forbidden); }
    let (filename,total,chunk_size,chunks,status,_error) = session(&state.pool,&id).await?;
    if status != "uploading" { return Err(ApiError::bad_request("Upload cannot be completed")); }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM upload_chunks WHERE upload_id=?1").bind(&id).fetch_one(&state.pool).await?;
    if count != chunks { return Err(ApiError::bad_request("Upload has missing chunks")); }
    if free_bytes(state.data_dir.clone()).await? < total.saturating_add(64 * 1024 * 1024) {
        return Err(ApiError::bad_request("Insufficient storage to assemble upload; chunks were retained for resume"));
    }
    // Compare-and-set: a concurrent `complete` may already have flipped the
    // status, and without this check both requests would assemble the same
    // file and register two downloads.
    let claimed = sqlx::query("UPDATE upload_sessions SET status='assembling',updated_at=datetime('now') WHERE id=?1 AND status='uploading'")
        .bind(&id).execute(&state.pool).await?;
    if claimed.rows_affected() == 0 {
        return Err(ApiError::Conflict("Upload is already being completed".into()));
    }
    let upload_root = root(&state,&id);
    let _ = chunk_size; // persisted for resume/status; assembly uses ordered chunks.

    // Phase 1: assemble the chunks. A failure hands the session back to the
    // client — the parts are retained and `complete` can simply be retried,
    // so the session must not die (and must not sit forever as `assembling`
    // either; `reap_stale` watches abandoned rows).
    if let Err(e) = assemble(&upload_root, &filename, total, chunks).await {
        let _ = sqlx::query("UPDATE upload_sessions SET status='uploading',updated_at=datetime('now') WHERE id=?1 AND status='assembling'")
            .bind(&id).execute(&state.pool).await;
        return Err(e);
    }

    // Phase 2: register the download and start the import. From here the
    // session either reaches the import job (whose release hook flips it to
    // `completed`/`failed` and drops the reservation) or must die immediately:
    // a dead session never keeps its storage reservation.
    let assembled = upload_root.join(&filename);
    match register(&state, &id, &filename, total, &upload_root, &assembled, auth.user.id).await {
        Ok(job_id) => Ok((StatusCode::ACCEPTED, Json(serde_json::json!({"upload_id": id,"job_id": job_id})))),
        Err(e) => {
            // `register` may have failed after inserting the download row:
            // drop both the row (a permanent "completed" phantom in the
            // list) and the assembled file — the session is failed and can
            // never be completed again.
            let _ = sqlx::query("DELETE FROM downloads WHERE hash = ?1")
                .bind(format!("upload:{id}")).execute(&state.pool).await;
            let _ = sqlx::query("UPDATE upload_sessions SET status='failed',reserved_bytes=0,updated_at=datetime('now') WHERE id=?1")
                .bind(&id).execute(&state.pool).await;
            let _ = tokio::fs::remove_dir_all(&upload_root).await;
            Err(e)
        }
    }
}

/// Concatenate the ordered part files into the final upload file and verify
/// its size. Errors are recoverable: the caller returns the session to
/// `uploading` so the client can retry with the chunks it already has.
async fn assemble(upload_root: &FsPath, filename: &str, total: i64, chunks: i64) -> ApiResult<()> {
    let assembled = upload_root.join(filename);
    let mut out = tokio::fs::File::create(&assembled).await?;
    for index in 0..chunks {
        let mut part = tokio::fs::File::open(upload_root.join("chunks").join(format!("{index:09}.part"))).await?;
        tokio::io::copy(&mut part, &mut out).await?;
    }
    out.sync_all().await?;
    if tokio::fs::metadata(&assembled).await?.len() as i64 != total {
        return Err(ApiError::External("Assembled upload size mismatch".into()));
    }
    Ok(())
}

/// Register the assembled file in `downloads` and hand it to the import
/// pipeline. On success the session is `importing` and owned by the import
/// job; on error the caller marks it `failed` and releases the reservation.
async fn register(state: &Arc<AppState>, id: &str, filename: &str, total: i64, upload_root: &FsPath, assembled: &FsPath, initiator: i64) -> ApiResult<i64> {
    let hash = format!("upload:{id}");
    let inserted = sqlx::query("INSERT INTO downloads (hash,name,save_path,content_path,status,progress,downloaded_size,total_size,download_speed,upload_speed,ratio,category,eta_seconds,seeds,leeches,zef_added,added_at,updated_at) VALUES (?1,?2,?3,?4,'completed',100,?5,?5,0,0,0,NULL,NULL,0,0,0,datetime('now'),datetime('now'))")
        .bind(&hash).bind(filename).bind(upload_root.to_string_lossy().to_string()).bind(assembled.to_string_lossy().to_string()).bind(total).execute(&state.pool).await?;
    if inserted.rows_affected() != 1 { return Err(ApiError::External("Could not register upload".into())); }
    sqlx::query("UPDATE upload_sessions SET status='importing',updated_at=datetime('now') WHERE id=?1").bind(id).execute(&state.pool).await?;
    let force = match sqlx::query_scalar::<_,Option<String>>("SELECT kind FROM upload_sessions WHERE id=?1").bind(id).fetch_one(&state.pool).await?.as_deref() { Some("film") => Some(ForceKind::Film), Some("series") => Some(ForceKind::Series), _ => None };
    let title: Option<String> = sqlx::query_scalar("SELECT title FROM upload_sessions WHERE id=?1").bind(id).fetch_one(&state.pool).await?;
    let description: Option<String> = sqlx::query_scalar("SELECT description FROM upload_sessions WHERE id=?1").bind(id).fetch_one(&state.pool).await?;
    let job_id = crate::services::import_jobs::start_import(state,&hash,force,title,description,Some(initiator)).await?;
    Ok(job_id)
}

async fn cancel(State(state): State<Arc<AppState>>, auth: crate::auth::session::AuthUser, Path(id): Path<String>) -> ApiResult<StatusCode> {
    if !auth.user.is_admin() { return Err(ApiError::Forbidden); }
    let (_,_,_,_,status,_) = session(&state.pool,&id).await?;
    if !matches!(status.as_str(), "uploading" | "failed") { return Err(ApiError::bad_request("Upload cannot be cancelled")); }
    // Release the reservation explicitly: `cancelled` is terminal and must
    // never contribute to the free-storage accounting again.
    sqlx::query("UPDATE upload_sessions SET status='cancelled',reserved_bytes=0,updated_at=datetime('now') WHERE id=?1").bind(&id).execute(&state.pool).await?;
    let _ = tokio::fs::remove_dir_all(root(&state,&id)).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Finalize abandoned sessions so their storage reservation never outlives
/// them. Two classes: clients that walked away before `complete`, and
/// `importing` sessions whose import job is already gone (including jobs
/// killed by a backend restart before the release hook could run).
pub async fn reap_stale(state: &Arc<AppState>) {
    // Pre-import sessions untouched for a week are dead. The row stays as
    // history; the reservation and the partial parts go away.
    let abandoned: Vec<String> = match sqlx::query_scalar(
        "SELECT id FROM upload_sessions WHERE status IN ('uploading','assembling') AND updated_at < datetime('now','-7 days')")
        .fetch_all(&state.pool).await
    {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!("upload reaper: cannot list abandoned sessions: {e}");
            Vec::new()
        }
    };
    for id in abandoned {
        let _ = sqlx::query("UPDATE upload_sessions SET status='failed',reserved_bytes=0,updated_at=datetime('now') WHERE id=?1")
            .bind(&id).execute(&state.pool).await;
        let _ = tokio::fs::remove_dir_all(root(state, &id)).await;
    }

    // `importing` with no live job means the import is over (or never
    // started). The one-hour grace covers the gap between the status flip
    // and the job row insert inside `complete`.
    let stuck: Vec<String> = match sqlx::query_scalar(
        "SELECT us.id FROM upload_sessions us
         WHERE us.status = 'importing'
           AND us.updated_at < datetime('now','-1 hour')
           AND NOT EXISTS (
             SELECT 1 FROM import_jobs j
             JOIN downloads d ON d.id = j.download_id
             WHERE d.hash = 'upload:' || us.id
               AND j.status IN ('queued','running','paused'))")
        .fetch_all(&state.pool).await
    {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!("upload reaper: cannot list stuck imports: {e}");
            Vec::new()
        }
    };
    for id in stuck {
        let import_state: Option<String> = sqlx::query_scalar("SELECT d.import_state FROM downloads d WHERE d.hash = ?1")
            .bind(format!("upload:{id}")).fetch_optional(&state.pool).await.ok().flatten();
        let status = if import_state.as_deref() == Some("imported") { "completed" } else { "failed" };
        let _ = sqlx::query("UPDATE upload_sessions SET status=?1,reserved_bytes=0,updated_at=datetime('now') WHERE id=?2 AND status='importing'")
            .bind(status).bind(&id).execute(&state.pool).await;
    }
}
