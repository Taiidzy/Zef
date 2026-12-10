//! Media probing using FFprobe.
//!
//! The types double as the wire format between the backend and the
//! transcoder service: the backend probes a file and sends the result along
//! with a preparation job, so every field must be serde-compatible.

use crate::error::MediaError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamInfo {
    #[serde(default)]
    pub index: u32,
    #[serde(default)]
    pub codec_name: Option<String>,
    #[serde(default)]
    pub codec_type: String,
    /// Channel count of an audio stream.
    #[serde(default)]
    pub channels: Option<u32>,
    /// Channel layout as FFprobe reports it ("stereo", "5.1(side)", …).
    #[serde(default)]
    pub channel_layout: Option<String>,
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
    /// Pixel aspect ratio, e.g. "1:1" or "4:3". Non-square pixels must not
    /// be mistaken for the display aspect ratio.
    #[serde(default)]
    pub sample_aspect_ratio: Option<String>,
    /// Rotation is reported here by modern FFmpeg (phones, action cameras).
    #[serde(default)]
    pub side_data_list: Option<Vec<SideData>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SideData {
    /// Rotation in degrees, counter-clockwise. FFmpeg reports e.g. -90.
    #[serde(default)]
    pub rotation: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Disposition {
    #[serde(default)] pub default: i32,
    #[serde(default)] pub forced: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormatInfo {
    #[serde(default)]
    pub format_name: Option<String>,
    // ffprobe emits duration as a JSON string; accept it as such.
    #[serde(default)]
    pub duration: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeOutput {
    #[serde(default)]
    pub streams: Vec<StreamInfo>,
    pub format: Option<FormatInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaProbe {
    pub duration: Option<f64>,
    /// Coded frame size as reported by FFprobe.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Size the viewer actually sees: sample-aspect-ratio corrected and
    /// rotation applied. This is the only size suitable for the player,
    /// thumbnails and HLS manifests.
    pub display_width: Option<u32>,
    pub display_height: Option<u32>,
    /// Rotation metadata in degrees (0 when absent).
    #[allow(dead_code)]
    pub rotation: f64,
    /// Sample aspect ratio as a number (1.0 when square pixels).
    #[allow(dead_code)]
    pub sample_aspect_ratio: f64,
    #[allow(dead_code)]
    pub video_codec: Option<String>,
    #[allow(dead_code)]
    pub audio_codec: Option<String>,
    pub container: Option<String>,
    /// Full stream inventory. Import decisions must never be based on a file
    /// extension or only the first audio stream.
    pub streams: Vec<StreamInfo>,
}

pub async fn probe(ffprobe: &str, path: &std::path::Path) -> Result<MediaProbe, MediaError> {
    // A wedged FFprobe (broken file, stalled network mount) must not hang
    // the caller forever: imports hold the global import permit, so one
    // hung probe would stall every later import. `kill_on_drop` terminates
    // the child when the timeout fires.
    let mut command = tokio::process::Command::new(ffprobe);
    command
        .arg("-v")
        .arg("error")
        .arg("-print_format")
        .arg("json")
        .arg("-show_streams")
        .arg("-show_format")
        .arg(path)
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(30), command.output())
        .await
        .map_err(|_| {
            MediaError::External(format!("ffprobe timed out after 30s: {}", path.display()))
        })?
        .map_err(|e| MediaError::External(format!("ffprobe failed to run: {e}")))?;

    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr).to_string();
        return Err(MediaError::External(format!("ffprobe error: {msg}")));
    }

    let parsed: ProbeOutput = serde_json::from_slice(&output.stdout)
        .map_err(|e| MediaError::External(format!("ffprobe parse error: {e}")))?;

    let video = parsed.streams.iter().find(|s| s.codec_type == "video");
    let audio = parsed.streams.iter().find(|s| s.codec_type == "audio");
    let rotation = video.map(rotation_degrees).unwrap_or(0.0);
    let sample_aspect_ratio = video.map(sample_aspect_ratio).unwrap_or(1.0);
    let (display_width, display_height) = video
        .map(display_dimensions)
        .map(|(w, h)| (Some(w), Some(h)))
        .unwrap_or((None, None));

    Ok(MediaProbe {
        duration: parsed
            .format
            .as_ref()
            .and_then(|f| f.duration.as_ref())
            .and_then(|s| s.parse().ok()),
        width: video.and_then(|v| v.width),
        height: video.and_then(|v| v.height),
        display_width,
        display_height,
        rotation,
        sample_aspect_ratio,
        video_codec: video.and_then(|v| v.codec_name.clone()),
        audio_codec: audio.and_then(|a| a.codec_name.clone()),
        container: parsed.format.as_ref().and_then(|f| f.format_name.clone()),
        streams: parsed.streams,
    })
}

/// Parse an FFprobe ratio such as "1:1", "4:3" or "0:1" (unknown).
pub fn ratio(value: &str) -> f64 {
    let mut parts = value.split(':');
    let num: f64 = parts.next().unwrap_or("1").trim().parse().unwrap_or(1.0);
    let den: f64 = parts.next().unwrap_or("1").trim().parse().unwrap_or(1.0);
    if num > 0.0 && den > 0.0 { num / den } else { 1.0 }
}

/// Rotation applied by the decoder/player. FFprobe can report it either in
/// the display matrix side data or, on older files, in a `rotate` tag.
pub fn rotation_degrees(stream: &StreamInfo) -> f64 {
    let from_side_data = stream
        .side_data_list
        .as_ref()
        .and_then(|list| list.iter().find_map(|s| s.rotation));
    let from_tag = stream
        .tags
        .as_ref()
        .and_then(|t| t.get("rotate").or_else(|| t.get("Rotate")))
        .and_then(|v| v.trim().parse::<f64>().ok());
    let raw = from_side_data.or(from_tag).unwrap_or(0.0);
    normalize_rotation(raw)
}

/// Normalise any rotation to [0, 360).
pub fn normalize_rotation(deg: f64) -> f64 {
    let mut r = deg % 360.0;
    if r < 0.0 {
        r += 360.0;
    }
    if (r - 360.0).abs() < 0.01 { 0.0 } else { r }
}

pub fn sample_aspect_ratio(stream: &StreamInfo) -> f64 {
    stream
        .sample_aspect_ratio
        .as_deref()
        .map(ratio)
        .filter(|v| (*v - 1.0).abs() > 0.001)
        .unwrap_or(1.0)
}

/// The frame size seen by a human: SAR-corrected and rotation-applied.
///
/// A phone clip stored as 1920x1080 with `rotation=-90` is shown as
/// 1080x1920; treating it as 1920x1080 is what makes a player letterbox it
/// into a corner. The same is true for anamorphic DVD rips (SAR 4:3).
pub fn display_dimensions(stream: &StreamInfo) -> (u32, u32) {
    let coded_w = stream.width.unwrap_or(0);
    let coded_h = stream.height.unwrap_or(0);
    if coded_w == 0 || coded_h == 0 {
        return (coded_w, coded_h);
    }
    let sar = sample_aspect_ratio(stream);
    let square_w = ((coded_w as f64) * sar).round().max(1.0) as u32;
    let (w, h) = if (normalize_rotation(rotation_degrees(stream)) - 90.0).abs() < 0.5
        || (normalize_rotation(rotation_degrees(stream)) - 270.0).abs() < 0.5
    {
        (coded_h, square_w)
    } else {
        (square_w, coded_h)
    };
    (w.max(1), h.max(1))
}

/// Even dimensions for H.264/YUV420p output, never larger than the source
/// (no artificial upscaling) and capped at `max_height`.
pub fn scaled_dimensions(display_w: u32, display_h: u32, max_height: u32) -> (u32, u32) {
    if display_w == 0 || display_h == 0 {
        return (0, 0);
    }
    let cap = max_height.max(2) as f64;
    let factor = (cap / display_h as f64).min(1.0);
    let mut w = (display_w as f64 * factor).round() as u32;
    let mut h = (display_h as f64 * factor).round() as u32;
    // Keep both dimensions even for yuv420p / H.264.
    w = ((w / 2) * 2).max(2);
    h = ((h / 2) * 2).max(2);
    (w, h)
}

impl MediaProbe {
    pub fn videos(&self) -> impl Iterator<Item = &StreamInfo> { self.streams.iter().filter(|s| s.codec_type == "video") }
    pub fn audios(&self) -> impl Iterator<Item = &StreamInfo> { self.streams.iter().filter(|s| s.codec_type == "audio") }
    pub fn subtitles(&self) -> impl Iterator<Item = &StreamInfo> { self.streams.iter().filter(|s| s.codec_type == "subtitle") }
}
