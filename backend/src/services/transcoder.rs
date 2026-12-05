//! Client and session manager for the separate on-the-fly transcoder service.
//!
//! The backend never runs FFmpeg for live playback. It asks the service to
//! create a session, proxies its HLS playlists/segments to the browser, and
//! stops sessions that nobody has watched for a while.
//!
//! Source delivery does not assume a shared filesystem: the backend exposes a
//! capability-token protected, Range-capable endpoint and the service pulls
//! the file over HTTP. That works for a local service and for one on another
//! machine.

use crate::config::TranscoderConfig;
use crate::services::ffprobe::{self, MediaProbe};
use crate::state::AppState;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock};

const HEALTH_TTL: Duration = Duration::from_secs(5);
/// Backend-side idle window. Slightly shorter than the service's own idle
/// timeout so the backend is the one that actively ends a session.
const SESSION_IDLE: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AudioSpec {
    pub index: u32,
    pub language: String,
    pub title: String,
    pub default: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SubtitleSpec {
    pub index: u32,
    pub language: String,
    pub title: String,
    pub default: bool,
    pub forced: bool,
}

#[derive(Debug, Serialize)]
struct CreateJobPayload<'a> {
    id: &'a str,
    source_url: &'a str,
    duration: f64,
    width: u32,
    height: u32,
    max_height: u32,
    audio: &'a [AudioSpec],
    subtitles: &'a [SubtitleSpec],
    frame_rate: Option<f64>,
}

/// Wire types for preparation jobs: an import-time HLS package or a
/// lower-resolution rendition, produced by the service and downloaded back.
#[derive(Debug, Serialize)]
pub struct PrepCreateRequest<'a> {
    pub id: &'a str,
    /// `package` | `variant`.
    pub kind: &'static str,
    pub source_url: &'a str,
    pub probe: &'a MediaProbe,
    pub max_height: u32,
    pub height: u32,
    pub preset: &'a str,
    pub crf: &'a str,
    pub threads: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrepStatus {
    #[allow(dead_code)]
    pub id: String,
    /// `queued` | `running` | `completed` | `failed` | `stopped`.
    pub state: String,
    #[allow(dead_code)]
    pub phase: String,
    /// 0.0 ..= 1.0.
    pub progress: f64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrepFile {
    pub path: String,
    #[allow(dead_code)]
    pub bytes: u64,
}

#[derive(Debug, Clone)]
struct HealthCache {
    checked: Option<Instant>,
    ok: bool,
    detail: String,
    active_jobs: u64,
    max_jobs: u64,
}

impl Default for HealthCache {
    fn default() -> Self {
        Self {
            checked: None,
            ok: false,
            detail: "not checked yet".into(),
            active_jobs: 0,
            max_jobs: 0,
        }
    }
}

#[derive(Debug)]
pub enum TranscodeError {
    Disabled,
    Misconfigured(String),
    Unavailable(String),
    Capacity(String),
    Rejected(String),
}

impl std::fmt::Display for TranscodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.reason())
    }
}

impl TranscodeError {
    pub fn reason(&self) -> String {
        match self {
            TranscodeError::Disabled => "транскодирование отключено (transcode=false)".into(),
            TranscodeError::Misconfigured(m) => format!("транскодер настроен неверно: {m}"),
            TranscodeError::Unavailable(m) => format!("транскодер недоступен: {m}"),
            TranscodeError::Capacity(m) => format!("транскодер занят: {m}"),
            TranscodeError::Rejected(m) => format!("транскодер отклонил запрос: {m}"),
        }
    }
}

pub struct Session {
    pub job_id: String,
    pub key: String,
    pub max_height: u32,
    pub out_w: u32,
    pub out_h: u32,
    pub audio_tracks: usize,
    pub subtitle_tracks: usize,
    last_access: Mutex<Instant>,
}

impl Session {
    pub fn touch(&self) {
        if let Ok(mut at) = self.last_access.try_lock() {
            *at = Instant::now();
        }
    }

    fn idle_for(&self) -> Duration {
        self.last_access
            .try_lock()
            .map(|at| at.elapsed())
            .unwrap_or_default()
    }
}

