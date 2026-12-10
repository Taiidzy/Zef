//! Configuration for the Zef transcoder service.
//!
//! The service is deliberately configured only through the environment so it
//! can run as a standalone process, container, or on another machine.

use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Config {
    /// Bind address, e.g. `0.0.0.0:4041` when the backend is on another host,
    /// `127.0.0.1:4041` for a strictly local service.
    pub addr: String,
    /// Root directory for per-job HLS output.
    pub work_dir: PathBuf,
    pub ffmpeg: String,
    /// Kill an encoder that has not been asked for a segment for this long.
    pub idle: Duration,
    /// Maximum number of simultaneous playback sessions.
    pub max_jobs: usize,
    /// Maximum number of simultaneous FFmpeg processes across all sessions.
    pub max_encodes: usize,
    /// HLS segment length in seconds.
    pub segment_seconds: f64,
    /// Per-encode watchdog. A 6 s segment must never take minutes.
    pub encode_timeout: Duration,
    pub preset: String,
    pub crf: String,
    /// Requested video encoder: `auto`, `libx264` or `h264_nvenc`.
    /// [`Config::resolve_encoder`] replaces `auto` (and a GPU encoder that
    /// turns out to be unusable) with the effective encoder at startup.
    pub video_encoder: String,
    pub audio_bitrate: String,
    /// Per-session on-disk segment cache, in bytes.
    pub job_cache_bytes: u64,
    /// Optional shared secret. When set, every endpoint except `/healthz`
    /// requires `Authorization: Bearer <token>` or `X-Transcoder-Token`.
    pub token: Option<String>,
}

fn env_any(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| {
        std::env::var(k)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    })
}

impl Config {
    pub fn from_env() -> Self {
        let num = |key: &str, default: u64| -> u64 {
            std::env::var(key)
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(default)
        };
        let segment_seconds = std::env::var("TRANSCODER_SEGMENT_SECONDS")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| (2.0..=12.0).contains(v))
            .unwrap_or(6.0);

        Self {
            addr: env_any(&["TRANSCODER_ADDR"]).unwrap_or_else(|| "0.0.0.0:4041".into()),
            work_dir: PathBuf::from(
                env_any(&["TRANSCODER_WORK_DIR"]).unwrap_or_else(|| "transcode-cache".into()),
            ),
            ffmpeg: env_any(&["TRANSCODER_FFMPEG"]).unwrap_or_else(|| "ffmpeg".into()),
            idle: Duration::from_secs(num("TRANSCODER_IDLE_SECONDS", 120).max(15)),
            max_jobs: num("TRANSCODER_MAX_JOBS", 4).clamp(1, 64) as usize,
            max_encodes: num("TRANSCODER_MAX_CONCURRENT_ENCODES", 3).clamp(1, 64) as usize,
            segment_seconds,
            encode_timeout: Duration::from_secs(
                num("TRANSCODER_ENCODE_TIMEOUT_SECONDS", 180).max(20),
            ),
            preset: env_any(&["TRANSCODER_PRESET"]).unwrap_or_else(|| "veryfast".into()),
            crf: env_any(&["TRANSCODER_CRF"]).unwrap_or_else(|| "23".into()),
            video_encoder: env_any(&["TRANSCODER_VIDEO_ENCODER"]).unwrap_or_else(|| "auto".into()),
            audio_bitrate: env_any(&["TRANSCODER_AUDIO_BITRATE"]).unwrap_or_else(|| "160k".into()),
            job_cache_bytes: num("TRANSCODER_JOB_CACHE_MB", 2048) * 1024 * 1024,
            token: env_any(&["TRANSCODER_TOKEN"]),
        }
    }

    /// Replace the requested encoder with one FFmpeg can actually use here.
    ///
    /// `auto` probes NVENC; an explicit `h264_nvenc` is probed as well and
    /// silently downgraded to CPU with a warning — a GPU that is missing
    /// (container without a device, driver mismatch) must degrade into slow
    /// encodes, never into failing imports and unplayable sessions.
    pub async fn resolve_encoder(&mut self) {
        use zef_media::prep::{encoder_available, ENCODER_NVENC, ENCODER_X264};
        let requested = self.video_encoder.clone();
        if requested == ENCODER_X264 {
            return;
        }
        if encoder_available(&self.ffmpeg, ENCODER_NVENC).await {
            self.video_encoder = ENCODER_NVENC.into();
            tracing::info!("video encoder: {ENCODER_NVENC} (requested: {requested})");
        } else {
            self.video_encoder = ENCODER_X264.into();
            tracing::warn!(
                "{requested} requested but NVENC is not usable here; falling back to {ENCODER_X264}"
            );
        }
    }
}
