//! Remote preparation jobs: import-time HLS packages and quality variants.
//!
//! Unlike playback sessions (which encode segments on demand), a prep job
//! produces a complete artifact — a VOD package for an import or a single
//! lower-resolution rendition for a conversion — and keeps it on disk until
//! the backend fetches it:
//!
//! ```text
//! POST   /prep/{id}           → start (202)
//! GET    /prep/{id}           → status { state, phase, progress, error }
//! POST   /prep/{id}/pause     → SIGSTOP the running FFmpeg
//! POST   /prep/{id}/resume    → SIGCONT
//! GET    /prep/{id}/files     → manifest [{ path, bytes }]
//! GET    /prep/{id}/files/{p} → one file of the artifact
//! DELETE /prep/{id}           → stop (if running) and drop the output
//! ```
//!
//! The FFmpeg pipeline itself is the *shared* `zef-media` crate — the same
//! code the backend runs in local mode — so remote and local preparation
//! produce identical packages. This module only supplies the job lifecycle,
//! the control signals and the file delivery around it.

use crate::AppState;
use crate::config::Config;
use crate::job::JobError;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use zef_media::MediaError;
use zef_media::prep::{self, PrepControl};
use zef_media::probe::MediaProbe;

/// How long a finished, never-collected output is kept before the reaper
/// drops it (the backend deletes its own jobs immediately after downloading).
const FINISHED_TTL: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrepKind {
    /// Full VOD HLS package (import-time preparation).
    Package,
    /// Single lower-resolution rendition (quality conversion).
    Variant,
}

