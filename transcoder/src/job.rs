//! A single playback session: playlists, on-demand segment encoding, cache and
//! lifecycle.
//!
//! Segments are encoded only when a player asks for them. This is what makes
//! "start instantly + seek anywhere" possible without producing a full copy of
//! the film: the playlist is a synthetic VOD timeline, and every segment is an
//! independent H.264/AAC chunk starting on a keyframe. A forward seek simply
//! encodes the segment at the requested position; a backward seek re-encodes a
//! segment that was evicted from the cache.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore};

use crate::config::Config;
use zef_media::prep::{nvenc_preset, ENCODER_NVENC};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct AudioSpec {
    /// Global FFmpeg stream index (`0:N`), so the correct track is mapped.
    pub index: u32,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub default: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct SubtitleSpec {
    pub index: u32,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub forced: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateJob {
    /// Stable backend-chosen id. Repeating a request with the same id must
    /// reuse the running session so a page refresh never restarts FFmpeg.
    pub id: String,
    pub source_url: String,
    /// Full media duration in seconds (the playlist is a VOD timeline).
    pub duration: f64,
    /// Display size of the source (rotation and SAR already applied).
    pub width: u32,
    pub height: u32,
    /// Cap for the encoded height. 0 means "source height" (never upscaled).
    #[serde(default)]
    pub max_height: u32,
    #[serde(default)]
    pub audio: Vec<AudioSpec>,
    #[serde(default)]
    pub subtitles: Vec<SubtitleSpec>,
    #[serde(default)]
    pub frame_rate: Option<f64>,
}

impl CreateJob {
    /// Reuse an existing session only when it would produce the same stream.
    pub fn compatible_with(&self, job: &Job) -> bool {
        self.id == job.id
            && self.source_url == job.source_url
            && self.audio == job.audio
            && self.subtitles == job.subtitles
            && (self.duration - job.duration).abs() < 0.5
            && self.width == job.src_w
            && self.height == job.src_h
            && self.max_height == job.max_height
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum MediaKind {
    Video,
    Audio(usize),
    Subs(usize),
}

#[derive(Debug)]
pub enum JobError {
    NotFound(String),
    BadRequest(String),
    Capacity(String),
    Failed(String),
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JobError::NotFound(m)
            | JobError::BadRequest(m)
            | JobError::Capacity(m)
            | JobError::Failed(m) => write!(f, "{m}"),
        }
    }
}

struct SegmentEntry {
    size: u64,
    last_used: Instant,
}

#[derive(Default)]
struct RuntimeCache {
    segments: HashMap<String, SegmentEntry>,
    total_bytes: u64,
    /// One lock per output path: concurrent HLS segment requests for the same
    /// chunk coalesce into a single FFmpeg run.
    locks: HashMap<String, Arc<AsyncMutex<()>>>,
}

pub struct Job {
    pub id: String,
    pub source_url: String,
    pub duration: f64,
    segment_seconds: f64,
    seg_count: u64,
    durations: Vec<f64>,
    pub src_w: u32,
    pub src_h: u32,
    pub max_height: u32,
    pub out_w: u32,
    pub out_h: u32,
    pub audio: Vec<AudioSpec>,
    pub subtitles: Vec<SubtitleSpec>,
    frame_rate: Option<f64>,
    cache_bytes_limit: u64,
    pub dir: PathBuf,
    pub created: Instant,
    last_access: Mutex<Instant>,
    cache: Mutex<RuntimeCache>,
    stop: tokio::sync::watch::Sender<bool>,
    /// Keeps a slot of `max_jobs` for the whole session.
    _slot: OwnedSemaphorePermit,
}

/// Even, aspect-preserving output dimensions, capped and never upscaled.
pub fn target_dimensions(src_w: u32, src_h: u32, max_height: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (0, 0);
    }
    let cap = if max_height == 0 {
        src_h
    } else {
        max_height.min(src_h).max(2)
    };
    let factor = cap as f64 / src_h as f64;
    let mut w = (src_w as f64 * factor).round() as u32;
    let mut h = cap;
    w = ((w / 2) * 2).max(2);
    h = ((h / 2) * 2).max(2);
    (w, h)
}

fn advertised_bandwidth(height: u32) -> u64 {
    match height {
        h if h <= 360 => 900_000,
        h if h <= 480 => 1_600_000,
        h if h <= 720 => 3_000_000,
        h if h <= 1080 => 5_500_000,
        _ => 14_000_000,
    }
}

fn escape(s: &str) -> String {
    s.replace('"', "'")
        .replace(['\n', '\r'], " ")
        .trim()
        .to_string()
}

fn stream_label(spec: &AudioSpec, n: usize) -> String {
    if !spec.title.trim().is_empty() {
        escape(&spec.title)
    } else if !spec.language.trim().is_empty() && spec.language != "und" {
        format!("{} ({})", spec.language.to_uppercase(), n + 1)
    } else {
        format!("Аудио {}", n + 1)
    }
}

fn subtitle_label(spec: &SubtitleSpec, n: usize) -> String {
    if !spec.title.trim().is_empty() {
        escape(&spec.title)
    } else if !spec.language.trim().is_empty() && spec.language != "und" {
        spec.language.to_uppercase()
    } else {
        format!("Субтитры {}", n + 1)
    }
}

/// Split the timeline into segments whose durations sum to the media
/// duration. A trailing fragment shorter than 0.05 s is folded into the last
/// segment; otherwise it becomes a real (short) segment. This avoids
/// micro-segments such as 0.004 s at the end of a film, which players reject.
fn segment_durations(duration: f64, segment: f64) -> Vec<f64> {
    let duration = duration.max(0.05);
    let segment = segment.max(0.05);
    let full = (duration / segment).floor() as usize;
    let remainder = duration - full as f64 * segment;
    let mut out = vec![segment; full];
    if remainder > 0.05 {
        out.push(remainder);
    }
    // A sub-50 ms tail is intentionally dropped: emitting a 4 ms segment
    // makes HLS players fail the whole playlist, and the missing fraction of
    // a frame is imperceptible.
    if out.is_empty() {
        out.push(duration);
    }
    out
}

fn media_playlist(durations: &[f64]) -> String {
    let target = durations
        .iter()
        .cloned()
        .fold(0.0_f64, f64::max)
        .ceil()
        .max(1.0) as u64;
    let mut out = format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-TARGETDURATION:{target}\n"
    );
    out.push_str("#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-INDEPENDENT-SEGMENTS\n");
    for (i, len) in durations.iter().enumerate() {
        out.push_str(&format!("#EXTINF:{len:.3},\nseg_{i:05}.ts\n"));
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out
}

fn subtitle_playlist(duration: f64) -> String {
    format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{}\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXTINF:{:.3},\ntrack.vtt\n#EXT-X-ENDLIST\n",
        duration.ceil().max(1.0) as u64,
        duration.max(0.001)
    )
}

