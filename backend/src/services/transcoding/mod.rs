//! On-the-fly transcoding to HLS using FFmpeg.
//!
//! One FFmpeg process is kept per (media, quality) key. It generates HLS
//! segments into the transcode cache as quickly as the CPU allows, so seeking
//! over already-generated segments works through plain HLS. A periodic cleanup
//! removes segments belonging to idle processes, and a semaphore caps the
//! number of concurrent FFmpeg processes.

use crate::config::Config;
use crate::error::{ApiError, ApiResult};
use crate::services::settings;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::process::Child;
use tokio::sync::{Mutex, Semaphore};

const HLS_TIME: f64 = 5.0;
const IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30 * 60);
const SEG_DIR_NAME: &str = "transcoding";

#[derive(Clone, Copy, PartialEq)]
struct JobSpec {
    height: Option<u32>,
    copy: bool,
    offset: f64,
}

struct ActiveJob {
    child: Child,
    dir: PathBuf,
    spec: JobSpec,
    last_access: Instant,
    _permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

pub struct TranscodeManager {
    ffmpeg: String,
    defaults: Config,
    pool: SqlitePool,
    root: PathBuf,
    jobs: Mutex<HashMap<String, ActiveJob>>,
    semaphore: Arc<Semaphore>,
}

impl TranscodeManager {
    pub fn new(config: &Config, pool: SqlitePool, data_dir: PathBuf) -> Self {
        Self {
            ffmpeg: config.ffmpeg_path.clone(),
            defaults: config.clone(),
            pool,
            root: data_dir.join("cache").join(SEG_DIR_NAME),
            jobs: Mutex::new(HashMap::new()),
            // The database setting is read for every new job. The semaphore
            // only serializes reservation; the dynamic cap is checked below.
            semaphore: Arc::new(Semaphore::new(64)),
        }
    }

    fn quality_dir(&self, media_key: &str, quality: &str) -> PathBuf {
        self.root.join(media_key).join(quality)
    }

    /// Public accessor used to serve cached segment files.
    pub fn quality_dir_public(&self, media_key: &str, quality: &str) -> PathBuf {
        self.quality_dir(media_key, quality)
    }

    pub async fn ensure_variant(
        &self,
        source: &std::path::Path,
        media_key: &str,
        quality: &str,
        height: Option<u32>,
        copy: bool,
        offset: f64,
    ) -> ApiResult<PathBuf> {
        let runtime = settings::transcoding(&self.pool, &self.defaults).await?;
        if !runtime.enabled {
            return Err(ApiError::bad_request("Transcoding is disabled; use Direct Play or choose a compatible file"));
        }
        let job_key = format!("{media_key}:{quality}");
        let spec = JobSpec { height, copy, offset };

        {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(&job_key) {
                // Reuse if already within tolerance of the requested offset.
                let diff = (job.spec.offset - offset).abs();
                if diff < 30.0 {
                    job.last_access = Instant::now();
                    return Ok(job.dir.clone());
                }
            }
        }

        // Spawn a fresh process. Acquire a permit first.
        if self.jobs.lock().await.len() >= runtime.max_concurrent {
            return Err(ApiError::External("maximum number of transcodes reached".into()));
        }
        let permit = self.semaphore.clone().acquire_owned().await.map_err(|_| {
            ApiError::External("too many concurrent transcodes".into())
        })?;

        let dir = self.quality_dir(media_key, quality);
        std::fs::create_dir_all(&dir)
            .map_err(|e| ApiError::External(format!("cache dir: {e}")))?;

        let child = self.spawn_ffmpeg(source, &dir, &spec).await?;

        let mut jobs = self.jobs.lock().await;
        // Kill any previous process for the same key.
        if let Some(old) = jobs.remove(&job_key) {
            kill_child(old.child).await;
        }
        jobs.insert(
            job_key,
            ActiveJob {
                child,
                dir: dir.clone(),
                spec,
                last_access: Instant::now(),
                _permit: Some(permit),
            },
        );
        Ok(dir)
    }

