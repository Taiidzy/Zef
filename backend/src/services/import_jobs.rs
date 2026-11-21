//! Background import jobs.
//!
//! A completed torrent's import can take a while (ffprobe validation plus
//! copying every file). Instead of holding the HTTP request open, we record a
//! job, spawn a task that performs the import, and let the UI poll progress.
//! Because the task runs in the server process, the user may close the page
//! or navigate away — the import keeps going and the job row tracks it.

use crate::error::{ApiError, ApiResult};
use crate::models::download::Download;
use crate::services::media::importer::{self, ForceKind, ProgressHandle};
use crate::state::AppState;
use serde::Serialize;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;
use tokio::sync::Semaphore;
use tokio::sync::broadcast;

/// In-process fan-out for durable import-job changes. The database remains
/// authoritative; consumers reload after reconnect or a lagged notification.
#[derive(Clone)]
pub struct TaskEvents(broadcast::Sender<i64>);

impl TaskEvents {
    pub fn new() -> Self { let (tx, _) = broadcast::channel(256); Self(tx) }
    pub fn subscribe(&self) -> broadcast::Receiver<i64> { self.0.subscribe() }
    pub fn changed(&self, id: i64) { let _ = self.0.send(id); }
}

/// Lifetime-bound process ownership. A process group is registered only while
/// its owning Tokio Child exists, so task controls never discover a PID by
/// name and cannot target a recycled PID.
#[derive(Clone, Default)]
pub struct TaskProcesses(Arc<Mutex<HashMap<i64, Arc<TaskControl>>>>);

pub struct TaskControl {
    paused: AtomicBool,
    cancelled: AtomicBool,
    pgid: Mutex<Option<u32>>,
    changed: tokio::sync::Notify,
    finished: tokio::sync::Notify,
}

impl TaskProcesses {
    pub fn begin(&self, id: i64) -> Arc<TaskControl> {
        let control = Arc::new(TaskControl { paused: AtomicBool::new(false), cancelled: AtomicBool::new(false), pgid: Mutex::new(None), changed: tokio::sync::Notify::new(), finished: tokio::sync::Notify::new() });
        self.0.lock().expect("task process mutex").insert(id, control.clone());
        control
    }
    pub fn get(&self, id: i64) -> Option<Arc<TaskControl>> { self.0.lock().ok()?.get(&id).cloned() }
    pub fn finish(&self, id: i64) { if let Some(control) = self.0.lock().expect("task process mutex").remove(&id) { control.finished.notify_waiters(); } }
}

impl TaskControl {
    pub fn cancelled(&self) -> bool { self.cancelled.load(Ordering::Acquire) }
    pub async fn wait_ready(&self) -> ApiResult<()> {
        while self.paused.load(Ordering::Acquire) {
            self.changed.notified().await;
        }
        if self.cancelled() { Err(ApiError::bad_request("Task cancelled")) } else { Ok(()) }
    }
    pub fn attach(&self, pid: u32) { *self.pgid.lock().expect("task pgid mutex") = Some(pid); }
    pub fn detach(&self) { *self.pgid.lock().expect("task pgid mutex") = None; }
    pub fn pause(&self) -> ApiResult<()> {
        self.paused.store(true, Ordering::Release);
        self.signal(libc::SIGSTOP)
    }
    pub fn resume(&self) -> ApiResult<()> {
        self.paused.store(false, Ordering::Release);
        self.signal(libc::SIGCONT)?;
        self.changed.notify_waiters();
        Ok(())
    }
    pub fn cancel(&self) -> ApiResult<()> {
        self.cancelled.store(true, Ordering::Release);
        let result = self.signal(libc::SIGTERM);
        self.changed.notify_waiters();
        result
    }
    #[cfg(unix)]
    fn signal(&self, signal: libc::c_int) -> ApiResult<()> {
        if let Some(pgid) = *self.pgid.lock().expect("task pgid mutex") {
            // Negative PID targets only the dedicated process group created
            // below; no broad name-based signalling is used.
            let rc = unsafe { libc::kill(-(pgid as libc::pid_t), signal) };
            if rc != 0 {
                let e = std::io::Error::last_os_error();
                if e.raw_os_error() != Some(libc::ESRCH) { return Err(ApiError::External(format!("task signal failed: {e}"))); }
            }
        }
        Ok(())
    }
    #[cfg(not(unix))]
    fn signal(&self, _signal: libc::c_int) -> ApiResult<()> { Ok(()) }
}

