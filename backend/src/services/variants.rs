//! Lower-resolution variant conversion tasks ("convert to smaller quality").
//!
//! A variant is an additional video rendition inside an already-finalised HLS
//! package. Audio/subtitle groups are shared with the original, so only the
//! video stream is re-encoded. Jobs reuse the process-control plumbing
//! (`TaskProcesses`) of import jobs: pause/resume/cancel act on the FFmpeg
//! process group, and recovery after a backend restart marks stale work as
//! interrupted instead of leaving it running forever.

use crate::error::{ApiError, ApiResult};
use crate::services::ffprobe;
use crate::services::import_jobs::{TaskControl, TaskKind};
use crate::services::settings;
use crate::services::streaming;
use crate::state::AppState;
use futures::FutureExt;
use serde::Serialize;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Global throttle for FFmpeg encode jobs. It is intentionally decoupled from
/// the per-job state so the runtime `max_concurrent` setting is honoured
/// without maintaining N semaphores.
static RUNNING_ENCODES: AtomicUsize = AtomicUsize::new(0);

struct EncodeSlot;
impl Drop for EncodeSlot {
    fn drop(&mut self) {
        RUNNING_ENCODES.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Serialize)]
pub struct VariantJobView {
    pub id: i64,
    pub media_type: String,
    pub media_id: String,
    pub height: u32,
    pub status: String,
    pub phase: Option<String>,
    pub progress: f64,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// For episode jobs: the owning series (null for films).
    pub series_id: Option<String>,
    pub series_title: Option<String>,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub duration_seconds: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VariantView {
    pub dir: String,
    pub label: String,
    pub height: Option<u32>,
    pub width: Option<u32>,
    pub bandwidth: u64,
    pub is_original: bool,
}

const ORIGINAL_BANDWIDTH: u64 = 5_000_000;

fn estimate_bandwidth(height: u32) -> u64 {
    match height {
        h if h >= 1080 => 5_000_000,
        h if h >= 720 => 2_800_000,
        h if h >= 480 => 1_500_000,
        _ => 800_000,
    }
}

struct PreparedMeta {
    hls: PathBuf,
    width: Option<u32>,
    height: Option<u32>,
}

async fn prepared_meta(state: &Arc<AppState>, media_type: &str, media_id: &str) -> ApiResult<PreparedMeta> {
    let row = sqlx::query(
        "SELECT hls_path, width, height FROM prepared_media WHERE media_type = ?1 AND media_id = ?2",
    )
    .bind(media_type)
    .bind(media_id)
    .fetch_optional(&state.pool)
    .await?;
    let row = row.ok_or(ApiError::NotFound)?;
    let hls: String = sqlx::Row::get(&row, 0);
    let width: Option<u32> = sqlx::Row::get(&row, 1);
    let height: Option<u32> = sqlx::Row::get(&row, 2);
    let hls_dir = crate::services::storage::owned_path(&state.data_dir, &hls)
        .ok_or(ApiError::NotFound)?;
    if !hls_dir.join("index.m3u8").is_file() {
        return Err(ApiError::NotFound);
    }
    Ok(PreparedMeta { hls: hls_dir, width, height })
}

/// List available renditions of a media item: the original + any generated
/// lower-resolution variants.
pub async fn list_variants(
    state: &Arc<AppState>,
    media_type: &str,
    media_id: &str,
) -> ApiResult<Vec<VariantView>> {
    let meta = prepared_meta(state, media_type, media_id).await?;
    let mut out = vec![VariantView {
        dir: "video".into(),
        label: "Original".into(),
        height: meta.height,
        width: meta.width,
        bandwidth: ORIGINAL_BANDWIDTH,
        is_original: true,
    }];
    let rows = sqlx::query_as::<_, (String, String, Option<u32>, Option<u32>, i64)>(
        "SELECT dir, label, height, width, bandwidth FROM prepared_variants
         WHERE media_type = ?1 AND media_id = ?2 ORDER BY height ASC",
    )
    .bind(media_type)
    .bind(media_id)
    .fetch_all(&state.pool)
    .await?;
    for (dir, label, height, width, bandwidth) in rows {
        out.push(VariantView {
            dir,
            label,
            height,
            width,
            bandwidth: bandwidth as u64,
            is_original: false,
        });
    }
    Ok(out)
}

fn row_to_job(row: sqlx::sqlite::SqliteRow) -> VariantJobView {
    use sqlx::Row;
    VariantJobView {
        id: row.get("id"),
        media_type: row.get("media_type"),
        media_id: row.get("media_id"),
        height: row.get("height"),
        status: row.get("status"),
        phase: row.get("phase"),
        progress: row.get("progress"),
        error: row.get("error"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
        series_id: row.get("series_id"),
        series_title: row.get("series_title"),
        season_number: row.get("season_number"),
        episode_number: row.get("episode_number"),
        duration_seconds: row.get("duration_seconds"),
    }
}

/// Cancel live conversion workers for media rows that are about to be
/// deleted.
///
/// A running encode writes into the media's HLS package; if the package
/// disappears first, the worker recreates it as an orphan directory (and its
/// `.partial` staging folder survives). Best-effort: a job that already
/// finished or was removed from the registry needs no cancel.
pub async fn cancel_active_variants(
    state: &Arc<AppState>,
    media_type: &str,
    media_ids: &[String],
) {
    if media_ids.is_empty() {
        return;
    }
    let sql = format!(
        "SELECT id FROM variant_jobs WHERE media_type = ? AND status IN ('queued','running','paused') AND media_id IN ({})",
        crate::utils::in_placeholders(media_ids.len())
    );
    let mut query = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(media_type);
    for id in media_ids {
        query = query.bind(id);
    }
    let ids: Vec<i64> = query.fetch_all(&state.pool).await.unwrap_or_default();
    for job_id in ids {
        if let Some(control) = state.task_processes.get(crate::services::import_jobs::TaskKind::Variant, job_id) {
            let _ = control.cancel();
        }
    }
}

/// Create a lower-resolution conversion job for every episode of a series.
/// Episodes that already have the target variant or an active conversion are
/// skipped. Returns how many jobs were created.
pub async fn start_series_conversion(
    state: &Arc<AppState>,
    series_id: &str,
    height: u32,
) -> ApiResult<usize> {
    let episodes: Vec<String> = sqlx::query_scalar(
        "SELECT e.id FROM episodes e JOIN seasons s ON s.id = e.season_id WHERE s.series_id = ?1",
    )
    .bind(series_id)
    .fetch_all(&state.pool)
    .await?;
    if episodes.is_empty() {
        return Err(ApiError::NotFound);
    }
    let mut created = 0usize;
    for ep in episodes {
        if start_conversion(state, "episode", &ep, height).await.is_ok() {
            created += 1;
        }
    }
    Ok(created)
}

pub async fn list_jobs(pool: &SqlitePool) -> ApiResult<Vec<VariantJobView>> {
    let rows = sqlx::query(
        "SELECT vj.id, vj.media_type, vj.media_id, vj.height, vj.status, vj.phase, vj.progress,
                vj.error, vj.created_at, vj.updated_at,
                r.id AS series_id, r.title AS series_title, s.number AS season_number,
                e.number AS episode_number, e.duration_seconds
         FROM variant_jobs vj
         LEFT JOIN episodes e ON vj.media_type = 'episode' AND e.id = vj.media_id
         LEFT JOIN seasons s ON s.id = e.season_id
         LEFT JOIN series r ON r.id = s.series_id
         ORDER BY vj.updated_at DESC LIMIT 200",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(row_to_job).collect())
}

pub async fn get_job(pool: &SqlitePool, id: i64) -> ApiResult<VariantJobView> {
    let row = sqlx::query(
        "SELECT vj.id, vj.media_type, vj.media_id, vj.height, vj.status, vj.phase, vj.progress,
                vj.error, vj.created_at, vj.updated_at,
                r.id AS series_id, r.title AS series_title, s.number AS season_number,
                e.number AS episode_number, e.duration_seconds
         FROM variant_jobs vj
         LEFT JOIN episodes e ON vj.media_type = 'episode' AND e.id = vj.media_id
         LEFT JOIN seasons s ON s.id = e.season_id
         LEFT JOIN series r ON r.id = s.series_id
         WHERE vj.id = ?1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let row = row.ok_or(ApiError::NotFound)?;
    Ok(row_to_job(row))
}

/// Wait until the number of running FFmpeg encodes is below the configured cap.
/// Honors pause (idle wait) and cancel (returns an error).
async fn acquire_encode_slot(
    pool: &SqlitePool,
    defaults: &crate::config::Config,
    control: &Arc<TaskControl>,
) -> ApiResult<EncodeSlot> {
    loop {
        let cap = settings::transcoding(pool, defaults).await?.max_concurrent.max(1);
        if RUNNING_ENCODES.load(Ordering::Relaxed) < cap {
            break;
        }
        control.wait_ready().await?;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    RUNNING_ENCODES.fetch_add(1, Ordering::Relaxed);
    Ok(EncodeSlot)
}

/// Kick off a lower-resolution conversion. Returns the new job id; the encode
/// runs in a spawned task.
pub async fn start_conversion(
    state: &Arc<AppState>,
    media_type: &str,
    media_id: &str,
    height: u32,
) -> ApiResult<i64> {
    if !matches!(height, 360 | 480 | 720 | 1080) {
        return Err(ApiError::bad_request("Unsupported target resolution"));
    }
    let source = streaming::resolve_source_path(state, media_type, media_id).await?;
    let probe = ffprobe::probe(&state.config.ffprobe_path, &source).await?;
    let src_h = probe.height.unwrap_or(0);
    if src_h == 0 || height >= src_h {
        return Err(ApiError::bad_request(
            "Target resolution must be lower than the source height",
        ));
    }
    // The item must already have a prepared package to attach a variant to.
    let meta = prepared_meta(state, media_type, media_id).await?;

    // Compare-and-set: two concurrent POSTs must not both pass the checks
    // above and enqueue the same height — the workers would share one
    // `.variant_{h}.partial` staging folder and overwrite each other's
    // output. A single INSERT … WHERE NOT EXISTS is atomic under SQLite's
    // writer lock; zero rows affected means one of the two guards hit.
    let res = sqlx::query(
        "INSERT INTO variant_jobs (media_type, media_id, height, status, phase)
         SELECT ?1, ?2, ?3, 'queued', 'queued'
         WHERE NOT EXISTS (
             SELECT 1 FROM prepared_variants
             WHERE media_type = ?1 AND media_id = ?2 AND height = ?3
         )
         AND NOT EXISTS (
             SELECT 1 FROM variant_jobs
             WHERE media_type = ?1 AND media_id = ?2 AND height = ?3
               AND status IN ('queued','running','paused')
         )",
    )
    .bind(media_type)
    .bind(media_id)
    .bind(height as i64)
    .execute(&state.pool)
    .await?;
    if res.rows_affected() == 0 {
        let dup: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM prepared_variants WHERE media_type=?1 AND media_id=?2 AND height=?3",
        )
        .bind(media_type)
        .bind(media_id)
        .bind(height as i64)
        .fetch_one(&state.pool)
        .await?;
        if dup > 0 {
            return Err(ApiError::Conflict("A variant at this resolution already exists".into()));
        }
        return Err(ApiError::Conflict(
            "A conversion for this resolution is already in progress".into(),
        ));
    }
    let job_id = res.last_insert_rowid();

    let control = state.task_processes.begin(TaskKind::Variant, job_id);
    let st = state.clone();
    let hls = meta.hls.clone();
    let src_w = probe.width.unwrap_or(0);
    // A panic inside the encoder must never leave the job "running" forever
    // or leak its registry entry (same guard as import jobs).
    tokio::spawn(async move {
        let body = async {
            let slot = match acquire_encode_slot(&st.pool, &st.config, &control).await {
                Ok(s) => s,
                Err(_) => {
                    state_cancelled(&st, job_id).await;
                    st.task_processes.finish(TaskKind::Variant, job_id);
                    return;
                }
            };
            let _ = sqlx::query(
                "UPDATE variant_jobs SET status='running', phase='encoding', updated_at=datetime('now') WHERE id=?1",
            )
            .bind(job_id)
            .execute(&st.pool)
            .await;

            let tmp = hls.join(format!(".variant_{height}.partial"));
            let target = hls.join(format!("video_{height}p"));
            let _ = tokio::fs::remove_dir_all(&tmp).await;

            let pool2 = st.pool.clone();
            let ctl2 = control.clone();
            let progress_cb = move |_secs: f64, pct: Option<f64>| -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
                if let Some(p) = pct {
                    let pool = pool2.clone();
                    Box::pin(async move {
                        let _ = sqlx::query(
                            "UPDATE variant_jobs SET progress=?1, phase='encoding', updated_at=datetime('now') WHERE id=?2",
                        )
                        .bind((p / 100.0).clamp(0.0, 1.0))
                        .bind(job_id)
                        .execute(&pool)
                        .await;
                    })
                } else {
                    Box::pin(async {})
                }
            };

            let threads = settings::get_i64(&st.pool, settings::KEY_FFMPEG_THREADS).await.unwrap_or(None);
            let (preset, crf) = settings::ffmpeg_encode_params(&st.pool).await
                .unwrap_or_else(|_| ("veryfast".into(), "22".into()));
            // `transcode=true` sends the rendition to the external service.
            let prep_cfg = crate::services::prep::PrepConfig {
                ffprobe: &st.config.ffprobe_path,
                ffmpeg: &st.config.ffmpeg_path,
                video_encoder: &st.config.video_encoder,
                transcoder: st.config.transcoder.enabled.then_some(&st.transcoder),
            };
            let result = crate::services::prep::prepare_variant(
                &prep_cfg,
                &st.data_dir,
                &source,
                &tmp,
                &probe,
                height,
                &preset,
                &crf,
                threads,
                Some(&ctl2),
                progress_cb,
            )
            .await;

            if control.cancelled() {
                let _ = tokio::fs::remove_dir_all(&tmp).await;
                state_cancelled(&st, job_id).await;
                st.task_processes.finish(TaskKind::Variant, job_id);
                drop(slot);
                return;
            }

            match result {
                Ok(()) => {
                    let _ = tokio::fs::remove_dir_all(&target).await;
                    match tokio::fs::rename(&tmp, &target).await {
                        Ok(()) => {
                            let width = if src_w > 0 && src_h > 0 {
                                ((src_w as u64 * height as u64) / src_h as u64 / 2 * 2) as u32
                            } else {
                                0
                            };
                            let bandwidth = estimate_bandwidth(height);
                            let _ = sqlx::query(
                                "INSERT INTO prepared_variants (media_type, media_id, dir, label, height, width, bandwidth)
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            )
                            .bind(st_media_type(&st, job_id).await)
                            .bind(st_media_id(&st, job_id).await)
                            .bind(format!("video_{height}p"))
                            .bind(format!("{height}p"))
                            .bind(height as i64)
                            .bind(width as i64)
                            .bind(bandwidth as i64)
                            .execute(&st.pool)
                            .await;
                            let _ = rebuild_master(&st, job_id).await;
                            let _ = sqlx::query(
                                "UPDATE variant_jobs SET status='completed', phase='completed', progress=1, error=NULL, updated_at=datetime('now') WHERE id=?1",
                            )
                            .bind(job_id)
                            .execute(&st.pool)
                            .await;
                        }
                        Err(e) => {
                            let _ = tokio::fs::remove_dir_all(&target).await;
                            let _ = sqlx::query(
                                "UPDATE variant_jobs SET status='failed', phase='failed', error=?1, updated_at=datetime('now') WHERE id=?2",
                            )
                            .bind(e.to_string())
                            .bind(job_id)
                            .execute(&st.pool)
                            .await;
                        }
                    }
                }
                Err(e) => {
                    let _ = tokio::fs::remove_dir_all(&tmp).await;
                    let _ = sqlx::query(
                        "UPDATE variant_jobs SET status='failed', phase='failed', error=?1, updated_at=datetime('now') WHERE id=?2",
                    )
                    .bind(e.to_string())
                    .bind(job_id)
                    .execute(&st.pool)
                    .await;
                }
            }
            st.task_processes.finish(TaskKind::Variant, job_id);
            drop(slot);
        };
        if let Err(panic) = std::panic::AssertUnwindSafe(body).catch_unwind().await {
            tracing::error!(job = job_id, "variant task panicked: {}", crate::services::import_jobs::panic_message(panic));
            // Only fail the row when it still claims to be alive: a cancel
            // that raced the panic must keep its terminal state.
            let _ = sqlx::query(
                "UPDATE variant_jobs SET status='failed', phase='failed', error='variant task panicked', updated_at=datetime('now')
                 WHERE id=?1 AND status IN ('queued','running','paused')",
            )
            .bind(job_id)
            .execute(&st.pool)
            .await;
            st.task_processes.finish(TaskKind::Variant, job_id);
        }
    });

    Ok(job_id)
}

async fn st_media_type(state: &AppState, job_id: i64) -> String {
    sqlx::query_scalar("SELECT media_type FROM variant_jobs WHERE id=?1")
        .bind(job_id)
        .fetch_one(&state.pool)
        .await
        .unwrap_or_default()
}

async fn st_media_id(state: &AppState, job_id: i64) -> String {
    sqlx::query_scalar("SELECT media_id FROM variant_jobs WHERE id=?1")
        .bind(job_id)
        .fetch_one(&state.pool)
        .await
        .unwrap_or_default()
}

async fn state_cancelled(state: &AppState, job_id: i64) {
    let _ = sqlx::query(
        "UPDATE variant_jobs SET status='cancelled', phase='cancelled', error=NULL, updated_at=datetime('now') WHERE id=?1",
    )
    .bind(job_id)
    .execute(&state.pool)
    .await;
}

/// Rebuild the master playlist from the materialised renditions. Audio and
/// subtitle `EXT-X-MEDIA` lines are preserved verbatim from the previous
/// master so titles/languages/default flags survive.
async fn rebuild_master(state: &Arc<AppState>, job_id: i64) -> ApiResult<()> {
    let media_type = st_media_type(state, job_id).await;
    let media_id = st_media_id(state, job_id).await;
    let meta = prepared_meta(state, &media_type, &media_id).await?;
    let hls = &meta.hls;

    let mut media_lines: Vec<String> = Vec::new();
    if let Ok(old) = tokio::fs::read_to_string(hls.join("index.m3u8")).await {
        for line in old.lines() {
            if line.starts_with("#EXT-X-MEDIA:") {
                media_lines.push(line.to_string());
            }
        }
    }

    let variants = list_variants(state, &media_type, &media_id).await?;
    let has_audio = has_group(hls, "audio_");
    let has_subs = has_group(hls, "subs_");

    let mut s = String::from("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-INDEPENDENT-SEGMENTS\n");
    for l in &media_lines {
        s.push_str(l);
        s.push('\n');
    }
    for v in &variants {
        let mut tag = format!("#EXT-X-STREAM-INF:BANDWIDTH={}", v.bandwidth);
        if let (Some(w), Some(h)) = (v.width, v.height) {
            tag.push_str(&format!(",RESOLUTION={w}x{h}"));
        }
        tag.push_str(&format!(",NAME=\"{}\"", v.label));
        if has_audio {
            tag.push_str(",AUDIO=\"audio\"");
        }
        if has_subs {
            tag.push_str(",SUBTITLES=\"subs\"");
        }
        s.push_str(&tag);
        s.push('\n');
        s.push_str(&format!("{}/index.m3u8\n", v.dir));
    }
    tokio::fs::write(hls.join("index.m3u8"), s).await?;
    Ok(())
}

fn has_group(hls: &Path, prefix: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(hls) else { return false };
    entries.flatten().any(|e| e.file_name().to_string_lossy().starts_with(prefix))
}

/// A backend restart cannot resume a child FFmpeg safely. Mark stale active
/// conversion work as interrupted instead of leaving it perpetually running.
pub async fn recover_after_restart(pool: &SqlitePool) -> ApiResult<()> {
    sqlx::query(
        "UPDATE variant_jobs SET status='failed', phase='interrupted',
                error='Interrupted by backend restart; re-run the conversion', updated_at=datetime('now')
         WHERE status IN ('queued','running','paused')",
    )
    .execute(pool)
    .await?;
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
        let res = sqlx::query(
            "INSERT INTO variant_jobs (media_type, media_id, height, status) VALUES ('film','m1',480,'running')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let id = res.last_insert_rowid();

        let view = get_job(&pool, id).await.expect("job");
        assert_eq!(view.media_type, "film");
        assert_eq!(view.height, 480);
        assert_eq!(view.status, "running");

        let jobs = list_jobs(&pool).await.expect("list");
        assert_eq!(jobs.len(), 1);
    }

    #[tokio::test]
    async fn recovery_interrupts_active_jobs() {
        let pool = pool().await;
        for status in ["queued", "running", "paused"] {
            sqlx::query(
                "INSERT INTO variant_jobs (media_type, media_id, height, status) VALUES ('episode','e1',720,?1)",
            )
            .bind(status)
            .execute(&pool)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO variant_jobs (media_type, media_id, height, status) VALUES ('film','m2',480,'completed')",
        )
        .execute(&pool)
        .await
        .unwrap();

        recover_after_restart(&pool).await.expect("recover");
        let failed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM variant_jobs WHERE status='failed' AND phase='interrupted'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(failed, 3);
        let completed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM variant_jobs WHERE status='completed'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(completed, 1);
    }

    #[tokio::test]
    async fn bandwidth_ladder_is_monotonic() {
        assert!(estimate_bandwidth(1080) > estimate_bandwidth(720));
        assert!(estimate_bandwidth(720) > estimate_bandwidth(480));
    }
}