pub struct Transcoder {
    pub config: TranscoderConfig,
    client: reqwest::Client,
    sessions: RwLock<HashMap<String, Arc<Session>>>,
    health: RwLock<HealthCache>,
    create_guard: Mutex<()>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionView {
    pub job_id: String,
    pub media_key: String,
    pub max_height: u32,
    pub resolution: String,
    pub audio_tracks: usize,
    pub subtitle_tracks: usize,
    pub idle_seconds: u64,
}

impl Transcoder {
    pub fn new(config: TranscoderConfig) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(90))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            config,
            client,
            sessions: RwLock::new(HashMap::new()),
            health: RwLock::new(HealthCache::default()),
            create_guard: Mutex::new(()),
        }
    }

    pub fn mode(&self) -> &'static str {
        self.config.mode()
    }

    fn auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.config.token {
            Some(token) => req.header("Authorization", format!("Bearer {token}")),
            None => req,
        }
    }

    /// Probe the service with a short cache so a dead remote host does not add
    /// seconds to every playback request and does not cause retry storms.
    pub async fn health(&self) -> HealthCacheSnapshot {
        {
            let cache = self.health.read().await;
            if let Some(checked) = cache.checked {
                if checked.elapsed() < HEALTH_TTL {
                    return HealthCacheSnapshot::from_cache(&cache);
                }
            }
        }
        let base = match self.config.base_url() {
            Ok(base) => base,
            Err(e) => {
                let mut cache = self.health.write().await;
                cache.checked = Some(Instant::now());
                cache.ok = false;
                cache.detail = e;
                return HealthCacheSnapshot::from_cache(&cache);
            }
        };
        let result = self
            .auth(self.client.get(format!("{base}/healthz")))
            .send()
            .await;
        let mut cache = self.health.write().await;
        cache.checked = Some(Instant::now());
        match result {
            Ok(resp) if resp.status().is_success() => {
                let body: serde_json::Value = resp.json().await.unwrap_or_default();
                cache.ok = true;
                cache.detail.clear();
                cache.active_jobs = body
                    .get("active_jobs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                cache.max_jobs = body.get("max_jobs").and_then(|v| v.as_u64()).unwrap_or(0);
            }
            Ok(resp) => {
                cache.ok = false;
                cache.detail = format!("HTTP {}", resp.status());
            }
            Err(e) => {
                cache.ok = false;
                cache.detail = e.to_string();
            }
        }
        HealthCacheSnapshot::from_cache(&cache)
    }

    fn stream_specs(probe: &MediaProbe) -> (Vec<AudioSpec>, Vec<SubtitleSpec>) {
        let audio = probe
            .audios()
            .map(|s| AudioSpec {
                index: s.index,
                language: s
                    .tags
                    .as_ref()
                    .and_then(|t| t.get("language"))
                    .cloned()
                    .unwrap_or_else(|| "und".into()),
                title: s
                    .tags
                    .as_ref()
                    .and_then(|t| t.get("title"))
                    .cloned()
                    .unwrap_or_default(),
                default: s
                    .disposition
                    .as_ref()
                    .map(|d| d.default != 0)
                    .unwrap_or(false),
            })
            .collect();
        let subtitles = probe
            .subtitles()
            .filter(|s| {
                matches!(
                    s.codec_name.as_deref(),
                    Some("subrip" | "srt" | "webvtt" | "ass" | "ssa" | "mov_text" | "text")
                )
            })
            .map(|s| SubtitleSpec {
                index: s.index,
                language: s
                    .tags
                    .as_ref()
                    .and_then(|t| t.get("language"))
                    .cloned()
                    .unwrap_or_else(|| "und".into()),
                title: s
                    .tags
                    .as_ref()
                    .and_then(|t| t.get("title"))
                    .cloned()
                    .unwrap_or_default(),
                default: s
                    .disposition
                    .as_ref()
                    .map(|d| d.default != 0)
                    .unwrap_or(false),
                forced: s
                    .disposition
                    .as_ref()
                    .map(|d| d.forced != 0)
                    .unwrap_or(false),
            })
            .collect();
        (audio, subtitles)
    }

    fn frame_rate(probe: &MediaProbe) -> Option<f64> {
        let raw = probe.videos().next()?.r_frame_rate.as_deref()?;
        let (num, den) = raw.split_once('/')?;
        let num: f64 = num.parse().ok()?;
        let den: f64 = den.parse().ok()?;
        (den > 0.0 && num > 0.0).then_some(num / den)
    }

    /// Ask the service whether a job still exists. Used before reusing a
    /// cached session so a transcoder restart never leaves the backend
    /// proxying to a dead job id.
    async fn job_alive(&self, job_id: &str) -> bool {
        let Ok(base) = self.config.base_url() else {
            return false;
        };
        match self
            .auth(self.client.get(format!("{base}/jobs/{job_id}")))
            .timeout(Duration::from_secs(3))
            .send()
            .await
        {
            Ok(resp) => resp.status().is_success(),
            Err(_) => false,
        }
    }

    /// Create (or reuse) the session that serves `media_type/media_id`.
    ///
    /// The key is per media item, not per user or per page: a refresh, a
    /// second tab, or another viewer on the same media reuses the running
    /// FFmpeg session instead of starting a new one.
    pub async fn ensure_session(
        &self,
        media_type: &str,
        media_id: &str,
        probe: &MediaProbe,
        max_height: u32,
    ) -> Result<Arc<Session>, TranscodeError> {
        if !self.config.enabled {
            return Err(TranscodeError::Disabled);
        }
        self.config
            .validate_for_mode()
            .map_err(TranscodeError::Misconfigured)?;
        let base = self
            .config
            .base_url()
            .map_err(TranscodeError::Misconfigured)?;
        let key = format!("{media_type}:{media_id}");
        let height = probe.display_height.or(probe.height).unwrap_or(0);
        let width = probe.display_width.or(probe.width).unwrap_or(0);
        if height == 0 || width == 0 {
            return Err(TranscodeError::Rejected(
                "source has no video stream".into(),
            ));
        }
        // The cap is resolved here (never upscale); the stored session keeps
        // that resolved value, so compare against it — not against the raw
        // configured ceiling.
        let cap = if max_height == 0 {
            height
        } else {
            max_height.min(height)
        };

        // Fast path: an existing, recently used session at the same cap.
        // Its job is verified so a restarted transcoder is detected.
        let cached = self.sessions.read().await.get(&key).cloned();
        if let Some(session) = cached
            && session.max_height == cap
            && session.idle_for() < SESSION_IDLE
            && self.job_alive(&session.job_id).await
        {
            session.touch();
            return Ok(session);
        }

        let _guard = self.create_guard.lock().await;

        // Re-check after waiting for the creation lock. The read guard must
        // be dropped before `stop_session` takes the write lock.
        let cached = { self.sessions.read().await.get(&key).cloned() };
        if let Some(session) = cached {
            if session.max_height == cap
                && session.idle_for() < SESSION_IDLE
                && self.job_alive(&session.job_id).await
            {
                session.touch();
                return Ok(session);
            }
            self.stop_session(&key).await;
        }

        let health = self.health().await;
        if !health.ok {
            return Err(TranscodeError::Unavailable(health.detail));
        }

        let (audio, subtitles) = Self::stream_specs(probe);
        let job_id = format!(
            "{}-{}-{}",
            media_type,
            media_id.replace(
                |c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_',
                "_"
            ),
            cap
        );
        let source_url = self.config.internal_source_url(media_type, media_id);
        let payload = CreateJobPayload {
            id: &job_id,
            source_url: &source_url,
            duration: probe.duration.unwrap_or(0.0),
            width,
            height,
            max_height: cap,
            audio: &audio,
            subtitles: &subtitles,
            frame_rate: Self::frame_rate(probe),
        };

        let resp = self
            .auth(self.client.post(format!("{base}/jobs")))
            .json(&payload)
            .send()
            .await
            .map_err(|e| TranscodeError::Unavailable(format!("create session: {e}")))?;
        let status = resp.status();
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        if !status.is_success() {
            let message = body
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown error")
                .to_string();
            return Err(if status.as_u16() == 429 {
                TranscodeError::Capacity(message)
            } else {
                TranscodeError::Rejected(message)
            });
        }
        let out_w = body
            .get("resolution")
            .and_then(|v| v.as_str())
            .and_then(|r| r.split_once('x'))
            .and_then(|(w, _)| w.parse::<u32>().ok())
            .or_else(|| {
                let (w, _) = ffprobe::scaled_dimensions(width, height, cap);
                (w > 0).then_some(w)
            })
            .unwrap_or(width);
        let out_h = body
            .get("resolution")
            .and_then(|v| v.as_str())
            .and_then(|r| r.split_once('x'))
            .and_then(|(_, h)| h.parse::<u32>().ok())
            .unwrap_or(cap);
        let session = Arc::new(Session {
            job_id: job_id.clone(),
            key: key.clone(),
            max_height: cap,
            out_w,
            out_h,
            audio_tracks: audio.len(),
            subtitle_tracks: subtitles.len(),
            last_access: Mutex::new(Instant::now()),
        });
        self.sessions.write().await.insert(key, session.clone());
        tracing::info!(
            job = %job_id,
            media = %format!("{media_type}/{media_id}"),
            resolution = %format!("{out_w}x{out_h}"),
            audio = audio.len(),
            subtitles = subtitles.len(),
            "transcode session ready"
        );
        Ok(session)
    }

    pub async fn get_session(&self, key: &str) -> Option<Arc<Session>> {
        self.sessions.read().await.get(key).cloned()
    }

    pub async fn sessions(&self) -> Vec<SessionView> {
        let sessions = self.sessions.read().await;
        sessions
            .values()
            .map(|s| SessionView {
                job_id: s.job_id.clone(),
                media_key: s.key.clone(),
                max_height: s.max_height,
                resolution: format!("{}x{}", s.out_w, s.out_h),
                audio_tracks: s.audio_tracks,
                subtitle_tracks: s.subtitle_tracks,
                idle_seconds: s.idle_for().as_secs(),
            })
            .collect()
    }

    pub async fn stop_session(&self, key: &str) -> bool {
        let session = self.sessions.write().await.remove(key);
        let Some(session) = session else {
            return false;
        };
        self.request_stop(&session.job_id).await;
        true
    }

    pub async fn stop_job(&self, job_id: &str) -> bool {
        let mut sessions = self.sessions.write().await;
        let key = sessions
            .iter()
            .find(|(_, s)| s.job_id == job_id)
            .map(|(k, _)| k.clone());
        if let Some(key) = key {
            sessions.remove(&key);
        }
        drop(sessions);
        self.request_stop(job_id).await;
        true
    }

    async fn request_stop(&self, job_id: &str) {
        let Ok(base) = self.config.base_url() else {
            return;
        };
        let _ = self
            .auth(self.client.post(format!("{base}/jobs/{job_id}/stop")))
            .timeout(Duration::from_secs(5))
            .send()
            .await;
    }

    /// Proxy a playlist/segment request to the service.
    pub async fn fetch(
        &self,
        job_id: &str,
        rest: &str,
    ) -> Result<(reqwest::StatusCode, Option<String>, Vec<u8>), TranscodeError> {
        let base = self
            .config
            .base_url()
            .map_err(TranscodeError::Misconfigured)?;
        let resp = self
            .auth(self.client.get(format!("{base}/hls/{job_id}/{rest}")))
            .send()
            .await
            .map_err(|e| TranscodeError::Unavailable(format!("stream fetch: {e}")))?;
        let status = resp.status();
        let ctype = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| TranscodeError::Unavailable(format!("stream body: {e}")))?
            .to_vec();
        Ok((status, ctype, bytes))
    }

    // -----------------------------------------------------------------------
    // Preparation jobs (import packages and quality variants)
    // -----------------------------------------------------------------------

    /// Translate a non-success response into the shared error vocabulary.
    fn prep_error(status: reqwest::StatusCode, body: &serde_json::Value) -> TranscodeError {
        let message = body
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown error")
            .to_string();
        match status.as_u16() {
            429 => TranscodeError::Capacity(message),
            502 | 503 | 504 => TranscodeError::Unavailable(message),
            _ => TranscodeError::Rejected(message),
        }
    }

    /// Start a preparation job; the returned status is the initial state.
    pub async fn prep_create(
        &self,
        req: &PrepCreateRequest<'_>,
    ) -> Result<PrepStatus, TranscodeError> {
        let base = self
            .config
            .base_url()
            .map_err(TranscodeError::Misconfigured)?;
        let resp = self
            .auth(self.client.post(format!("{base}/prep")))
            .json(req)
            .send()
            .await
            .map_err(|e| TranscodeError::Unavailable(format!("prep create: {e}")))?;
        let status = resp.status();
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        if !status.is_success() {
            return Err(Self::prep_error(status, &body));
        }
        serde_json::from_value(body)
            .map_err(|e| TranscodeError::Unavailable(format!("prep status parse: {e}")))
    }

    pub async fn prep_status(&self, id: &str) -> Result<PrepStatus, TranscodeError> {
        let base = self
            .config
            .base_url()
            .map_err(TranscodeError::Misconfigured)?;
        let resp = self
            .auth(self.client.get(format!("{base}/prep/{id}")))
            .send()
            .await
            .map_err(|e| TranscodeError::Unavailable(format!("prep status: {e}")))?;
        let status = resp.status();
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        if !status.is_success() {
            return Err(Self::prep_error(status, &body));
        }
        serde_json::from_value(body)
            .map_err(|e| TranscodeError::Unavailable(format!("prep status parse: {e}")))
    }

    /// Manifest of a finished artifact.
    pub async fn prep_files(&self, id: &str) -> Result<Vec<PrepFile>, TranscodeError> {
        let base = self
            .config
            .base_url()
            .map_err(TranscodeError::Misconfigured)?;
        let resp = self
            .auth(self.client.get(format!("{base}/prep/{id}/files")))
            .send()
            .await
            .map_err(|e| TranscodeError::Unavailable(format!("prep manifest: {e}")))?;
        let status = resp.status();
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        if !status.is_success() {
            return Err(Self::prep_error(status, &body));
        }
        body.get("files")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .ok_or_else(|| TranscodeError::Unavailable("prep manifest parse".into()))
    }

    /// Download one file of a finished artifact.
    pub async fn prep_file(&self, id: &str, path: &str) -> Result<Vec<u8>, TranscodeError> {
        let base = self
            .config
            .base_url()
            .map_err(TranscodeError::Misconfigured)?;
        // Same character set as the backend's file URL builder: separators
        // stay readable, everything else is percent-encoded.
        const SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
            .remove(b'.')
            .remove(b'-')
            .remove(b'_')
            .remove(b'~');
        let encoded: String = path
            .split('/')
            .map(|seg| percent_encoding::utf8_percent_encode(seg, SEGMENT).to_string())
            .collect::<Vec<_>>()
            .join("/");
        let resp = self
            .auth(self.client.get(format!("{base}/prep/{id}/files/{encoded}")))
            .send()
            .await
            .map_err(|e| TranscodeError::Unavailable(format!("prep download: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            let body: serde_json::Value = resp.json().await.unwrap_or_default();
            return Err(Self::prep_error(status, &body));
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| TranscodeError::Unavailable(format!("prep download body: {e}")))
    }

    /// Pause/resume the remote encoder (SIGSTOP/SIGCONT on its FFmpeg).
    pub async fn prep_set_paused(&self, id: &str, paused: bool) -> Result<(), TranscodeError> {
        let base = self
            .config
            .base_url()
            .map_err(TranscodeError::Misconfigured)?;
        let action = if paused { "pause" } else { "resume" };
        let resp = self
            .auth(self.client.post(format!("{base}/prep/{id}/{action}")))
            .send()
            .await
            .map_err(|e| TranscodeError::Unavailable(format!("prep {action}: {e}")))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            let status = resp.status();
            let body: serde_json::Value = resp.json().await.unwrap_or_default();
            Err(Self::prep_error(status, &body))
        }
    }

    /// Stop the job (if still running) and drop its output directory.
    pub async fn prep_delete(&self, id: &str) -> Result<(), TranscodeError> {
        let Ok(base) = self.config.base_url() else {
            return Ok(());
        };
        let _ = self
            .auth(self.client.delete(format!("{base}/prep/{id}")))
            .timeout(Duration::from_secs(15))
            .send()
            .await;
        Ok(())
    }

    /// Stop sessions that nobody requested media for. FFmpeg then exits and
    /// its temporary directory is removed.
    pub async fn reap(&self) {
        let expired: Vec<String> = {
            let sessions = self.sessions.read().await;
            sessions
                .iter()
                .filter(|(_, s)| s.idle_for() > SESSION_IDLE)
                .map(|(k, s)| {
                    tracing::info!(job = %s.job_id, "transcode session idle; stopping");
                    k.clone()
                })
                .collect()
        };
        for key in expired {
            self.stop_session(&key).await;
        }
    }

    pub async fn stop_all(&self) {
        let keys: Vec<String> = self.sessions.read().await.keys().cloned().collect();
        for key in keys {
            self.stop_session(&key).await;
        }
    }

    pub async fn status_json(&self) -> serde_json::Value {
        let health = self.health().await;
        json!({
            "enabled": self.config.enabled,
            "mode": self.mode(),
            "local": self.config.local,
            "server": self.config.server,
            "base_url": self.config.base_url().ok(),
            "healthy": health.ok,
            "health_detail": health.detail,
            "active_jobs": health.active_jobs,
            "max_jobs": health.max_jobs,
            "sessions": self.sessions().await,
            "source_base_url": self.config.internal_base_url,
        })
    }
}

