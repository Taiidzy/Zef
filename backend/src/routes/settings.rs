//! Settings routes (admin only). Credentials for qBittorrent are never
//! exposed to the frontend.

use crate::auth::session::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::services::settings as settings_svc;
use crate::state::AppState;
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/", axum::routing::get(get_settings).put(update_settings))
}

async fn get_settings(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
) -> ApiResult<Json<serde_json::Value>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    let storage_path = state.data_dir.display().to_string();
    let qb_url = settings_svc::get(&state.pool, settings_svc::KEY_QB_URL)
        .await?
        .or_else(|| std::env::var("QBITTORRENT_URL").ok())
        .unwrap_or_else(|| "http://127.0.0.1:8080".into());
    let qb_username = settings_svc::get(&state.pool, settings_svc::KEY_QB_USERNAME)
        .await?
        .or_else(|| std::env::var("QBITTORRENT_USERNAME").ok())
        .unwrap_or_else(|| "admin".into());
    let transcode_max = settings_svc::get_i64(&state.pool, settings_svc::KEY_TRANSCODE_MAX_CONCURRENT)
        .await?
        .unwrap_or(state.config.transcode_max_concurrent as i64);
    let transcoding = settings_svc::transcoding(&state.pool, &state.config).await?;
    let playback_mode = settings_svc::get(&state.pool, settings_svc::KEY_PLAYBACK_MODE)
        .await?.unwrap_or_else(|| "auto".into());
    let ffmpeg_threads = settings_svc::get_i64(&state.pool, settings_svc::KEY_FFMPEG_THREADS)
        .await?;
    let qb_path_map = settings_svc::qb_path_map(&state.pool).await?;
    let import_cleanup_days = settings_svc::import_cleanup_days(&state.pool).await?;
    let (ffmpeg_preset, ffmpeg_crf) = settings_svc::ffmpeg_encode_params(&state.pool).await?;
    let (rgb_url, rgb_token) = settings_svc::rgb_credentials(&state.pool, &state.config).await?;

    let qb_has_password = settings_svc::get(&state.pool, settings_svc::KEY_QB_PASSWORD)
        .await?
        .map(|v| !v.is_empty())
        .unwrap_or(false);

    Ok(Json(json!({
        "storage_path": storage_path,
        "qb_url": qb_url,
        "qb_username": qb_username,
        "qb_has_password": qb_has_password,
        "transcode_max_concurrent": transcode_max,
        "transcoding_enabled": transcoding.enabled,
        "transcode_max_resolution": transcoding.max_resolution,
        "playback_mode": playback_mode,
        "ffmpeg_threads": ffmpeg_threads,
        "qb_path_map": qb_path_map,
        "import_cleanup_days": import_cleanup_days,
        "ffmpeg_preset": ffmpeg_preset,
        "ffmpeg_crf": ffmpeg_crf,
        "rgb_url": rgb_url,
        "rgb_has_token": rgb_token.is_some(),
    })))
}

#[derive(Debug, Deserialize)]
struct UpdateSettingsPayload {
    qb_url: Option<String>,
    qb_username: Option<String>,
    qb_password: Option<String>,
    transcode_max_concurrent: Option<i64>,
    transcoding_enabled: Option<bool>,
    transcode_max_resolution: Option<i64>,
    playback_mode: Option<String>,
    ffmpeg_threads: Option<i64>,
    /// `FROM=TO` path mapping; an empty string clears the stored value.
    qb_path_map: Option<String>,
    /// Days to keep imported downloads; 0 disables auto-cleanup.
    import_cleanup_days: Option<i64>,
    ffmpeg_crf: Option<String>,
    ffmpeg_preset: Option<String>,
    /// RGB Controller URL (empty clears the stored override).
    rgb_url: Option<String>,
    /// RGB Controller bearer token (write-only; never returned).
    rgb_token: Option<String>,
}

