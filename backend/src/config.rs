//! Application configuration loaded from environment variables.
//! Operational settings that can be changed by admins at runtime are stored
//! in the `settings` table and expose via the [crate::services::settings].

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    /// Bind address, e.g. 127.0.0.1:4040
    pub addr: String,
    /// Root for every piece of mutable application data.
    pub data_dir: PathBuf,
    /// SQLite database, always kept below `data_dir`.
    pub database_path: PathBuf,
    /// An old database location to copy on first start. It is never removed.
    pub legacy_database_path: Option<PathBuf>,
    /// Whether cookies should be marked Secure.
    pub cookie_secure: bool,
    /// Session lifetime in days.
    pub session_ttl_days: i64,
    /// Maximum concurrent ffmpeg transcode jobs.
    pub transcode_max_concurrent: usize,
    /// Initial setting only; an admin can override it in SQLite.
    pub transcoding_enabled: bool,
    /// Initial ceiling for generated quality variants.
    pub transcode_max_resolution: u32,
    /// Path to ffmpeg binary.
    pub ffmpeg_path: String,
    /// Path to ffprobe binary.
    pub ffprobe_path: String,
    /// RGB controller API base URL, optional: Ambient Light is inert without it.
    pub rgb_controller_url: Option<String>,
    /// Private server-to-server credential; never serialized to the browser.
    pub rgb_controller_token: Option<String>,
}

impl Config {
    pub fn from_env() -> Self {
        let addr = std::env::var("ZEF_ADDR").unwrap_or_else(|_| "127.0.0.1:4040".into());
        // DATA_DIR is the public configuration name. Keep ZEF_DATA_DIR as a
        // compatibility alias for existing deployments.
        let data_dir = PathBuf::from(std::env::var("DATA_DIR")
            .or_else(|_| std::env::var("ZEF_DATA_DIR"))
            .unwrap_or_else(|_| "data".into()));
        let legacy_database_path = std::env::var("ZEF_DATABASE").ok().map(PathBuf::from);
        let database_path = data_dir.join("db").join("zef.sqlite3");
        let cookie_secure = std::env::var("ZEF_COOKIE_SECURE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let session_ttl_days = std::env::var("ZEF_SESSION_TTL_DAYS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30);
        let transcode_max_concurrent = std::env::var("ZEF_TRANSCODE_MAX_CONCURRENT")
            .or_else(|_| std::env::var("MAX_TRANSCODE_SESSIONS"))
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2);
        let transcoding_enabled = std::env::var("TRANSCODING_ENABLED")
            .or_else(|_| std::env::var("ZEF_TRANSCODING_ENABLED"))
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(true);
        let transcode_max_resolution = std::env::var("MAX_TRANSCODE_RESOLUTION")
            .or_else(|_| std::env::var("ZEF_TRANSCODE_MAX_RESOLUTION"))
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|v| matches!(*v, 360 | 480 | 720 | 1080 | 2160))
            .unwrap_or(1080);
        let ffmpeg_path =
            std::env::var("ZEF_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let ffprobe_path =
            std::env::var("ZEF_FFPROBE").unwrap_or_else(|_| "ffprobe".into());
        let rgb_controller_url = std::env::var("ZEF_RGB_CONTROLLER_URL").ok().filter(|s| !s.trim().is_empty());
        let rgb_controller_token = std::env::var("ZEF_RGB_CONTROLLER_TOKEN").ok().filter(|s| !s.is_empty());

        Self {
            addr,
            data_dir,
            database_path,
            legacy_database_path,
            cookie_secure,
            session_ttl_days,
            transcode_max_concurrent,
            transcoding_enabled,
            transcode_max_resolution,
            ffmpeg_path,
            ffprobe_path,
            rgb_controller_url,
            rgb_controller_token,
        }
    }
}
