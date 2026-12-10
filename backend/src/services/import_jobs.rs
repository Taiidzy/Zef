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
use futures::FutureExt;
use serde::Serialize;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;
use tokio::sync::Semaphore;
use tokio::sync::broadcast;

/// Human-readable text for a panic payload (job error column + logs).
///
/// Takes the `Box` by value: coercing `&Box<dyn Any>` to `&(dyn Any)` would
/// downcast the `Box` itself and always report "unknown".
pub(crate) fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = panic.downcast_ref::<&'static str>() {
        (*s).to_string()
    } else if let Some(s) = panic.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

/// In-process fan-out for durable import-job changes. The database remains
/// authoritative; consumers reload after reconnect or a lagged notification.
#[derive(Clone)]
pub struct TaskEvents(broadcast::Sender<i64>);

impl TaskEvents {
    pub fn new() -> Self { let (tx, _) = broadcast::channel(256); Self(tx) }
    pub fn subscribe(&self) -> broadcast::Receiver<i64> { self.0.subscribe() }
    pub fn changed(&self, id: i64) { let _ = self.0.send(id); }
}

/// Which table a job id came from. `import_jobs` and `variant_jobs` are
/// separate AUTOINCREMENT sequences that both start at 1, so a bare id is not
/// unique across them: without this discriminator a pause on import job #3
/// could signal the process group of variant job #3 (and one `finish` would
/// evict the other's control).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TaskKind {
    Import,
    Variant,
}

/// Lifetime-bound process ownership. A process group is registered only while
/// its owning Tokio Child exists, so task controls never discover a PID by
/// name and cannot target a recycled PID.
#[derive(Clone, Default)]
pub struct TaskProcesses(Arc<Mutex<HashMap<(TaskKind, i64), Arc<TaskControl>>>>);

pub struct TaskControl {
    paused: AtomicBool,
    cancelled: AtomicBool,
    pgid: Mutex<Option<u32>>,
    changed: tokio::sync::Notify,
    finished: tokio::sync::Notify,
}

impl TaskProcesses {
    pub fn begin(&self, kind: TaskKind, id: i64) -> Arc<TaskControl> {
        let control = Arc::new(TaskControl { paused: AtomicBool::new(false), cancelled: AtomicBool::new(false), pgid: Mutex::new(None), changed: tokio::sync::Notify::new(), finished: tokio::sync::Notify::new() });
        self.0.lock().expect("task process mutex").insert((kind, id), control.clone());
        control
    }
    pub fn get(&self, kind: TaskKind, id: i64) -> Option<Arc<TaskControl>> { self.0.lock().ok()?.get(&(kind, id)).cloned() }
    pub fn finish(&self, kind: TaskKind, id: i64) { if let Some(control) = self.0.lock().expect("task process mutex").remove(&(kind, id)) { control.finished.notify_waiters(); } }
}

impl TaskControl {
    pub fn cancelled(&self) -> bool { self.cancelled.load(Ordering::Acquire) }
    pub fn paused(&self) -> bool { self.paused.load(Ordering::Acquire) }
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
        // A SIGSTOPped process group keeps queued signals undelivered until
        // SIGCONT: resume it first, otherwise SIGTERM would sit in the queue
        // forever, `child.wait()` would never return and the encode/import
        // semaphore would stay held after pause → cancel.
        let resumed = self.signal(libc::SIGCONT);
        let result = self.signal(libc::SIGTERM);
        self.changed.notify_waiters();
        resumed.and(result)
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

/// Expose the import/variant task control to the shared HLS preparation
/// pipeline (`zef-media`), which both this process and the external
/// transcoder service compile against.
impl zef_media::prep::PrepControl for TaskControl {
    fn wait_ready(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), zef_media::MediaError>> + Send + '_>>
    {
        Box::pin(async move { TaskControl::wait_ready(self).await.map_err(|_| zef_media::MediaError::Cancelled) })
    }
    fn cancelled(&self) -> bool {
        TaskControl::cancelled(self)
    }
    fn attach(&self, pid: u32) {
        TaskControl::attach(self, pid)
    }
    fn detach(&self) {
        TaskControl::detach(self)
    }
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
///
/// `initiator` is the user who pressed the button: notifications about this
/// job go to them plus every admin.
pub async fn start_import(
    state: &Arc<AppState>,
    hash: &str,
    force: Option<ForceKind>,
    title: Option<String>,
    description: Option<String>,
    initiator: Option<i64>,
) -> ApiResult<i64> {
    let dl: Option<Download> = sqlx::query_as("SELECT * FROM downloads WHERE hash = ?1")
        .bind(hash)
        .fetch_optional(&state.pool)
        .await?;
    let Some(dl) = dl else { return Err(ApiError::NotFound) };

    // A double click or a retried request must not start a second import:
    // the semaphore only serialises them, it does not deduplicate, so both
    // runs would copy the whole pack into the library.
    let active: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM import_jobs
         WHERE download_id = ?1 AND status IN ('queued','running','paused')
         ORDER BY id DESC LIMIT 1",
    )
    .bind(dl.id)
    .fetch_optional(&state.pool)
    .await?;
    if let Some(existing) = active {
        return Err(ApiError::Conflict(format!(
            "Import job {existing} is already running for this download"
        )));
    }