async fn update_settings(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Json(req): Json<UpdateSettingsPayload>,
) -> ApiResult<Json<serde_json::Value>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }

    let mut updates = std::collections::HashMap::new();
    if let Some(v) = req.qb_url {
        if !v.trim().is_empty() {
            updates.insert(settings_svc::KEY_QB_URL.to_string(), v.trim().to_string());
        }
    }
    if let Some(v) = req.qb_username {
        updates.insert(settings_svc::KEY_QB_USERNAME.to_string(), v.trim().to_string());
    }
    if let Some(v) = req.qb_password {
        updates.insert(settings_svc::KEY_QB_PASSWORD.to_string(), v);
    }
    if let Some(v) = req.transcode_max_concurrent {
        if v >= 1 {
            updates.insert(settings_svc::KEY_TRANSCODE_MAX_CONCURRENT.to_string(), v.to_string());
        }
    }
    if let Some(v) = req.transcoding_enabled {
        updates.insert(settings_svc::KEY_TRANSCODING_ENABLED.to_string(), v.to_string());
    }
    if let Some(v) = req.transcode_max_resolution {
        if matches!(v, 360 | 480 | 720 | 1080 | 2160) {
            updates.insert(settings_svc::KEY_TRANSCODE_MAX_RESOLUTION.to_string(), v.to_string());
        } else {
            return Err(ApiError::bad_request("Unsupported transcode resolution"));
        }
    }
    if let Some(v) = req.playback_mode {
        if matches!(v.as_str(), "auto" | "direct_play" | "transcode") {
            updates.insert(settings_svc::KEY_PLAYBACK_MODE.to_string(), v);
        } else {
            return Err(ApiError::bad_request("Unsupported playback mode"));
        }
    }
    if let Some(v) = req.ffmpeg_threads {
        if v >= 1 {
            updates.insert(settings_svc::KEY_FFMPEG_THREADS.to_string(), v.to_string());
        }
    }
    // Always stored, even when empty: clearing the field must disable the
    // mapping instead of silently falling back to the environment value.
    if let Some(v) = req.qb_path_map {
        updates.insert(settings_svc::KEY_QB_PATH_MAP.to_string(), v.trim().to_string());
    }
    if let Some(v) = req.import_cleanup_days {
        if (0..=365).contains(&v) {
            updates.insert(settings_svc::KEY_IMPORT_CLEANUP_DAYS.to_string(), v.to_string());
        } else {
            return Err(ApiError::bad_request("Retention must be between 0 and 365 days"));
        }
    }
    if let Some(v) = req.ffmpeg_crf {
        if v.trim().parse::<u8>().map(|n| (0..=51).contains(&n)).unwrap_or(false) {
            updates.insert(settings_svc::KEY_FFMPEG_CRF.to_string(), v.trim().to_string());
        } else {
            return Err(ApiError::bad_request("CRF must be between 0 and 51"));
        }
    }
    if let Some(v) = req.ffmpeg_preset {
        if settings_svc::FFMPEG_PRESETS.contains(&v.trim()) {
            updates.insert(settings_svc::KEY_FFMPEG_PRESET.to_string(), v.trim().to_string());
        } else {
            return Err(ApiError::bad_request("Unsupported FFmpeg preset"));
        }
    }
    if let Some(v) = req.rgb_url {
        updates.insert(settings_svc::KEY_RGB_CONTROLLER_URL.to_string(), v.trim().to_string());
    }
    if let Some(v) = req.rgb_token {
        if v.is_empty() {
            updates.insert(settings_svc::KEY_RGB_CONTROLLER_TOKEN.to_string(), String::new());
        } else {
            updates.insert(settings_svc::KEY_RGB_CONTROLLER_TOKEN.to_string(), v);
        }
    }

    if !updates.is_empty() {
        settings_svc::update_batch(&state.pool, &updates).await?;
    }

    Ok(Json(json!({ "ok": true })))
}
