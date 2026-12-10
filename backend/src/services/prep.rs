//! Preparation of media artifacts: import-time HLS packages and quality
//! variants, run either locally or on the external transcoder service.
//!
//! Routing decision: `transcode=true` (the same master switch that sends
//! playback through the service) sends *every* preparation to the external
//! transcoder. The service pulls the source over the capability-token
//! endpoint, runs the shared `zef-media` pipeline, and the backend downloads
//! the finished artifact file by file (manifest + files — no shared
//! filesystem). When the service is unreachable or rejects the job, the task
//! fails with an actionable error instead of silently falling back: an
//! administrator asked for remote transcoding, and half-remote imports are
//! worse than a visible failure.

use crate::error::{ApiError, ApiResult};
use crate::services::import_jobs::TaskControl;
use crate::services::transcoder::{PrepCreateRequest, Transcoder};
use crate::services::ffprobe::MediaProbe;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// How often the backend polls a running remote job.
const POLL_INTERVAL: Duration = Duration::from_millis(750);
/// Consecutive status failures tolerated before the task fails (a single
/// dropped packet must not kill an hour-long import).
const MAX_STATUS_FAILURES: u32 = 3;
/// Encode progress occupies the first 90%; the artifact download occupies
/// the last 10%, so the reported percentage never jumps backwards.
const ENCODE_SHARE: f64 = 90.0;

/// Everything the import/variant pipeline needs in order to prepare media.
pub struct PrepConfig<'a> {
    pub ffprobe: &'a str,
    pub ffmpeg: &'a str,
    /// Video encoder for the local branch (`libx264` / `h264_nvenc`).
    /// The external service resolves its own from its environment.
    pub video_encoder: &'a str,
    /// `Some` when preparation must run on the external service
    /// (`transcode=true`); `None` keeps FFmpeg in this process.
    pub transcoder: Option<&'a Transcoder>,
}

#[derive(Clone, Copy)]
enum Kind {
    Package,
    Variant,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Package => "package",
            Kind::Variant => "variant",
        }
    }
}

/// Prepare a full VOD HLS package next to the source file (import path).
#[allow(clippy::too_many_arguments)]
pub async fn prepare_package<F>(
    prep: &PrepConfig<'_>,
    data_dir: &Path,
    source: &Path,
    final_dir: &Path,
    probe: &MediaProbe,
    max_height: u32,
    preset: &str,
    crf: &str,
    threads: Option<i64>,
    control: Option<&Arc<TaskControl>>,
    progress: F,
) -> ApiResult<()>
where
    F: FnMut(f64, Option<f64>) -> Pin<Box<dyn Future<Output = ()> + Send>>,
{
    match prep.transcoder {
        None => {
            crate::services::media::preparer::prepare_hls(
                prep.ffmpeg,
                source,
                final_dir,
                probe,
                max_height,
                preset,
                crf,
                prep.video_encoder,
                threads,
                control,
                progress,
            )
            .await
        }
        Some(t) => {
            prepare_remote(
                t,
                Kind::Package,
                data_dir,
                source,
                final_dir,
                probe,
                max_height,
                0,
                preset,
                crf,
                threads,
                control,
                progress,
            )
            .await
        }
    }
}

/// Encode a single lower-resolution rendition (conversion path).
#[allow(clippy::too_many_arguments)]
pub async fn prepare_variant<F>(
    prep: &PrepConfig<'_>,
    data_dir: &Path,
    source: &Path,
    out_dir: &Path,
    probe: &MediaProbe,
    height: u32,
    preset: &str,
    crf: &str,
    threads: Option<i64>,
    control: Option<&Arc<TaskControl>>,
    progress: F,
) -> ApiResult<()>
where
    F: FnMut(f64, Option<f64>) -> Pin<Box<dyn Future<Output = ()> + Send>>,
{
    match prep.transcoder {
        None => {
            crate::services::media::preparer::prepare_video_variant(
                prep.ffmpeg,
                source,
                out_dir,
                probe,
                height,
                preset,
                crf,
                prep.video_encoder,
                threads,
                control,
                progress,
            )
            .await
        }
        Some(t) => {
            prepare_remote(
                t,
                Kind::Variant,
                data_dir,
                source,
                out_dir,
                probe,
                0,
                height,
                preset,
                crf,
                threads,
                control,
                progress,
            )
            .await
        }
    }
}