// Import preparation is intentionally conservative on small servers. A
// permit spans probe/copy/FFmpeg preparation, so two imports cannot cause
// concurrent encodes even when several users submit work at once.
static IMPORT_PERMIT: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(1)));

#[derive(Debug, Serialize)]
pub struct ImportJobView {
    pub id: i64,
    pub download_id: i64,
    pub hash: Option<String>,
    pub download_name: String,
    pub status: String,
    pub phase: Option<String>,
    /// `film`/`series` once the importer has decided (null during resolve).
    pub kind: Option<String>,
    pub total_files: i64,
    pub files_done: i64,
    pub current_file: Option<String>,
    /// Library ids created by the import (empty until it finishes).
    pub film_ids: Vec<String>,
    pub series_ids: Vec<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub async fn emit(pool: &SqlitePool, events: &TaskEvents, id: i64) {
    // Verify the row after its write has committed before announcing it.
    if get_job(pool, id).await.is_ok() { events.changed(id); }
}

fn row_to_view(row: sqlx::sqlite::SqliteRow) -> ImportJobView {
    use sqlx::Row;
    let film_ids: Option<String> = row.get("film_ids");
    let series_ids: Option<String> = row.get("series_ids");
    ImportJobView {
        id: row.get("id"),
        download_id: row.get("download_id"),
        hash: row.get("hash"),
        download_name: row.get("name"),
        status: row.get("status"),
        phase: row.get("phase"),
        kind: row.get("kind"),
        total_files: row.get("total_files"),
        files_done: row.get("files_done"),
        current_file: row.get("current_file"),
        film_ids: parse_id_list(film_ids),
        series_ids: parse_id_list(series_ids),
        error: row.get("error"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

fn parse_id_list(raw: Option<String>) -> Vec<String> {
    raw.and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Kick off an import for a downloaded torrent. Returns the new job id; the
/// actual work runs in a spawned task.
pub async fn start_import(
    state: &Arc<AppState>,
    hash: &str,
    force: Option<ForceKind>,
    title: Option<String>,
    description: Option<String>,
) -> ApiResult<i64> {
    let dl: Option<Download> = sqlx::query_as("SELECT * FROM downloads WHERE hash = ?1")
        .bind(hash)
        .fetch_optional(&state.pool)
        .await?;
    let Some(dl) = dl else { return Err(ApiError::NotFound) };

    let res = sqlx::query("INSERT INTO import_jobs (download_id, status, phase) VALUES (?1, 'queued', 'queued')")
        .bind(dl.id)
        .execute(&state.pool)
        .await?;
    let job_id = res.last_insert_rowid();
    emit(&state.pool, &state.task_events, job_id).await;

    let control = state.task_processes.begin(job_id);
    let st = state.clone();
    let download_id = dl.id;
    tokio::spawn(async move {
        let permit = match IMPORT_PERMIT.clone().acquire_owned().await { Ok(p) => p, Err(_) => return };
        if control.wait_ready().await.is_err() { state_cancelled(&st, job_id).await; st.task_processes.finish(job_id); return; }
        let _ = sqlx::query("UPDATE import_jobs SET status='running', phase='validating', updated_at=datetime('now') WHERE id=?1 AND status='queued'")
            .bind(job_id).execute(&st.pool).await;
        emit(&st.pool, &st.task_events, job_id).await;
        let handle = ProgressHandle { pool: st.pool.clone(), job_id, events: Some(st.task_events.clone()), control: Some(control.clone()) };
        let result = importer::import_download(
            &st.pool,
            &st.data_dir,
            &st.config.ffprobe_path,
            &st.config.ffmpeg_path,
            download_id,
            force,
            title,
            description,
            Some(&handle),
        )
        .await;
        if control.cancelled() {
            state_cancelled(&st, job_id).await;
        } else { match result {
            Ok(outcome) => {
                let film_ids = serde_json::to_string(&outcome.film_ids).unwrap_or_else(|_| "[]".into());
                let series_ids = serde_json::to_string(&outcome.series_ids).unwrap_or_else(|_| "[]".into());
                let _ = sqlx::query(
                    "UPDATE import_jobs
                     SET status = 'completed', phase = 'completed', error = NULL, film_ids = ?1, series_ids = ?2,
                         updated_at = datetime('now')
                     WHERE id = ?3",
                )
                .bind(film_ids)
                .bind(series_ids)
                .bind(job_id)
                .execute(&st.pool)
                .await;
                emit(&st.pool, &st.task_events, job_id).await;
            }
            Err(e) => {
                let _ = sqlx::query(
                    "UPDATE import_jobs SET status = 'failed', phase = 'failed', error = ?1, updated_at = datetime('now') WHERE id = ?2",
                )
                .bind(e.to_string())
                .bind(job_id)
                .execute(&st.pool)
                .await;
                emit(&st.pool, &st.task_events, job_id).await;
            }
        }}
        st.task_processes.finish(job_id);
        drop(permit);
    });

    Ok(job_id)
}

async fn state_cancelled(state: &AppState, job_id: i64) {
    let _ = sqlx::query("UPDATE import_jobs SET status='cancelled', phase='cancelled', error=NULL, updated_at=datetime('now') WHERE id=?1")
        .bind(job_id).execute(&state.pool).await;
    emit(&state.pool, &state.task_events, job_id).await;
}

pub async fn get_job(pool: &SqlitePool, id: i64) -> ApiResult<ImportJobView> {
    let row = sqlx::query(
        "SELECT ij.id, ij.download_id, d.hash, d.name,
                ij.status, ij.phase, ij.kind, ij.total_files, ij.files_done, ij.current_file,
                ij.film_ids, ij.series_ids, ij.error, ij.created_at, ij.updated_at
         FROM import_jobs ij LEFT JOIN downloads d ON d.id = ij.download_id
         WHERE ij.id = ?1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else { return Err(ApiError::NotFound) };
    Ok(row_to_view(row))
}

/// Running import jobs (used by the Downloads page to show progress even when
/// the page was opened after the import started).
pub async fn active_jobs(pool: &SqlitePool) -> ApiResult<Vec<ImportJobView>> {
    let rows = sqlx::query(
        "SELECT ij.id, ij.download_id, d.hash, d.name,
                ij.status, ij.phase, ij.kind, ij.total_files, ij.files_done, ij.current_file,
                ij.film_ids, ij.series_ids, ij.error, ij.created_at, ij.updated_at
         FROM import_jobs ij LEFT JOIN downloads d ON d.id = ij.download_id
         WHERE ij.status IN ('queued', 'running') ORDER BY ij.created_at DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(row_to_view).collect())
}

pub async fn list_jobs(pool: &SqlitePool) -> ApiResult<Vec<ImportJobView>> {
    let rows = sqlx::query(
        "SELECT ij.id, ij.download_id, d.hash, d.name, ij.status, ij.phase, ij.kind, ij.total_files, ij.files_done, ij.current_file, ij.film_ids, ij.series_ids, ij.error, ij.created_at, ij.updated_at
         FROM import_jobs ij LEFT JOIN downloads d ON d.id = ij.download_id ORDER BY ij.updated_at DESC LIMIT 200",
    ).fetch_all(pool).await?;
    Ok(rows.into_iter().map(row_to_view).collect())
}

/// A process restart cannot resume a child FFmpeg safely. Mark stale active
/// work explicitly instead of leaving it displayed as perpetually running.
pub async fn recover_after_restart(pool: &SqlitePool) -> ApiResult<()> {
    sqlx::query("UPDATE import_jobs SET status='failed', phase='interrupted', error='Interrupted by backend restart; source was retained and can be imported again', updated_at=datetime('now') WHERE status IN ('queued','running','paused')")
        .execute(pool).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("sqlite");
        sqlx::migrate!("./migrations").run(&pool).await.expect("migrations");
        pool
    }

    #[tokio::test]
    async fn job_view_roundtrips() {
        let pool = pool().await;
        let dl = sqlx::query(
            "INSERT INTO downloads (name, hash, status, progress) VALUES ('Movie', 'hash1', 'uploading', 100)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let dl_id = dl.last_insert_rowid();

        let j = sqlx::query(
            "INSERT INTO import_jobs (download_id, status, total_files, files_done) VALUES (?1, 'running', 3, 1)",
        )
        .bind(dl_id)
        .execute(&pool)
        .await
        .unwrap();
        let job_id = j.last_insert_rowid();

        let view = get_job(&pool, job_id).await.expect("job");
        assert_eq!(view.download_name, "Movie");
        assert_eq!(view.hash.as_deref(), Some("hash1"));
        assert_eq!(view.total_files, 3);
        assert_eq!(view.files_done, 1);
        assert_eq!(view.status, "running");

        let active = active_jobs(&pool).await.expect("active");
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, job_id);
    }
}
