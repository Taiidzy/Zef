//! Media probing using FFprobe.

use crate::error::{ApiError, ApiResult};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct StreamInfo {
    #[serde(default)]
    pub index: u32,
    #[serde(default)]
    pub codec_name: Option<String>,
    #[serde(default)]
    pub codec_type: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    #[allow(dead_code)]
    pub profile: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub level: Option<u32>,
    #[serde(default)]
    pub pix_fmt: Option<String>,
    #[serde(default)]
    pub bits_per_raw_sample: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub r_frame_rate: Option<String>,
    #[serde(default)]
    pub tags: Option<std::collections::HashMap<String, String>>,
    #[serde(default)]
    pub disposition: Option<Disposition>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Disposition {
    #[serde(default)] pub default: i32,
    #[serde(default)] pub forced: i32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FormatInfo {
    #[serde(default)]
    pub format_name: Option<String>,
    // ffprobe emits duration as a JSON string; accept it as such.
    #[serde(default)]
    pub duration: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProbeOutput {
    #[serde(default)]
    pub streams: Vec<StreamInfo>,
    pub format: Option<FormatInfo>,
}

#[derive(Debug, Clone)]
pub struct MediaProbe {
    pub duration: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub container: Option<String>,
    /// Full stream inventory. Import decisions must never be based on a file
    /// extension or only the first audio stream.
    pub streams: Vec<StreamInfo>,
}

pub async fn probe(ffprobe: &str, path: &std::path::Path) -> ApiResult<MediaProbe> {
    let output = tokio::process::Command::new(ffprobe)
        .arg("-v")
        .arg("error")
        .arg("-print_format")
        .arg("json")
        .arg("-show_streams")
        .arg("-show_format")
        .arg(path)
        .output()
        .await
        .map_err(|e| ApiError::External(format!("ffprobe failed to run: {e}")))?;

    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr).to_string();
        return Err(ApiError::External(format!("ffprobe error: {msg}")));
    }

    let parsed: ProbeOutput = serde_json::from_slice(&output.stdout)
        .map_err(|e| ApiError::External(format!("ffprobe parse error: {e}")))?;

    let video = parsed.streams.iter().find(|s| s.codec_type == "video");
    let audio = parsed.streams.iter().find(|s| s.codec_type == "audio");

    Ok(MediaProbe {
        duration: parsed
            .format
            .as_ref()
            .and_then(|f| f.duration.as_ref())
            .and_then(|s| s.parse().ok()),
        width: video.and_then(|v| v.width),
        height: video.and_then(|v| v.height),
        video_codec: video.and_then(|v| v.codec_name.clone()),
        audio_codec: audio.and_then(|a| a.codec_name.clone()),
        container: parsed.format.as_ref().and_then(|f| f.format_name.clone()),
        streams: parsed.streams,
    })
}

impl MediaProbe {
    pub fn videos(&self) -> impl Iterator<Item = &StreamInfo> { self.streams.iter().filter(|s| s.codec_type == "video") }
    pub fn audios(&self) -> impl Iterator<Item = &StreamInfo> { self.streams.iter().filter(|s| s.codec_type == "audio") }
    pub fn subtitles(&self) -> impl Iterator<Item = &StreamInfo> { self.streams.iter().filter(|s| s.codec_type == "subtitle") }
}