    async fn spawn_ffmpeg(
        &self,
        source: &std::path::Path,
        dir: &std::path::Path,
        spec: &JobSpec,
    ) -> ApiResult<Child> {
        let threads = settings::get_i64(&self.pool, settings::KEY_FFMPEG_THREADS).await?
            .filter(|v| *v > 0);
        let mut cmd = tokio::process::Command::new(&self.ffmpeg);
        cmd.arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .arg("-y")
            .arg("-ss")
            .arg(spec.offset.to_string())
            .arg("-i")
            .arg(source);
        if let Some(threads) = threads {
            cmd.arg("-threads").arg(threads.to_string());
        }

        if spec.copy {
            cmd.arg("-map").arg("0:v:0")
                .arg("-map").arg("0:a:0?")
                .arg("-c").arg("copy");
        } else {
            let h = spec.height.unwrap_or(720);
            let (maxrate, buf) = bitrate_for_height(h);
            cmd.arg("-map").arg("0:v:0")
                .arg("-map").arg("0:a:0?")
                .arg("-vf").arg(format!("scale=-2:{h}"))
                .arg("-c:v").arg("libx264")
                .arg("-preset").arg("veryfast")
                .arg("-crf").arg("22")
                .arg("-maxrate").arg(format!("{maxrate}k"))
                .arg("-bufsize").arg(format!("{buf}k"))
                .arg("-c:a").arg("aac")
                .arg("-b:a").arg("128k")
                .arg("-ac").arg("2");
        }

        cmd.arg("-f").arg("hls")
            .arg("-hls_time").arg(HLS_TIME.to_string())
            .arg("-hls_list_size").arg("0")
            .arg("-hls_flags").arg("independent_segments")
            .arg("-force_key_frames").arg(format!("expr:gte(t,n_forced*{HLS_TIME:.0})"))
            .arg("-hls_segment_filename").arg(dir.join("seg_%05d.ts"))
            .arg(dir.join("index.m3u8"));

        let child = cmd.spawn().map_err(|e| {
            ApiError::External(format!("failed to spawn ffmpeg: {e}"))
        })?;
        Ok(child)
    }

    /// Kill all running processes (shutdown).
    pub async fn shutdown(&self) {
        let mut jobs = self.jobs.lock().await;
        for (_k, job) in jobs.iter_mut() {
            let _ = job.child.kill().await;
        }
    }

    /// Remove directories for jobs that have been idle too long.
    pub async fn cleanup(&self) {
        let now = Instant::now();
        {
            let mut jobs = self.jobs.lock().await;
            let mut to_remove: Vec<String> = Vec::new();
            for (k, job) in jobs.iter_mut() {
                if now.duration_since(job.last_access) > IDLE_TIMEOUT {
                    to_remove.push(k.clone());
                }
            }
            for k in &to_remove {
                if let Some(job) = jobs.remove(k) {
                    let _ = kill_child(job.child).await;
                    let _ = std::fs::remove_dir_all(&job.dir);
                }
            }
        }
    }
}

async fn kill_child(mut child: Child) {
    let _ = child.kill().await;
    let _ = child.wait().await;
}

fn bitrate_for_height(height: u32) -> (u32, u32) {
    match height {
        h if h >= 1080 => (4500, 9000),
        h if h >= 720 => (2800, 5600),
        h if h >= 480 => (1500, 3000),
        _ => (800, 1600),
    }
}

/// Compute the list of available transcoded quality heights (descending) not
/// exceeding the source height. Returns (height, label).
pub fn quality_ladder(source_height: u32) -> Vec<(u32, &'static str)> {
    const LADDER: [(u32, &str); 4] = [
        (1080, "1080p"),
        (720, "720p"),
        (480, "480p"),
        (360, "360p"),
    ];
    LADDER
        .iter()
        .filter(|(h, _)| *h < source_height)
        .map(|(h, l)| (*h, *l))
        .collect()
}
