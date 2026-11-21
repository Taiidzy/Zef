//! Runtime settings managed by admins, persisted in the `settings` table.
//! These override environment defaults at runtime.

use crate::error::ApiResult;
use sqlx::SqlitePool;

pub const KEY_QB_URL: &str = "qb_url";
pub const KEY_QB_USERNAME: &str = "qb_username";
pub const KEY_QB_PASSWORD: &str = "qb_password";
/// `FROM=TO` path mapping between the qBittorrent filesystem and Zef's.
pub const KEY_QB_PATH_MAP: &str = "qb_path_map";
/// Days to keep a Zef-added download in qBittorrent after a successful
/// import before removing it together with its files (0 = never).
pub const KEY_IMPORT_CLEANUP_DAYS: &str = "import_cleanup_days";
pub const KEY_TRANSCODE_MAX_CONCURRENT: &str = "transcode_max_concurrent";
pub const KEY_TRANSCODING_ENABLED: &str = "transcoding_enabled";
pub const KEY_TRANSCODE_MAX_RESOLUTION: &str = "transcode_max_resolution";
pub const KEY_PLAYBACK_MODE: &str = "playback_mode";
pub const KEY_FFMPEG_THREADS: &str = "ffmpeg_threads";
pub const KEY_FFMPEG_CRF: &str = "ffmpeg_crf";
pub const KEY_FFMPEG_PRESET: &str = "ffmpeg_preset";
pub const KEY_RGB_CONTROLLER_URL: &str = "rgb_controller_url";
pub const KEY_RGB_CONTROLLER_TOKEN: &str = "rgb_controller_token";

/// Valid x264 presets, from fastest to slowest.
pub const FFMPEG_PRESETS: &[&str] = &[
    "ultrafast", "superfast", "veryfast", "faster", "fast",
    "medium", "slow", "slower", "veryslow",
];

pub async fn get(pool: &SqlitePool, key: &str) -> ApiResult<Option<String>> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT value FROM settings WHERE key = ?1")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|r| r.0))
}

pub async fn get_i64(pool: &SqlitePool, key: &str) -> ApiResult<Option<i64>> {
    Ok(get(pool, key).await?.and_then(|v| v.parse().ok()))
}

/// Resolved `(preset, crf)` encoder settings. Values are validated against
/// the bounded set x264 accepts; invalid stored values fall back to defaults.
pub async fn ffmpeg_encode_params(pool: &SqlitePool) -> ApiResult<(String, String)> {
    let preset = get(pool, KEY_FFMPEG_PRESET).await?.unwrap_or_else(|| "veryfast".into());
    let preset = if FFMPEG_PRESETS.contains(&preset.as_str()) { preset } else { "veryfast".into() };
    let crf = get(pool, KEY_FFMPEG_CRF).await?
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|v| (0..=51).contains(v))
        .map(|v| v.to_string())
        .unwrap_or_else(|| "22".into());
    Ok((preset, crf))
}

/// Resolved RGB Controller credentials. Admin-stored values win over the
/// environment config. An empty stored value means "no override" (env is used).
pub async fn rgb_credentials(pool: &SqlitePool, defaults: &crate::config::Config) -> ApiResult<(Option<String>, Option<String>)> {
    let url = get(pool, KEY_RGB_CONTROLLER_URL).await?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| defaults.rgb_controller_url.clone());
    let token = get(pool, KEY_RGB_CONTROLLER_TOKEN).await?
        .filter(|s| !s.is_empty())
        .or_else(|| defaults.rgb_controller_token.clone());
    Ok((url, token))
}

pub async fn update_batch(
    pool: &SqlitePool,
    values: &std::collections::HashMap<String, String>,
) -> ApiResult<()> {
    let mut tx = pool.begin().await?;
    for (k, v) in values {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(k)
        .bind(v)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub struct QbCreds {
    pub url: String,
    pub username: String,
    pub password: String,
}

pub async fn qb_creds(pool: &SqlitePool, _defaults: &crate::config::Config) -> ApiResult<QbCreds> {
    let url = get(pool, KEY_QB_URL)
        .await?
        .or_else(|| std::env::var("QBITTORRENT_URL").ok())
        .unwrap_or_else(|| "http://127.0.0.1:8080".into());
    let username = get(pool, KEY_QB_USERNAME)
        .await?
        .or_else(|| std::env::var("QBITTORRENT_USERNAME").ok())
        .unwrap_or_else(|| "admin".into());
    let password = get(pool, KEY_QB_PASSWORD)
        .await?
        .or_else(|| std::env::var("QBITTORRENT_PASSWORD").ok())
        .unwrap_or_default();
    Ok(QbCreds { url, username, password })
}

/// Path mapping between the filesystem qBittorrent reports and the filesystem
/// Zef sees (`FROM=TO` pairs). An explicit value in the settings table wins
/// over the `QBITTORRENT_PATH_MAP` environment variable, so an admin can
/// override or clear it at runtime. Empty means "paths already match".
pub async fn qb_path_map(pool: &SqlitePool) -> ApiResult<String> {
    match get(pool, KEY_QB_PATH_MAP).await? {
        Some(stored) => Ok(stored),
        None => Ok(std::env::var("QBITTORRENT_PATH_MAP").unwrap_or_default()),
    }
}

/// Retention for imported downloads, in days (0 = keep forever).
///
/// An explicit settings value wins over `ZEF_IMPORT_CLEANUP_DAYS`, so the
/// administrator can turn the cleanup off from the UI at any time.
pub async fn import_cleanup_days(pool: &SqlitePool) -> ApiResult<i64> {
    if let Some(stored) = get(pool, KEY_IMPORT_CLEANUP_DAYS).await? {
        return Ok(stored.parse().unwrap_or(0).clamp(0, 365));
    }
    Ok(std::env::var("ZEF_IMPORT_CLEANUP_DAYS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0)
        .clamp(0, 365))
}

#[derive(Debug, Clone, Copy)]
pub struct TranscodingSettings {
    pub enabled: bool,
    pub max_concurrent: usize,
    pub max_resolution: u32,
}

pub async fn transcoding(pool: &SqlitePool, defaults: &crate::config::Config) -> ApiResult<TranscodingSettings> {
    let enabled = get(pool, KEY_TRANSCODING_ENABLED).await?
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(defaults.transcoding_enabled);
    let max_concurrent = get_i64(pool, KEY_TRANSCODE_MAX_CONCURRENT).await?
        .and_then(|v| usize::try_from(v).ok())
        .filter(|v| *v > 0)
        .unwrap_or(defaults.transcode_max_concurrent);
    let max_resolution = get_i64(pool, KEY_TRANSCODE_MAX_RESOLUTION).await?
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| matches!(*v, 360 | 480 | 720 | 1080 | 2160))
        .unwrap_or(defaults.transcode_max_resolution);
    Ok(TranscodingSettings { enabled, max_concurrent, max_resolution })
}