    let res = sqlx::query(
        "INSERT INTO import_jobs (download_id, status, phase, initiator_id) VALUES (?1, 'queued', 'queued', ?2)",
    )
    .bind(dl.id)
    .bind(initiator)
    .execute(&state.pool)
    .await?;
    let job_id = res.last_insert_rowid();
    emit(&state.pool, &state.task_events, job_id).await;
    // A notification failure must never block the import itself.
    let _ = crate::services::notifications::notify_import_started(
        &state.pool,
        &state.notify,
        initiator,
        job_id,
        &dl.name,
    )
    .await;

    let control = state.task_processes.begin(TaskKind::Import, job_id);
    let st = state.clone();
    let download_id = dl.id;
    // Upload-backed imports own a storage reservation on their session; the
    // release hook below must know which session to finalize.
    let upload_sid = dl.hash.as_deref().and_then(|h| h.strip_prefix("upload:")).map(str::to_owned);
    // A panic inside the worker must never leave the job row "running"
    // forever or leak its registry entry: catch it, fail the row if it is
    // still active, and always release the control.
    tokio::spawn(async move {
        let body = async {
            let permit = match IMPORT_PERMIT.clone().acquire_owned().await {
                Ok(p) => p,
                Err(_) => {
                    state_cancelled(&st, job_id).await;
                    release_upload_session(&st.pool, download_id, upload_sid.as_deref()).await;
                    st.task_processes.finish(TaskKind::Import, job_id);
                    return;
                }
            };
            if control.wait_ready().await.is_err() {
                state_cancelled(&st, job_id).await;
                release_upload_session(&st.pool, download_id, upload_sid.as_deref()).await;
                st.task_processes.finish(TaskKind::Import, job_id);
                return;
            }
            let _ = sqlx::query("UPDATE import_jobs SET status='running', phase='validating', updated_at=datetime('now') WHERE id=?1 AND status='queued'")
                .bind(job_id).execute(&st.pool).await;
            emit(&st.pool, &st.task_events, job_id).await;
            let handle = ProgressHandle { pool: st.pool.clone(), job_id, events: Some(st.task_events.clone()), control: Some(control.clone()) };
            // `transcode=true` sends preparation to the external service;
            // `None` keeps FFmpeg in this process.
            let prep_cfg = crate::services::prep::PrepConfig {
                ffprobe: &st.config.ffprobe_path,
                ffmpeg: &st.config.ffmpeg_path,
                video_encoder: &st.config.video_encoder,
                transcoder: st.config.transcoder.enabled.then_some(&st.transcoder),
            };
            let result = importer::import_download(
                &st.pool,
                &st.data_dir,
                &prep_cfg,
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
                    .bind(film_ids.clone())
                    .bind(series_ids.clone())
                    .bind(job_id)
                    .execute(&st.pool)
                    .await;
                    emit(&st.pool, &st.task_events, job_id).await;
                    // Summary + one row per episode of every imported show.
                    let films: Vec<String> = serde_json::from_str(&film_ids).unwrap_or_default();
                    let series: Vec<String> = serde_json::from_str(&series_ids).unwrap_or_default();
                    let _ = crate::services::notifications::notify_import_completed(
                        &st.pool,
                        &st.notify,
                        initiator,
                        job_id,
                        &films,
                        &series,
                    )
                    .await;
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
                    let _ = crate::services::notifications::notify_import_failed(
                        &st.pool,
                        &st.notify,
                        initiator,
                        job_id,
                        &e.to_string(),
                    )
                    .await;
                }
            }}
            // Terminal outcome reached: release the upload reservation (no-op
            // for torrent-backed imports and for already-finalized sessions).
            release_upload_session(&st.pool, download_id, upload_sid.as_deref()).await;
            st.task_processes.finish(TaskKind::Import, job_id);
            drop(permit);
        };
        if let Err(panic) = std::panic::AssertUnwindSafe(body).catch_unwind().await {
            tracing::error!(job = job_id, "import task panicked: {}", panic_message(panic));
            // Only fail the row when it still claims to be alive: a cancel
            // that raced the panic must keep its terminal state.
            let _ = sqlx::query(
                "UPDATE import_jobs SET status='failed', phase='failed', error='import task panicked', updated_at=datetime('now')
                 WHERE id=?1 AND status IN ('queued','running','paused')",
            )
            .bind(job_id)
            .execute(&st.pool)
            .await;
            emit(&st.pool, &st.task_events, job_id).await;
            let _ = crate::services::notifications::notify_import_failed(
                &st.pool,
                &st.notify,
                initiator,
                job_id,
                "задача импорта неожиданно завершилась (паника)",
            )
            .await;
            st.task_processes.finish(TaskKind::Import, job_id);
        }
    });

    Ok(job_id)
}