/// Request body of `POST /prep`.
#[derive(Debug, Deserialize)]
pub struct CreatePrep {
    /// Backend-chosen id; becomes the output directory name, so it must be a
    /// plain token (validated like playback job ids).
    pub id: String,
    pub kind: PrepKind,
    /// Range-capable HTTP(S) URL the service pulls the source from.
    pub source_url: String,
    /// Full probe of the source, produced by the backend.
    pub probe: MediaProbe,
    /// Package: height cap (0 = source height, never upscaled).
    #[serde(default)]
    pub max_height: u32,
    /// Variant: target rendition height.
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub crf: String,
    #[serde(default)]
    pub threads: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    Completed,
    Failed,
    Stopped,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Running => "running",
            State::Completed => "completed",
            State::Failed => "failed",
            State::Stopped => "stopped",
        }
    }
    fn is_terminal(self) -> bool {
        matches!(self, State::Completed | State::Failed | State::Stopped)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PrepStatus {
    pub id: String,
    pub kind: PrepKind,
    pub state: String,
    pub phase: String,
    /// 0.0 ..= 1.0 encode progress.
    pub progress: f64,
    pub error: Option<String>,
    pub elapsed_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrepFile {
    pub path: String,
    pub bytes: u64,
}

#[derive(Default)]
struct Inner {
    state: State,
    phase: String,
    progress: f64,
    error: Option<String>,
    finished_at: Option<Instant>,
}

impl Default for State {
    fn default() -> Self {
        State::Queued
    }
}

pub struct PrepJob {
    pub id: String,
    pub kind: PrepKind,
    pub source_url: String,
    pub probe: MediaProbe,
    pub max_height: u32,
    pub height: u32,
    pub preset: String,
    pub crf: String,
    pub threads: Option<i64>,
    /// Absolute output directory (`work_dir/prep/{id}`).
    pub dir: PathBuf,
    pub created: Instant,
    inner: Mutex<Inner>,
    /// Termination request; the signal loop stops the FFmpeg child.
    stop: watch::Sender<bool>,
    /// Pause flag; the signal loop SIGSTOPs/SIGCONTs the FFmpeg child.
    pause: watch::Sender<bool>,
    /// Process group of the child currently owned by the shared pipeline.
    pid: watch::Sender<Option<u32>>,
    /// Set once the run loop has exited.
    done: watch::Sender<bool>,
}

impl PrepJob {
    fn new(req: CreatePrep, dir: PathBuf, cfg: &Config) -> Self {
        let preset = if req.preset.is_empty() {
            cfg.preset.clone()
        } else {
            req.preset
        };
        let crf = if req.crf.is_empty() {
            cfg.crf.clone()
        } else {
            req.crf
        };
        Self {
            id: req.id,
            kind: req.kind,
            source_url: req.source_url,
            probe: req.probe,
            max_height: req.max_height,
            height: req.height,
            preset,
            crf,
            threads: req.threads,
            dir,
            created: Instant::now(),
            inner: Mutex::new(Inner {
                state: State::Queued,
                phase: "queued".into(),
                ..Inner::default()
            }),
            stop: watch::channel(false).0,
            pause: watch::channel(false).0,
            pid: watch::channel(None).0,
            done: watch::channel(false).0,
        }
    }

    pub fn status(&self) -> PrepStatus {
        let inner = self.inner.lock().expect("prep inner mutex");
        PrepStatus {
            id: self.id.clone(),
            kind: self.kind,
            state: inner.state.as_str().to_string(),
            phase: inner.phase.clone(),
            progress: inner.progress.clamp(0.0, 1.0),
            error: inner.error.clone(),
            elapsed_secs: self.created.elapsed().as_secs(),
        }
    }

    fn set_state(&self, state: State, phase: &str, error: Option<String>) {
        let mut inner = self.inner.lock().expect("prep inner mutex");
        inner.state = state;
        inner.phase = phase.to_string();
        if let Some(e) = error {
            inner.error = Some(e);
        }
        if state.is_terminal() {
            inner.finished_at = Some(Instant::now());
        }
    }

    fn set_progress(&self, p: f64) {
        let mut inner = self.inner.lock().expect("prep inner mutex");
        if inner.state == State::Running {
            inner.progress = p.clamp(0.0, 1.0);
        }
    }

    /// The moment the run loop reached a terminal state, if it did.
    pub fn finished_at(&self) -> Option<Instant> {
        self.inner.lock().expect("prep inner mutex").finished_at
    }

    pub fn cancelled(&self) -> bool {
        *self.stop.borrow()
    }

    /// Request termination; idempotent and safe after the run loop exited.
    pub fn stop(&self) {
        self.stop.send_replace(true);
    }

    pub fn set_paused(&self, paused: bool) {
        self.pause.send_replace(paused);
    }

    /// Wait (bounded) until the run loop has exited.
    pub async fn wait_done(&self, timeout: Duration) {
        let mut rx = self.done.subscribe();
        if *rx.borrow() {
            return;
        }
        let _ = tokio::time::timeout(timeout, async {
            while rx.changed().await.is_ok() && !*rx.borrow_and_update() {}
        })
        .await;
    }

    fn spawn_run(self: &Arc<Self>, st: Arc<AppState>) {
        let job = self.clone();
        tokio::spawn(signal_loop(job.clone()));
        tokio::spawn(run(job, st));
    }
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

/// Drive the FFmpeg child's process group from the control flags. One loop
/// per job: it is the only place that signals a remote child, so pause,
/// resume and cancel can never target a stale or recycled PID (the pid is
/// carried in a watch channel and cleared by `detach` before exit).
async fn signal_loop(job: Arc<PrepJob>) {
    let mut stop_rx = job.stop.subscribe();
    let mut pause_rx = job.pause.subscribe();
    let mut pid_rx = job.pid.subscribe();
    let done_rx = job.done.subscribe();
    let mut tick = tokio::time::interval(Duration::from_millis(250));

    // Apply state that raced the loop's own startup.
    if *stop_rx.borrow_and_update() {
        apply_stop(&job);
    } else if *pause_rx.borrow_and_update() {
        apply_pause(&job, true);
    }

    loop {
        tokio::select! {
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow_and_update() {
                    apply_stop(&job);
                }
            }
            changed = pause_rx.changed() => {
                if changed.is_err() { break; }
                apply_pause(&job, *pause_rx.borrow_and_update());
            }
            changed = pid_rx.changed() => {
                if changed.is_err() { break; }
                // A freshly attached child inherits the current flags.
                if *stop_rx.borrow() {
                    apply_stop(&job);
                } else {
                    apply_pause(&job, *pause_rx.borrow());
                }
            }
            _ = tick.tick() => {
                if *done_rx.borrow() && job.pid.borrow().is_none() {
                    break;
                }
            }
        }
    }
}

fn apply_pause(job: &PrepJob, paused: bool) {
    let Some(pid) = *job.pid.borrow() else { return };
    let sig = if paused { libc::SIGSTOP } else { libc::SIGCONT };
    signal_pgid(pid, sig);
}

fn apply_stop(job: &PrepJob) {
    let Some(pid) = *job.pid.borrow() else { return };
    // A SIGSTOPped child never processes SIGTERM until it is continued.
    if *job.pause.borrow() {
        signal_pgid(pid, libc::SIGCONT);
    }
    signal_pgid(pid, libc::SIGTERM);
}

fn signal_pgid(pid: u32, sig: libc::c_int) {
    let rc = unsafe { libc::kill(-(pid as libc::pid_t), sig) };
    if rc != 0 {
        let e = std::io::Error::last_os_error();
        // The child may simply have exited between lookup and signal.
        if e.raw_os_error() != Some(libc::ESRCH) {
            tracing::warn!(pid, sig, "prep signal failed: {e}");
        }
    }
}

/// The shared pipeline's control surface for one prep job.
struct PrepCtl {
    job: Arc<PrepJob>,
}

impl PrepControl for PrepCtl {
    fn wait_ready(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<(), MediaError>> + Send + '_>> {
        let job = self.job.clone();
        Box::pin(async move {
            let mut stop_rx = job.stop.subscribe();
            let mut pause_rx = job.pause.subscribe();
            loop {
                if *stop_rx.borrow() {
                    return Err(MediaError::Cancelled);
                }
                if !*pause_rx.borrow() {
                    return Ok(());
                }
                tokio::select! {
                    changed = stop_rx.changed() => {
                        if changed.is_err() { return Err(MediaError::Cancelled); }
                    }
                    changed = pause_rx.changed() => {
                        if changed.is_err() { return Err(MediaError::Cancelled); }
                    }
                }
            }
        })
    }

    fn cancelled(&self) -> bool {
        *self.job.stop.borrow()
    }

    fn attach(&self, pid: u32) {
        self.job.pid.send_replace(Some(pid));
    }

    fn detach(&self) {
        self.job.pid.send_replace(None);
    }
}

async fn wait_stop(job: &PrepJob) {
    let mut rx = job.stop.subscribe();
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

async fn run(job: Arc<PrepJob>, st: Arc<AppState>) {
    // One preparation at a time per encode slot: a long package encode shares
    // the same budget as playback segment encodes instead of outrunning them.
    let slot = tokio::select! {
        acquired = st.encode_slots.clone().acquire_owned() => acquired.ok(),
        _ = wait_stop(&job) => None,
    };
    let Some(_slot) = slot else {
        finish(&job, State::Stopped, None);
        return;
    };
    if job.cancelled() {
        finish(&job, State::Stopped, None);
        return;
    }

    {
        let mut inner = job.inner.lock().expect("prep inner mutex");
        inner.state = State::Running;
        inner.phase = "encoding".into();
    }

    let ffmpeg = st.cfg.ffmpeg.clone();
    let encoder = st.cfg.video_encoder.clone();
    let ctl = PrepCtl { job: job.clone() };
    let progress = {
        let job = job.clone();
        move |_secs: f64, pct: Option<f64>| {
            let job = job.clone();
            Box::pin(async move {
                if let Some(p) = pct {
                    job.set_progress(p / 100.0);
                }
            }) as Pin<Box<dyn Future<Output = ()> + Send>>
        }
    };
    let source = Path::new(&job.source_url);
    let result = match job.kind {
        PrepKind::Package => {
            prep::prepare_hls(
                &ffmpeg,
                source,
                &job.dir,
                &job.probe,
                job.max_height,
                &job.preset,
                &job.crf,
                &encoder,
                job.threads,
                Some(&ctl),
                progress,
            )
            .await
        }
        PrepKind::Variant => {
            prep::prepare_video_variant(
                &ffmpeg,
                source,
                &job.dir,
                &job.probe,
                job.height,
                &job.preset,
                &job.crf,
                &encoder,
                job.threads,
                Some(&ctl),
                progress,
            )
            .await
        }
    };

    match result {
        Ok(()) => finish(&job, State::Completed, None),
        Err(MediaError::Cancelled) => finish(&job, State::Stopped, None),
        Err(e) => finish(&job, State::Failed, Some(e.to_string())),
    }
}

fn finish(job: &PrepJob, state: State, error: Option<String>) {
    let phase = state.as_str();
    job.set_state(state, phase, error);
    job.done.send_replace(true);
}

// ---------------------------------------------------------------------------
// Lifecycle used by the routes
// ---------------------------------------------------------------------------

pub async fn create(st: &Arc<AppState>, req: CreatePrep) -> Result<Arc<PrepJob>, JobError> {
    if !crate::routes::valid_job_id(&req.id) {
        return Err(JobError::BadRequest("invalid prep id".into()));
    }
    if !(req.source_url.starts_with("http://") || req.source_url.starts_with("https://")) {
        return Err(JobError::BadRequest("source_url must be http(s)".into()));
    }
    match req.probe.duration {
        Some(d) if d.is_finite() && d > 0.0 => {}
        _ => return Err(JobError::BadRequest("invalid media duration".into())),
    }
    if req.probe.width.unwrap_or(0) == 0 || req.probe.height.unwrap_or(0) == 0 {
        return Err(JobError::BadRequest("invalid source dimensions".into()));
    }
    if req.kind == PrepKind::Variant && req.height == 0 {
        return Err(JobError::BadRequest("variant height is required".into()));
    }
    if !st.ffmpeg_ok {
        return Err(JobError::Failed("ffmpeg is not available".into()));
    }
    if st.prep_jobs.read().await.contains_key(&req.id) {
        return Err(JobError::BadRequest("prep job already exists".into()));
    }

    let dir = st.cfg.work_dir.join("prep").join(&req.id);
    // A stale directory from an earlier run with the same id must not leak
    // into the new manifest.
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| JobError::Failed(format!("cannot create output directory: {e}")))?;

    let job = Arc::new(PrepJob::new(req, dir, &st.cfg));
    st.prep_jobs.write().await.insert(job.id.clone(), job.clone());
    job.spawn_run(st.clone());
    tracing::info!(id = %job.id, kind = ?job.kind, "prep job started");
    Ok(job)
}

pub async fn get(st: &Arc<AppState>, id: &str) -> Option<Arc<PrepJob>> {
    st.prep_jobs.read().await.get(id).cloned()
}

pub fn pause(job: &PrepJob) {
    job.set_paused(true);
}

pub fn resume(job: &PrepJob) {
    job.set_paused(false);
}

/// Stop the job if it is still running, wait for the run loop to release the
/// child, and drop its output directory. Returns false for an unknown id.
pub async fn delete(st: &Arc<AppState>, id: &str) -> bool {
    let job = st.prep_jobs.write().await.remove(id);
    let Some(job) = job else { return false };
    job.stop();
    job.wait_done(Duration::from_secs(10)).await;
    let _ = tokio::fs::remove_dir_all(&job.dir).await;
    tracing::info!(id = %id, "prep job deleted");
    true
}

/// Drop finished jobs nobody collected (the backend crashed mid-download).
pub async fn reap(st: &Arc<AppState>) {
    let stale: Vec<String> = {
        let jobs = st.prep_jobs.read().await;
        jobs.iter()
            .filter_map(|(id, job)| {
                (job.finished_at().map(|t| t.elapsed() > FINISHED_TTL).unwrap_or(false))
                    .then(|| id.clone())
            })
            .collect()
    };
    for id in stale {
        let job = st.prep_jobs.write().await.remove(&id);
        if let Some(job) = job {
            let _ = tokio::fs::remove_dir_all(&job.dir).await;
            tracing::info!(id = %id, "stale prep job reaped");
        }
    }
}

/// Terminate everything on shutdown so no FFmpeg child outlives the service.
pub async fn shutdown(st: &Arc<AppState>) {
    let jobs: Vec<Arc<PrepJob>> = {
        let mut jobs = st.prep_jobs.write().await;
        jobs.drain().map(|(_, j)| j).collect()
    };
    for job in &jobs {
        job.stop();
    }
    for job in &jobs {
        job.wait_done(Duration::from_secs(3)).await;
        let _ = tokio::fs::remove_dir_all(&job.dir).await;
    }
    if !jobs.is_empty() {
        tracing::info!(count = jobs.len(), "prep jobs stopped");
    }
}

// ---------------------------------------------------------------------------
// Artifact delivery
// ---------------------------------------------------------------------------

/// Every file of the finished artifact, as relative, `/`-separated paths.
pub async fn list_files(job: &PrepJob) -> Vec<PrepFile> {
    let mut out = Vec::new();
    walk(&job.dir, Path::new(""), &mut out).await;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

async fn walk(root: &Path, rel: &Path, out: &mut Vec<PrepFile>) {
    let mut rd = match tokio::fs::read_dir(root.join(rel)).await {
        Ok(rd) => rd,
        Err(_) => return,
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let child_rel = rel.join(entry.file_name());
        let meta = match entry.metadata().await {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_dir() {
            Box::pin(walk(root, &child_rel, out)).await;
        } else {
            out.push(PrepFile {
                path: child_rel.to_string_lossy().replace('\\', "/"),
                bytes: meta.len(),
            });
        }
    }
}

/// Resolve a manifest path inside the job directory. Anything that is not a
/// plain relative path (absolute, `..`, `.`, prefixes) is refused, so a
/// crafted manifest entry can never read outside the output directory.
pub fn resolve_file(dir: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() {
        return None;
    }
    let mut out = dir.to_path_buf();
    for component in Path::new(rel).components() {
        match component {
            std::path::Component::Normal(seg) => out.push(seg),
            _ => return None,
        }
    }
    Some(out)
}

pub fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("m3u8") => "application/vnd.apple.mpegurl",
        Some("ts") => "video/mp2t",
        Some("vtt") => "text/vtt",
        Some("mp4") => "video/mp4",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_file_accepts_plain_relative_paths() {
        let dir = Path::new("/tmp/prep/abc");
        assert_eq!(
            resolve_file(dir, "video/seg_00001.ts"),
            Some(dir.join("video/seg_00001.ts"))
        );
        assert_eq!(resolve_file(dir, "index.m3u8"), Some(dir.join("index.m3u8")));
    }

    #[test]
    fn resolve_file_refuses_traversal_and_absolute_paths() {
        let dir = Path::new("/tmp/prep/abc");
        assert_eq!(resolve_file(dir, "../secret"), None);
        assert_eq!(resolve_file(dir, "video/../../etc/passwd"), None);
        assert_eq!(resolve_file(dir, "/etc/passwd"), None);
        assert_eq!(resolve_file(dir, "./x"), None);
        assert_eq!(resolve_file(dir, ""), None);
    }

    #[test]
    fn state_strings_are_stable() {
        assert_eq!(State::Queued.as_str(), "queued");
        assert_eq!(State::Running.as_str(), "running");
        assert_eq!(State::Completed.as_str(), "completed");
        assert_eq!(State::Failed.as_str(), "failed");
        assert_eq!(State::Stopped.as_str(), "stopped");
        assert!(State::Completed.is_terminal());
        assert!(!State::Running.is_terminal());
    }
}
