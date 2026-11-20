//! Video delivery: source resolution, available qualities, and HLS manifests.

use crate::error::{ApiError, ApiResult};
use crate::services::ffprobe::MediaProbe;
use crate::services::media;
use crate::state::AppState;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, serde::Serialize)]
pub struct QualityOption {
    pub label: String,
    pub height: Option<u32>,
    pub copy: bool,
    pub bandwidth: u64,
}

/// Resolve a media reference to an absolute source file path.
pub async fn resolve_source_path(
    state: &Arc<AppState>,
    media_type: &str,
    media_id: &str,
) -> ApiResult<PathBuf> {
    let rel = match media_type {
        "film" => {
            let f = media::get_film_row(&state.pool, media_id).await?;
            f.ok_or(ApiError::NotFound)?.file_path
        }
        "episode" => {
            let e = media::get_episode_row(&state.pool, media_id).await?;
            e.ok_or(ApiError::NotFound)?.file_path
        }
        _ => return Err(ApiError::bad_request("unknown media type")),
    };
    let path = state.data_dir.join(rel);
    if !path.exists() {
        return Err(ApiError::NotFound);
    }
    Ok(path)
}

/// Media key used to namespace transcode cache directories.
pub fn media_key(media_type: &str, media_id: &str) -> String {
    format!("{media_type}_{media_id}")
}

fn is_browser_compatible(probe: &MediaProbe) -> bool {
    let v = probe.video_codec.as_deref().unwrap_or("");
    let a = probe.audio_codec.as_deref().unwrap_or("");
    let container = probe.container.as_deref().unwrap_or("");
    let video_ok = v.eq_ignore_ascii_case("h264") || v.eq_ignore_ascii_case("avc1");
    let audio_ok = a.eq_ignore_ascii_case("aac") || a.eq_ignore_ascii_case("mp3");
    let container_ok = container.contains("mp4") || container.contains("mov") || container.contains("webm");
    video_ok && audio_ok && container_ok
}

/// Compute the quality ladder for a source probe.
pub fn available_qualities(probe: &MediaProbe, transcoding_enabled: bool, max_resolution: u32) -> Vec<QualityOption> {
    let height = probe.height.unwrap_or(1080);
    let mut out: Vec<QualityOption> = Vec::new();

    // Original direct stream only if browser compatible; otherwise offer a
    // transcoded variant at source resolution.
    if is_browser_compatible(probe) {
        let bw = estimate_bandwidth(height, probe.video_codec.as_deref());
        out.push(QualityOption {
            label: "Original".into(),
            height: Some(height),
            copy: true,
            bandwidth: bw.max(4000) * 1000,
        });
    } else if transcoding_enabled {
        // Offer a transcode variant at the source resolution to keep parity.
        let bw = estimate_bandwidth(height, probe.video_codec.as_deref());
        out.push(QualityOption {
            label: format!("{}p", height.min(1080)),
            height: Some(height.min(1080)),
            copy: false,
            bandwidth: bw.max(4000) * 1000,
        });
    }

    if !transcoding_enabled {
        return out;
    }
    for (h, label) in crate::services::transcoding::quality_ladder(height.min(max_resolution)) {
        let bw = estimate_bandwidth(h, probe.video_codec.as_deref());
        out.push(QualityOption {
            label: label.to_string(),
            height: Some(h),
            copy: false,
            bandwidth: bw * 1000,
        });
    }
    out
}

fn estimate_bandwidth(height: u32, _codec: Option<&str>) -> u64 {
    match height {
        h if h >= 2160 => 20000,
        h if h >= 1080 => 9000,
        h if h >= 720 => 5000,
        h if h >= 480 => 2800,
        _ => 1600,
    }
}