impl Job {
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        req: &CreateJob,
        cfg: &Config,
        slot: OwnedSemaphorePermit,
    ) -> Result<Arc<Job>, JobError> {
        if req.duration < 0.5 || req.duration > 48.0 * 3600.0 || !req.duration.is_finite() {
            return Err(JobError::BadRequest("invalid media duration".into()));
        }
        if req.width == 0 || req.height == 0 || req.width > 8192 || req.height > 8192 {
            return Err(JobError::BadRequest("invalid source dimensions".into()));
        }
        let (out_w, out_h) = target_dimensions(req.width, req.height, req.max_height);
        let durations = segment_durations(req.duration, cfg.segment_seconds);
        let seg_count = durations.len() as u64;

        let dir = cfg.work_dir.join(&req.id);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("video"))
            .map_err(|e| JobError::Failed(format!("cannot create job dir: {e}")))?;

        let (stop_tx, _) = tokio::sync::watch::channel(false);
        let job = Arc::new(Job {
            id: req.id.clone(),
            source_url: req.source_url.clone(),
            duration: req.duration,
            segment_seconds: cfg.segment_seconds,
            seg_count,
            durations,
            src_w: req.width,
            src_h: req.height,
            max_height: req.max_height,
            out_w,
            out_h,
            audio: req.audio.clone(),
            subtitles: req.subtitles.clone(),
            frame_rate: req.frame_rate,
            cache_bytes_limit: cfg.job_cache_bytes.max(32 * 1024 * 1024),
            dir,
            created: Instant::now(),
            last_access: Mutex::new(Instant::now()),
            cache: Mutex::new(RuntimeCache::default()),
            stop: stop_tx,
            _slot: slot,
        });

        job.write_playlists()
            .map_err(|e| JobError::Failed(format!("cannot write playlists: {e}")))?;
        Ok(job)
    }

    fn write_playlists(&self) -> std::io::Result<()> {
        let default_audio = self
            .audio
            .iter()
            .position(|a| a.default)
            .or(if self.audio.is_empty() { None } else { Some(0) });
        // Subtitles are opt-in: only an explicitly flagged default track is
        // shown automatically. Audio still falls back to the first track,
        // otherwise playback would start silent.
        let default_sub = self.subtitles.iter().position(|s| s.default);

        let mut master = String::from("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-INDEPENDENT-SEGMENTS\n");
        for (n, spec) in self.audio.iter().enumerate() {
            master.push_str(&format!(
                "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"{}\",LANGUAGE=\"{}\",DEFAULT={},AUTOSELECT=YES,URI=\"audio_{n}/index.m3u8\"\n",
                stream_label(spec, n),
                escape(&spec.language),
                if default_audio == Some(n) { "YES" } else { "NO" }
            ));
        }
        for (n, spec) in self.subtitles.iter().enumerate() {
            master.push_str(&format!(
                "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"{}\",LANGUAGE=\"{}\",DEFAULT={},AUTOSELECT=YES,FORCED={},URI=\"subs_{n}/index.m3u8\"\n",
                subtitle_label(spec, n),
                escape(&spec.language),
                if default_sub == Some(n) { "YES" } else { "NO" },
                if spec.forced { "YES" } else { "NO" }
            ));
        }
        let mut stream_inf = format!(
            "#EXT-X-STREAM-INF:BANDWIDTH={},RESOLUTION={}x{}",
            advertised_bandwidth(self.out_h),
            self.out_w,
            self.out_h
        );
        if let Some(fps) = self.frame_rate.filter(|f| *f > 1.0 && *f < 240.0) {
            stream_inf.push_str(&format!(",FRAME-RATE={fps:.3}"));
        }
        if !self.audio.is_empty() {
            stream_inf.push_str(",AUDIO=\"audio\"");
        }
        if !self.subtitles.is_empty() {
            stream_inf.push_str(",SUBTITLES=\"subs\"");
        }
        master.push_str(&stream_inf);
        master.push_str("\nvideo/index.m3u8\n");

        std::fs::write(self.dir.join("master.m3u8"), master)?;
        std::fs::write(
            self.dir.join("video/index.m3u8"),
            media_playlist(&self.durations),
        )?;
        for (n, _) in self.audio.iter().enumerate() {
            let d = self.dir.join(format!("audio_{n}"));
            std::fs::create_dir_all(&d)?;
            std::fs::write(d.join("index.m3u8"), media_playlist(&self.durations))?;
        }
        for (n, _) in self.subtitles.iter().enumerate() {
            let d = self.dir.join(format!("subs_{n}"));
            std::fs::create_dir_all(&d)?;
            std::fs::write(d.join("index.m3u8"), subtitle_playlist(self.duration))?;
        }
        Ok(())
    }

    pub fn touch(&self) {
        if let Ok(mut t) = self.last_access.lock() {
            *t = Instant::now();
        }
    }

    pub fn idle_for(&self) -> Duration {
        self.last_access
            .lock()
            .map(|t| t.elapsed())
            .unwrap_or_default()
    }

    pub fn seconds(&self) -> f64 {
        self.duration
    }

    pub fn stop(&self) {
        let _ = self.stop.send(true);
    }

    pub fn subscribe_stop(&self) -> tokio::sync::watch::Receiver<bool> {
        self.stop.subscribe()
    }

    fn parse_media(&self, rel: &str) -> Result<(MediaKind, &'static str), JobError> {
        let (dir, file) = rel
            .split_once('/')
            .ok_or_else(|| JobError::NotFound("unknown stream path".into()))?;
        if dir.contains("..") || file.contains('/') || file.contains("..") {
            return Err(JobError::BadRequest("invalid stream path".into()));
        }
        let kind = if dir == "video" {
            MediaKind::Video
        } else if let Some(n) = dir.strip_prefix("audio_") {
            let n: usize = n
                .parse()
                .map_err(|_| JobError::NotFound("unknown audio rendition".into()))?;
            if n >= self.audio.len() {
                return Err(JobError::NotFound("unknown audio rendition".into()));
            }
            MediaKind::Audio(n)
        } else if let Some(n) = dir.strip_prefix("subs_") {
            let n: usize = n
                .parse()
                .map_err(|_| JobError::NotFound("unknown subtitle rendition".into()))?;
            if n >= self.subtitles.len() {
                return Err(JobError::NotFound("unknown subtitle rendition".into()));
            }
            MediaKind::Subs(n)
        } else {
            return Err(JobError::NotFound("unknown rendition".into()));
        };

        let expected = match (kind, file) {
            (MediaKind::Video | MediaKind::Audio(_), "index.m3u8") => "index.m3u8",
            (MediaKind::Video | MediaKind::Audio(_), f) if is_segment_name(f) => "segment",
            (MediaKind::Subs(_), "index.m3u8") => "index.m3u8",
            (MediaKind::Subs(_), "track.vtt") => "track.vtt",
            _ => return Err(JobError::NotFound("unknown stream file".into())),
        };
        Ok((kind, expected))
    }

    fn segment_index(&self, file: &str) -> Result<u64, JobError> {
        let digits = file
            .strip_prefix("seg_")
            .and_then(|f| f.strip_suffix(".ts"))
            .ok_or_else(|| JobError::NotFound("unknown segment".into()))?;
        if digits.len() != 5 || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(JobError::NotFound("unknown segment".into()));
        }
        let n: u64 = digits
            .parse()
            .map_err(|_| JobError::NotFound("unknown segment".into()))?;
        if n >= self.seg_count {
            return Err(JobError::NotFound("segment outside the stream".into()));
        }
        Ok(n)
    }

    /// Serve a playlist, segment or subtitle file, generating it when needed.
    pub async fn serve(
        self: &Arc<Self>,
        rel: &str,
        cfg: &Config,
        encode_slots: &Arc<Semaphore>,
    ) -> Result<(PathBuf, &'static str), JobError> {
        self.touch();
        let (kind, expected) = self.parse_media(rel)?;
        let path = self.dir.join(rel);
        match (kind, expected) {
            (_, "index.m3u8") => {
                if !path.is_file() {
                    self.write_playlists()
                        .map_err(|e| JobError::Failed(format!("playlist write failed: {e}")))?;
                }
                Ok((path, "application/vnd.apple.mpegurl"))
            }
            (MediaKind::Subs(_), "track.vtt") => {
                self.ensure_subtitle(rel, &path, cfg, encode_slots).await?;
                Ok((path, "text/vtt; charset=utf-8"))
            }
            (MediaKind::Video | MediaKind::Audio(_), "segment") => {
                let n = self.segment_index(rel.rsplit('/').next().unwrap_or_default())?;
                self.ensure_segment(rel, &path, n, cfg, encode_slots)
                    .await?;
                Ok((path, "video/mp2t"))
            }
            _ => Err(JobError::NotFound("unknown stream file".into())),
        }
    }

    async fn ensure_segment(
        self: &Arc<Self>,
        rel: &str,
        path: &Path,
        index: u64,
        cfg: &Config,
        encode_slots: &Arc<Semaphore>,
    ) -> Result<(), JobError> {
        if path.is_file() {
            self.mark_used(rel, path);
            return Ok(());
        }
        let lock = self.lock_for(rel);
        let _guard = lock.lock().await;
        // Another request may have produced the file while we queued.
        if path.is_file() {
            self.mark_used(rel, path);
            return Ok(());
        }

        let _permit = encode_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| JobError::Capacity("transcoder is shutting down".into()))?;

        let kind = match self.parse_media(rel) {
            Ok((MediaKind::Video, _)) => MediaKind::Video,
            Ok((MediaKind::Audio(n), _)) => MediaKind::Audio(n),
            _ => return Err(JobError::NotFound("unknown rendition".into())),
        };
        let start = index as f64 * self.segment_seconds;
        let tmp = path.with_extension("part.ts");
        let _ = tokio::fs::remove_file(&tmp).await;

        let mut cmd = Command::new(&cfg.ffmpeg);
        cmd.arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .arg("-nostdin")
            .arg("-y")
            .arg("-reconnect")
            .arg("1")
            .arg("-reconnect_streamed")
            .arg("1")
            .arg("-reconnect_delay_max")
            .arg("5")
            .arg("-rw_timeout")
            .arg((cfg.encode_timeout.as_micros() as u64).to_string())
            .arg("-ss")
            .arg(format!("{start:.3}"))
            .arg("-i")
            .arg(&self.source_url)
            .arg("-t")
            .arg(format!("{:.3}", self.segment_seconds));

        match kind {
            MediaKind::Video => {
                cmd.arg("-map").arg("0:v:0").arg("-an");
                let fps = self.frame_rate.unwrap_or(30.0).clamp(1.0, 240.0);
                let keyint = (fps * self.segment_seconds).round().max(1.0) as u64;
                cmd.arg("-vf")
                    .arg(format!(
                        "scale={}:{}:flags=lanczos,setsar=1,format=yuv420p",
                        self.out_w, self.out_h
                    ));
                if cfg.video_encoder == ENCODER_NVENC {
                    // NVENC: constant-quality VBR, fixed one-segment GOP.
                    // `-forced-idr 1` is required — by default the encoder
                    // flags non-IDR frames as keyframes and every seek across
                    // a segment boundary then stalls on a broken GOP.
                    cmd.arg("-c:v")
                        .arg("h264_nvenc")
                        .arg("-preset")
                        .arg(nvenc_preset(&cfg.preset))
                        .arg("-rc")
                        .arg("vbr")
                        .arg("-cq")
                        .arg(&cfg.crf)
                        .arg("-profile:v")
                        .arg("high")
                        .arg("-g")
                        .arg(keyint.to_string())
                        .arg("-forced-idr")
                        .arg("1")
                        .arg("-no-scenecut")
                        .arg("1");
                } else {
                    cmd.arg("-c:v")
                        .arg("libx264")
                        .arg("-preset")
                        .arg(&cfg.preset)
                        .arg("-crf")
                        .arg(&cfg.crf)
                        .arg("-profile:v")
                        .arg("high")
                        .arg("-g")
                        .arg(keyint.to_string())
                        .arg("-keyint_min")
                        .arg(keyint.to_string())
                        .arg("-sc_threshold")
                        .arg("0")
                        .arg("-force_key_frames")
                        .arg("0");
                }
            }
            MediaKind::Audio(n) => {
                let spec = &self.audio[n];
                cmd.arg("-map")
                    .arg(format!("0:{}", spec.index))
                    .arg("-vn")
                    .arg("-sn")
                    .arg("-dn")
                    .arg("-c:a")
                    .arg("aac")
                    .arg("-b:a")
                    .arg(&cfg.audio_bitrate)
                    .arg("-ac")
                    .arg("2");
            }
            MediaKind::Subs(_) => return Err(JobError::NotFound("not a segment".into())),
        }

        // Align this segment with its position on the VOD timeline. Without
        // it every independently encoded segment starts at PTS ~0, which
        // makes MSE overwrite the same buffered range and seek stalls.
        cmd.arg("-output_ts_offset")
            .arg(format!("{start:.3}"))
            .arg("-max_muxing_queue_size")
            .arg("4096")
            .arg("-mpegts_flags")
            .arg("+resend_headers")
            .arg("-muxdelay")
            .arg("0")
            .arg("-muxpreload")
            .arg("0")
            .arg("-f")
            .arg("mpegts")
            .arg(&tmp);

        let output = run_with_timeout(cmd, cfg.encode_timeout, self.subscribe_stop()).await?;
        if !output.status.success() {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(JobError::Failed(format!(
                "ffmpeg failed for {rel}: {}",
                tail(&output.stderr)
            )));
        }
        tokio::fs::rename(&tmp, path)
            .await
            .map_err(|e| JobError::Failed(format!("cannot publish segment: {e}")))?;
        self.mark_used(rel, path);
        self.evict_if_needed(rel);
        Ok(())
    }

    async fn ensure_subtitle(
        self: &Arc<Self>,
        rel: &str,
        path: &Path,
        cfg: &Config,
        encode_slots: &Arc<Semaphore>,
    ) -> Result<(), JobError> {
        if path.is_file() {
            self.mark_used(rel, path);
            return Ok(());
        }
        let lock = self.lock_for(rel);
        let _guard = lock.lock().await;
        if path.is_file() {
            self.mark_used(rel, path);
            return Ok(());
        }
        let _permit = encode_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| JobError::Capacity("transcoder is shutting down".into()))?;

        let (MediaKind::Subs(n), _) = self.parse_media(rel)? else {
            return Err(JobError::NotFound("not a subtitle rendition".into()));
        };
        let tmp = path.with_extension("part.vtt");
        let _ = tokio::fs::remove_file(&tmp).await;
        let mut cmd = Command::new(&cfg.ffmpeg);
        cmd.arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .arg("-nostdin")
            .arg("-y")
            .arg("-reconnect")
            .arg("1")
            .arg("-reconnect_streamed")
            .arg("1")
            .arg("-reconnect_delay_max")
            .arg("5")
            .arg("-rw_timeout")
            .arg((cfg.encode_timeout.as_micros() as u64).to_string())
            .arg("-i")
            .arg(&self.source_url)
            .arg("-map")
            .arg(format!("0:{}", self.subtitles[n].index))
            .arg("-c:s")
            .arg("webvtt")
            .arg("-f")
            .arg("webvtt")
            .arg(&tmp);

        let output = run_with_timeout(cmd, cfg.encode_timeout, self.subscribe_stop()).await?;
        if !output.status.success() {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(JobError::Failed(format!(
                "subtitle extraction failed: {}",
                tail(&output.stderr)
            )));
        }
        tokio::fs::rename(&tmp, path)
            .await
            .map_err(|e| JobError::Failed(format!("cannot publish subtitles: {e}")))?;
        self.mark_used(rel, path);
        Ok(())
    }

    fn lock_for(&self, rel: &str) -> Arc<AsyncMutex<()>> {
        let mut cache = self.cache.lock().expect("job cache mutex");
        cache
            .locks
            .entry(rel.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    fn mark_used(&self, rel: &str, path: &Path) {
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let mut cache = self.cache.lock().expect("job cache mutex");
        if let Some(entry) = cache.segments.get_mut(rel) {
            entry.last_used = Instant::now();
            entry.size = size;
        } else {
            cache.segments.insert(
                rel.to_string(),
                SegmentEntry {
                    size,
                    last_used: Instant::now(),
                },
            );
            cache.total_bytes = cache.total_bytes.saturating_add(size);
        }
    }

    /// Keep a bounded per-session disk cache. Old segments are re-encoded if
    /// the viewer seeks back; the segment being requested right now is never
    /// evicted.
    fn evict_if_needed(&self, keep: &str) {
        let mut cache = self.cache.lock().expect("job cache mutex");
        let limit = self.cache_limit();
        if cache.total_bytes <= limit {
            return;
        }
        let mut entries: Vec<(String, Instant, u64)> = cache
            .segments
            .iter()
            .filter(|(rel, _)| rel.as_str() != keep)
            .map(|(rel, e)| (rel.clone(), e.last_used, e.size))
            .collect();
        entries.sort_by_key(|(_, at, _)| *at);
        for (rel, _, size) in entries {
            if cache.total_bytes <= limit {
                break;
            }
            let path = self.dir.join(&rel);
            if std::fs::remove_file(&path).is_ok() {
                cache.total_bytes = cache.total_bytes.saturating_sub(size);
                cache.segments.remove(&rel);
            }
        }
    }

    fn cache_limit(&self) -> u64 {
        self.cache_bytes_limit
    }

    pub fn status(&self, cfg: &Config) -> serde_json::Value {
        let cache = self.cache.lock().expect("job cache mutex");
        serde_json::json!({
            "id": self.id,
            "state": "running",
            "source_url": redact_url(&self.source_url),
            "duration_seconds": self.duration,
            "resolution": format!("{}x{}", self.out_w, self.out_h),
            "source_resolution": format!("{}x{}", self.src_w, self.src_h),
            "max_height": self.max_height,
            "audio_tracks": self.audio.len(),
            "subtitle_tracks": self.subtitles.len(),
            "age_secs": self.created.elapsed().as_secs(),
            "idle_secs": self.idle_for().as_secs(),
            "cached_segments": cache.segments.len(),
            "cached_bytes": cache.total_bytes,
            "idle_timeout_secs": cfg.idle.as_secs(),
        })
    }
}

fn is_segment_name(file: &str) -> bool {
    file.starts_with("seg_") && file.ends_with(".ts") && file.len() == "seg_00000.ts".len()
}

/// Do not leak the source capability token through a status endpoint.
fn redact_url(url: &str) -> String {
    match url.split_once('?') {
        Some((base, _)) => format!("{base}?…"),
        None => url.to_string(),
    }
}

fn tail(bytes: &[u8]) -> String {
    let skip = bytes.len().saturating_sub(2000);
    sanitize_tokens(&String::from_utf8_lossy(&bytes[skip..]))
}

/// FFmpeg echoes the input URL in some errors. The URL carries the backend's
/// capability token, so scrub `token=...` before it reaches logs or the API.
fn sanitize_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("token=") {
        out.push_str(&rest[..pos + "token=".len()]);
        rest = &rest[pos + "token=".len()..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '&' | '"' | '\'' | ')' | ']'))
            .unwrap_or(rest.len());
        out.push('…');
        rest = &rest[end..];
    }
    out.push_str(rest);
    out.trim().to_string()
}