/// Stop every live import and variant worker and mark their rows cancelled.
///
/// Used before a library wipe: both workers write into `data/`, so letting
/// them run through a cleanup would resurrect the just-deleted files (and a
/// partially wiped package is unplayable). Rows left `running` by a crashed
/// process are cleared too.
pub async fn cancel_all_active(state: &crate::state::AppState) {
    let imports: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM import_jobs WHERE status IN ('queued','running','paused')",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();
    let variants: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM variant_jobs WHERE status IN ('queued','running','paused')",
    )
    .fetch_all(&state.pool)
    .await
    .unwrap_or_default();

    for id in imports {
        if let Some(control) = state.task_processes.get(TaskKind::Import, id) {
            let _ = control.cancel();
        }
        let _ = sqlx::query(
            "UPDATE import_jobs SET status='cancelled', phase='cancelled', updated_at=datetime('now')
             WHERE id=?1 AND status IN ('queued','running','paused')",
        )
        .bind(id)
        .execute(&state.pool)
        .await;
        emit(&state.pool, &state.task_events, id).await;
    }
    for id in variants {
        if let Some(control) = state.task_processes.get(TaskKind::Variant, id) {
            let _ = control.cancel();
        }
        let _ = sqlx::query(
            "UPDATE variant_jobs SET status='cancelled', phase='cancelled', updated_at=datetime('now')
             WHERE id=?1 AND status IN ('queued','running','paused')",
        )
        .bind(id)
        .execute(&state.pool)
        .await;
    }
}