#[derive(Debug, Clone)]
pub struct HealthCacheSnapshot {
    pub ok: bool,
    pub active_jobs: u64,
    pub max_jobs: u64,
    pub detail: String,
}

impl HealthCacheSnapshot {
    fn from_cache(cache: &HealthCache) -> Self {
        Self {
            ok: cache.ok,
            active_jobs: cache.active_jobs,
            max_jobs: cache.max_jobs,
            detail: cache.detail.clone(),
        }
    }
}

/// Build a session for playback, mapping any failure to a human-readable
/// reason that the player can display in diagnostics.
pub async fn decide_session(
    state: &Arc<AppState>,
    media_type: &str,
    media_id: &str,
    probe: &MediaProbe,
    max_height: u32,
) -> Result<Arc<Session>, TranscodeError> {
    state
        .transcoder
        .ensure_session(media_type, media_id, probe, max_height)
        .await
}

/// Spawn the backend-side reaper for idle sessions.
pub fn spawn_reaper(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        loop {
            tick.tick().await;
            state.transcoder.reap().await;
        }
    });
}

/// Startup diagnostics: the admin sees immediately why live transcoding will
/// or will not be used instead of discovering it at playback time.
pub async fn log_startup_state(state: Arc<AppState>) {
    match state.config.transcoder.mode() {
        "disabled" => tracing::info!("live transcoding: disabled (transcode=false)"),
        "local" => match state.config.transcoder.base_url() {
            Ok(url) => tracing::info!("live transcoding: local service at {url}"),
            Err(e) => tracing::warn!("live transcoding misconfigured: {e}"),
        },
        "remote" => {
            let url = state.config.transcoder.base_url().unwrap_or_default();
            match state.config.transcoder.validate_for_mode() {
                Ok(()) => tracing::info!("live transcoding: remote service at {url}"),
                Err(e) => tracing::warn!("live transcoding misconfigured: {e}"),
            }
        }
        other => tracing::warn!("live transcoding: {other}"),
    }
    let health = state.transcoder.health().await;
    if state.config.transcoder.enabled {
        if health.ok {
            tracing::info!(
                "transcoder reachable (jobs {}/{})",
                health.active_jobs,
                health.max_jobs
            );
        } else {
            tracing::warn!("transcoder unavailable: {}", health.detail);
        }
    }
}