async fn run_with_timeout(
    mut cmd: Command,
    timeout: Duration,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> Result<std::process::Output, JobError> {
    cmd.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| JobError::Failed(format!("ffmpeg spawn failed: {e}")))?;

    // `stderr` must be drained while the process runs, otherwise a verbose
    // FFmpeg can fill the pipe and stall forever.
    let stderr_task = child.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            buf
        })
    });

    let wait = async {
        let status = child.wait().await;
        let stderr = match stderr_task {
            Some(task) => task.await.unwrap_or_default(),
            None => Vec::new(),
        };
        status.map(|s| (s, stderr))
    };

    let result = tokio::select! {
        r = tokio::time::timeout(timeout, wait) => r,
        _ = stop.changed() => {
            // Dropping the timed future drops (and `kill_on_drop` kills) the
            // FFmpeg child.
            return Err(JobError::Failed("transcode session stopped".into()));
        }
    };

    match result {
        Ok(Ok((status, stderr))) => Ok(std::process::Output {
            status,
            stdout: Vec::new(),
            stderr,
        }),
        Ok(Err(e)) => Err(JobError::Failed(format!("ffmpeg wait failed: {e}"))),
        Err(_) => Err(JobError::Failed("ffmpeg timed out".into())),
    }
}

/// Remove everything inside a job directory and the directory itself.
pub fn remove_job_dir(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_are_even_capped_and_never_upscaled() {
        assert_eq!(target_dimensions(3840, 1600, 1080), (2592, 1080));
        assert_eq!(target_dimensions(1920, 1080, 0), (1920, 1080));
        assert_eq!(target_dimensions(640, 360, 1080), (640, 360));
        assert_eq!(target_dimensions(1079, 1919, 1080), (606, 1080));
    }

    #[test]
    fn media_playlist_covers_the_whole_duration() {
        let d = segment_durations(13.0, 6.0);
        assert_eq!(d, vec![6.0, 6.0, 1.0]);
        let p = media_playlist(&d);
        assert!(p.contains("#EXTINF:6.000,\nseg_00000.ts"));
        assert!(p.contains("#EXTINF:6.000,\nseg_00001.ts"));
        assert!(p.contains("#EXTINF:1.000,\nseg_00002.ts"));
        assert!(p.ends_with("#EXT-X-ENDLIST\n"));
    }

    #[test]
    fn trailing_micro_fragment_is_dropped() {
        // 12.004 s at 4 s => three 4 s segments, never a 4 ms segment.
        assert_eq!(segment_durations(12.004, 4.0), vec![4.0, 4.0, 4.0]);
        // A real remainder stays its own segment with an honest EXTINF.
        let d = segment_durations(12.4, 4.0);
        assert_eq!(d.len(), 4);
        assert!((d[3] - 0.4).abs() < 1e-6);
        assert!(media_playlist(&d).contains("#EXT-X-TARGETDURATION:4"));
    }

    #[test]
    fn segment_names_are_strict() {
        assert!(is_segment_name("seg_00042.ts"));
        assert!(!is_segment_name("seg_42.ts"));
        assert!(!is_segment_name("seg_0042.ts.bak"));
    }

    #[test]
    fn capability_tokens_are_scrubbed_from_ffmpeg_output() {
        let log = "Error opening input: http://backend:4040/api/internal/source/film/x?token=secret value";
        assert!(!sanitize_tokens(log).contains("secret"));
        assert!(sanitize_tokens(log).contains("token=…"));
    }

    #[test]
    fn source_url_is_redacted_in_status() {
        assert_eq!(
            redact_url("http://backend:4040/api/internal/source/film/x?token=secret"),
            "http://backend:4040/api/internal/source/film/x?…"
        );
    }
}