/// An upload-backed import holds a storage reservation on its session while
/// `importing`; a terminal outcome (imported, failed or cancelled) flips the
/// session to a real terminal state and drops the reservation. Torrent-backed
/// downloads have no session and are a no-op. The `status='importing'` guard
/// keeps a concurrently cancelled session from being resurrected.
async fn release_upload_session(pool: &SqlitePool, download_id: i64, upload_sid: Option<&str>) {
    let Some(sid) = upload_sid else { return };
    let import_state: Option<String> = sqlx::query_scalar("SELECT import_state FROM downloads WHERE id=?1")
        .bind(download_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    let status = if import_state.as_deref() == Some("imported") { "completed" } else { "failed" };
    let _ = sqlx::query("UPDATE upload_sessions SET status=?1,reserved_bytes=0,updated_at=datetime('now') WHERE id=?2 AND status='importing'")
        .bind(status)
        .bind(sid)
        .execute(pool)
        .await;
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

    #[test]
    fn panic_message_reads_str_and_string_payloads() {
        assert_eq!(panic_message(Box::new("boom")), "boom");
        assert_eq!(panic_message(Box::new("owned".to_string())), "owned");
        assert_eq!(panic_message(Box::new(42)), "unknown panic payload");
    }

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

    /// Seed an upload session in `importing` holding a reservation.
    async fn seed_upload_session(pool: &SqlitePool, id: &str, reserved: i64) {
        sqlx::query(
            "INSERT INTO upload_sessions (id, filename, total_size, chunk_size, chunks_total, status, reserved_bytes)
             VALUES (?1, 'movie.mkv', 100, 8, 2, 'importing', ?2)",
        )
        .bind(id)
        .bind(reserved)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn session_state(pool: &SqlitePool, id: &str) -> (String, i64) {
        sqlx::query_as("SELECT status, reserved_bytes FROM upload_sessions WHERE id = ?1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn import_and_variant_controls_do_not_collide() {
        let pool = pool().await;
        let _ = pool;
        let processes = TaskProcesses::default();

        // Both AUTOINCREMENT sequences start at 1: job id 1 exists twice.
        let import = processes.begin(TaskKind::Import, 1);
        let variant = processes.begin(TaskKind::Variant, 1);
        assert!(
            !std::ptr::eq(Arc::as_ptr(&import), Arc::as_ptr(&variant)),
            "the same id must map to two distinct controls"
        );

        // Finishing the import job must not evict the variant job's control:
        // otherwise a later pause on the variant returns 404, and before the
        // fix it could even signal the wrong process group.
        processes.finish(TaskKind::Import, 1);
        assert!(processes.get(TaskKind::Import, 1).is_none());
        assert!(
            processes.get(TaskKind::Variant, 1).is_some(),
            "variant control must survive an import job finishing"
        );
    }

    #[tokio::test]
    async fn release_finalizes_a_successful_upload_import() {
        let pool = pool().await;
        seed_upload_session(&pool, "up-ok", 1_075_895_740).await;
        let dl = sqlx::query(
            "INSERT INTO downloads (name, hash, status, progress, import_state) VALUES ('Movie', 'upload:up-ok', 'completed', 100, 'imported')",
        )
        .execute(&pool)
        .await
        .unwrap();

        release_upload_session(&pool, dl.last_insert_rowid(), Some("up-ok")).await;

        let (status, reserved) = session_state(&pool, "up-ok").await;
        assert_eq!(status, "completed", "successful import must reach a terminal state");
        assert_eq!(reserved, 0, "reservation must be released");
    }

    #[tokio::test]
    async fn release_fails_a_broken_upload_import() {
        let pool = pool().await;
        seed_upload_session(&pool, "up-bad", 42).await;
        let dl = sqlx::query(
            "INSERT INTO downloads (name, hash, status, progress) VALUES ('Movie', 'upload:up-bad', 'completed', 100)",
        )
        .execute(&pool)
        .await
        .unwrap();

        release_upload_session(&pool, dl.last_insert_rowid(), Some("up-bad")).await;

        let (status, reserved) = session_state(&pool, "up-bad").await;
        assert_eq!(status, "failed");
        assert_eq!(reserved, 0, "a dead session must not keep its reservation");
    }

    #[tokio::test]
    async fn release_ignores_torrent_backed_imports_and_final_sessions() {
        let pool = pool().await;
        // A torrent-backed import has no session at all: None must be a no-op.
        seed_upload_session(&pool, "up-other", 7).await;
        release_upload_session(&pool, 1, None).await;
        let (status, reserved) = session_state(&pool, "up-other").await;
        assert_eq!(status, "importing");
        assert_eq!(reserved, 7);

        // A session the client already cancelled must not be resurrected.
        sqlx::query("UPDATE upload_sessions SET status = 'cancelled', reserved_bytes = 0 WHERE id = 'up-other'")
            .execute(&pool)
            .await
            .unwrap();
        release_upload_session(&pool, 1, Some("up-other")).await;
        let (status, reserved) = session_state(&pool, "up-other").await;
        assert_eq!(status, "cancelled");
        assert_eq!(reserved, 0);
    }
}
