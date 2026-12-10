//! Import-time static VOD HLS preparation.
//!
//! Thin backend shim over the shared [`zef_media::prep`] pipeline. Local mode
//! (this process runs FFmpeg) and remote mode (the external transcoder runs
//! the identical code) must produce the same package, so the logic itself is
//! shared; this file only adapts the import/variant [`TaskControl`] onto the
//! shared [`PrepControl`] trait and maps errors onto [`ApiError`].

use crate::error::{ApiError, ApiResult};
use crate::services::import_jobs::TaskControl;
use std::path::Path;
use std::sync::Arc;
use zef_media::prep::PrepControl;
use zef_media::probe::MediaProbe;

pub use zef_media::prep::output_dimensions;

#[allow(clippy::too_many_arguments)]
pub async fn prepare_hls<F>(
    ffmpeg: &str,
    source: &Path,
    final_dir: &Path,
    probe: &MediaProbe,
    max_height: u32,
    preset: &str,
    crf: &str,
    encoder: &str,
    threads: Option<i64>,
    control: Option<&Arc<TaskControl>>,
    progress: F,
) -> ApiResult<()>
where
    F: FnMut(f64, Option<f64>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
{
    zef_media::prep::prepare_hls(
        ffmpeg,
        source,
        final_dir,
        probe,
        max_height,
        preset,
        crf,
        encoder,
        threads,
        control.map(|c| &**c as &dyn PrepControl),
        progress,
    )
    .await
    .map_err(ApiError::from)
}

#[allow(clippy::too_many_arguments)]
pub async fn prepare_video_variant<F>(
    ffmpeg: &str,
    source: &Path,
    out_dir: &Path,
    probe: &MediaProbe,
    height: u32,
    preset: &str,
    crf: &str,
    encoder: &str,
    threads: Option<i64>,
    control: Option<&Arc<TaskControl>>,
    progress: F,
) -> ApiResult<()>
where
    F: FnMut(f64, Option<f64>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
{
    zef_media::prep::prepare_video_variant(
        ffmpeg,
        source,
        out_dir,
        probe,
        height,
        preset,
        crf,
        encoder,
        threads,
        control.map(|c| &**c as &dyn PrepControl),
        progress,
    )
    .await
    .map_err(ApiError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::import_jobs::{TaskProcesses, TaskKind};
    use zef_media::MediaError;

    /// A cancelled task control must surface as `MediaError::Cancelled`
    /// through the shared trait, so local and remote runs fail identically.
    #[tokio::test]
    async fn cancelled_control_maps_to_cancelled() {
        let processes = TaskProcesses::default();
        let control = processes.begin(TaskKind::Import, 42);
        control.cancel().expect("signal");
        let err = PrepControl::wait_ready(&*control)
            .await
            .expect_err("cancelled control must not be ready");
        assert!(matches!(err, MediaError::Cancelled));
    }
}