/// A manifest entry must be a plain relative path: absolute paths, `..` and
/// leading `.` are refused even though our own service produced the list
/// (a compromised or version-skewed peer must not read arbitrary files).
fn valid_manifest_path(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

#[allow(clippy::too_many_arguments)]
async fn prepare_remote<F>(
    t: &Transcoder,
    kind: Kind,
    data_dir: &Path,
    source: &Path,
    out_dir: &Path,
    probe: &MediaProbe,
    max_height: u32,
    height: u32,
    preset: &str,
    crf: &str,
    threads: Option<i64>,
    control: Option<&Arc<TaskControl>>,
    mut progress: F,
) -> ApiResult<()>
where
    F: FnMut(f64, Option<f64>) -> Pin<Box<dyn Future<Output = ()> + Send>>,
{
    t.config
        .validate_for_mode()
        .map_err(|e| ApiError::External(format!("транскодер настроен неверно: {e}")))?;

    // The source must live inside the data directory to become a URL the
    // service is allowed to pull.
    let rel = source.strip_prefix(data_dir).map_err(|_| {
        ApiError::External("файл-источник находится вне каталога данных".into())
    })?;
    let source_url = t
        .config
        .internal_file_url(rel)
        .ok_or_else(|| ApiError::External("некорректный путь к файлу-источнику".into()))?;

    let id = format!("prep-{}", Uuid::new_v4());
    let request = PrepCreateRequest {
        id: &id,
        kind: kind.as_str(),
        source_url: &source_url,
        probe,
        max_height,
        height,
        preset,
        crf,
        threads,
    };
    t.prep_create(&request)
        .await
        .map_err(|e| ApiError::External(e.reason()))?;
    tracing::info!(job = %id, kind = kind.as_str(), "remote preparation started");

    let result = poll_and_download(t, &id, out_dir, control, &mut progress).await;
    // The remote artifact has no further use: on success its files are local
    // already, on failure or cancel nothing may linger on the other machine.
    if let Err(e) = t.prep_delete(&id).await {
        tracing::warn!(job = %id, "cannot delete remote preparation job: {e}");
    }
    result
}

async fn poll_and_download<F>(
    t: &Transcoder,
    id: &str,
    out_dir: &Path,
    control: Option<&Arc<TaskControl>>,
    progress: &mut F,
) -> ApiResult<()>
where
    F: FnMut(f64, Option<f64>) -> Pin<Box<dyn Future<Output = ()> + Send>>,
{
    let mut remote_paused = false;
    let mut failures: u32 = 0;
    let mut tick = tokio::time::interval(POLL_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let status = loop {
        tick.tick().await;

        // Cancellation wins over everything else.
        if control.is_some_and(|c| c.cancelled()) {
            return Err(ApiError::bad_request("Task cancelled"));
        }

        // Forward pause/resume onto the remote encoder.
        let paused = control.is_some_and(|c| c.paused());
        if paused != remote_paused {
            match t.prep_set_paused(id, paused).await {
                Ok(()) => remote_paused = paused,
                Err(e) => tracing::warn!(
                    "cannot {} remote preparation: {e}",
                    if paused { "pause" } else { "resume" }
                ),
            }
        }

        match t.prep_status(id).await {
            Ok(s) => {
                failures = 0;
                match s.state.as_str() {
                    "completed" => break s,
                    "failed" => {
                        return Err(ApiError::External(s.error.unwrap_or_else(|| {
                            "транскодер завершил подготовку с ошибкой".into()
                        })));
                    }
                    "stopped" => {
                        return Err(ApiError::External(
                            "подготовка была остановлена на транскодере".into(),
                        ));
                    }
                    _ => {
                        let pct = (s.progress * ENCODE_SHARE).clamp(0.0, ENCODE_SHARE);
                        progress(0.0, Some(pct)).await;
                    }
                }
            }
            Err(e) => {
                failures += 1;
                if failures >= MAX_STATUS_FAILURES {
                    return Err(ApiError::External(e.reason()));
                }
                tracing::warn!(job = %id, failures, "prep status poll failed: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    };
    let _ = status;

    // ---- download the artifact ------------------------------------------
    let files = t
        .prep_files(id)
        .await
        .map_err(|e| ApiError::External(e.reason()))?;
    let mut total: u64 = 0;
    for f in &files {
        if !valid_manifest_path(&f.path) {
            return Err(ApiError::External(format!(
                "недопустимый путь в манифесте транскодера: {}",
                f.path
            )));
        }
        total = total.saturating_add(f.bytes);
    }

    // Mirror the local pipeline: build into `<out>.partial`, then swap.
    let tmp = PathBuf::from(format!("{}.partial", out_dir.display()));
    if tmp.exists() {
        tokio::fs::remove_dir_all(&tmp).await?;
    }
    tokio::fs::create_dir_all(&tmp).await?;
    // A failed download (transport error, cancelled task, disk full) must
    // not strand the partially downloaded package on disk: the guard frees
    // it on any error return and is disarmed after the successful swap.
    let staging = StagingGuard::new(tmp.clone());

    let mut downloaded: u64 = 0;
    for f in &files {
        if control.is_some_and(|c| c.cancelled()) {
            let _ = tokio::fs::remove_dir_all(&tmp).await;
            return Err(ApiError::bad_request("Task cancelled"));
        }
        let bytes = t
            .prep_file(id, &f.path)
            .await
            .map_err(|e| ApiError::External(e.reason()))?;
        let dest = tmp.join(&f.path);
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&dest, &bytes).await?;
        downloaded = downloaded.saturating_add(bytes.len() as u64);
        let pct = if total > 0 {
            ENCODE_SHARE + 10.0 * (downloaded as f64 / total as f64)
        } else {
            ENCODE_SHARE + 10.0
        };
        progress(0.0, Some(pct.min(100.0))).await;
    }

    if out_dir.exists() {
        tokio::fs::remove_dir_all(out_dir).await?;
    }
    tokio::fs::rename(&tmp, out_dir).await?;
    staging.disarm();
    tracing::info!(job = %id, files = files.len(), "remote artifact downloaded");
    Ok(())
}

/// Frees the `.partial` staging directory when the artifact download fails
/// anywhere after its creation. The synchronous removal inside `Drop` only
/// runs on the error path.
struct StagingGuard {
    path: PathBuf,
    armed: bool,
}

impl StagingGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_paths_must_stay_inside_the_artifact() {
        assert!(valid_manifest_path("index.m3u8"));
        assert!(valid_manifest_path("video/seg_00001.ts"));
        assert!(valid_manifest_path("audio_0/index.m3u8"));
        // Traversal, absolute and dot paths are all refused.
        assert!(!valid_manifest_path("../secret"));
        assert!(!valid_manifest_path("video/../../etc/passwd"));
        assert!(!valid_manifest_path("/etc/passwd"));
        assert!(!valid_manifest_path("./index.m3u8"));
        assert!(!valid_manifest_path(""));
    }
}
