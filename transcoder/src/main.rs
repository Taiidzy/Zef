//! Zef on-the-fly HLS transcoder.
//!
//! A standalone service (own process, container or machine) that the Zef
//! backend delegates live transcoding to. It never talks to the database:
//!
//! ```text
//! GET  /healthz                         → readiness (also checks FFmpeg)
//! POST /jobs                            → create/reuse a playback session
//! GET  /jobs                            → list active sessions
//! GET  /jobs/{id}                       → status
//! POST /jobs/{id}/stop | DELETE /jobs/{id}
//! POST /prep                            → start an import/variant job
//! GET  /prep/{id}                       → prep status (progress, error)
//! POST /prep/{id}/pause | /resume       → SIGSTOP / SIGCONT the encoder
//! GET  /prep/{id}/files                 → manifest of the finished artifact
//! GET  /prep/{id}/files/{path}          → download one file
//! DELETE /prep/{id}                     → stop and drop the output
//! GET  /hls/{id}/master.m3u8            → master playlist
//! GET  /hls/{id}/video/index.m3u8       → VOD playlist (one EXTINF per 6 s)
//! GET  /hls/{id}/video/seg_00042.ts     → encoded on first request, cached
//! GET  /hls/{id}/audio_N/...            → one rendition per source audio track
//! GET  /hls/{id}/subs_N/index.m3u8      → WebVTT subtitle rendition
//! GET  /hls/{id}/subs_N/track.vtt
//! ```
//!
//! The backend passes a Range-capable HTTP URL for the source file, so the
//! service works identically whether the library is on the same machine or a
//! different one; no shared filesystem is assumed.

mod config;
mod job;
mod prep;
mod routes;

use config::Config;
use job::Job;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{RwLock, Semaphore};

pub struct AppState {
    pub cfg: Config,
    pub jobs: RwLock<HashMap<String, Arc<Job>>>,
    /// Import/variant preparation jobs and their on-disk artifacts.
    pub prep_jobs: RwLock<HashMap<String, Arc<prep::PrepJob>>>,
    pub job_slots: Arc<Semaphore>,
    pub encode_slots: Arc<Semaphore>,
    pub started: Instant,
    pub ffmpeg_ok: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,tower_http=warn".into()),
        )
        .init();

    let mut cfg = Config::from_env();
    // Output from a previous run is meaningless: sessions live in memory.
    let _ = std::fs::remove_dir_all(&cfg.work_dir);
    std::fs::create_dir_all(&cfg.work_dir)?;
    // Absolute path so served files can be canonicalised against it.
    cfg.work_dir = cfg.work_dir.canonicalize()?;

    let ffmpeg_ok = check_ffmpeg(&cfg.ffmpeg).await;
    if !ffmpeg_ok {
        tracing::error!(
            "ffmpeg is not available at {:?}; /healthz will report the service as unavailable",
            cfg.ffmpeg
        );
    }
    cfg.resolve_encoder().await;

    let state = Arc::new(AppState {
        job_slots: Arc::new(Semaphore::new(cfg.max_jobs)),
        encode_slots: Arc::new(Semaphore::new(cfg.max_encodes)),
        jobs: RwLock::new(HashMap::new()),
        prep_jobs: RwLock::new(HashMap::new()),
        started: Instant::now(),
        ffmpeg_ok,
        cfg,
    });

    tokio::spawn(reaper(state.clone()));

    let app = routes::router(state.clone());
    let addr = state.cfg.addr.clone();
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(
        "zef-transcoder listening on {addr} (jobs={}, encodes={}, work={})",
        state.cfg.max_jobs,
        state.cfg.max_encodes,
        state.cfg.work_dir.display()
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(state.clone()))
        .await?;
    Ok(())
}

async fn check_ffmpeg(bin: &str) -> bool {
    tokio::process::Command::new(bin)
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Periodically stop sessions that nobody has requested a segment from.
/// The idle window is the primary way FFmpeg processes end after a viewer
/// closes the tab; an explicit stop endpoint is also available.
async fn reaper(state: Arc<AppState>) {
    let every = std::time::Duration::from_secs(10);
    let mut tick = tokio::time::interval(every);
    loop {
        tick.tick().await;
        let mut expired: Vec<(String, Arc<Job>)> = Vec::new();
        {
            let jobs = state.jobs.read().await;
            for (id, job) in jobs.iter() {
                if job.idle_for() > state.cfg.idle {
                    expired.push((id.clone(), job.clone()));
                }
            }
        }
        if expired.is_empty() {
            prep::reap(&state).await;
            continue;
        }
        {
            let mut jobs = state.jobs.write().await;
            for (id, job) in expired {
                if jobs.remove(&id).is_some() {
                    job.stop();
                    job::remove_job_dir(&job.dir);
                    tracing::info!(job = %id, "session reaped after idle timeout");
                }
            }
        }
        prep::reap(&state).await;
    }
}

async fn shutdown_signal(state: Arc<AppState>) {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutting down; stopping active sessions");
    let jobs: Vec<Arc<Job>> = {
        let mut map = state.jobs.write().await;
        map.drain().map(|(_, job)| job).collect()
    };
    for job in jobs {
        job.stop();
        job::remove_job_dir(&job.dir);
    }
    prep::shutdown(&state).await;
}
