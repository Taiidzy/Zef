//! Player routes: playback info, prepared HLS packages, live transcoding
//! proxy and direct file streaming with Range support.
//!
//! Stream selection is owned by the server. The frontend asks "what should I
//! play?" and receives a concrete URL plus the reason live transcoding was or
//! was not used. That keeps the three deployment modes (disabled, local,
//! remote) honest instead of being a UI decoration.

use crate::error::{ApiError, ApiResult};
use crate::services::ffprobe;
use crate::services::media;
use crate::services::settings;
use crate::services::streaming::{self, QualityOption};
use crate::services::transcoder;
use crate::services::variants;
use crate::state::AppState;
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route(
            "/{media_type}/{media_id}/playback",
            axum::routing::get(playback_info),
        )
        .route(
            "/hls/{media_type}/{media_id}/master.m3u8",
            axum::routing::get(master_playlist),
        )
        .route(
            "/hls/{media_type}/{media_id}/{target}/index.m3u8",
            axum::routing::get(variant_playlist),
        )
        .route(
            "/hls/{media_type}/{media_id}/{target}/{segment}",
            axum::routing::get(segment_file),
        )
        .route(
            "/live/{media_type}/{media_id}/master.m3u8",
            axum::routing::get(live_master),
        )
        .route(
            "/live/{media_type}/{media_id}/stop",
            axum::routing::post(live_stop).delete(live_stop),
        )
        .route(
            "/live/{media_type}/{media_id}/{*rest}",
            axum::routing::get(live_media),
        )
        .route(
            "/file/{media_type}/{media_id}",
            axum::routing::get(stream_file_route).head(stream_file_route),
        )
}

#[derive(Debug, Clone, Serialize)]
struct PlaybackInfo {
    media_type: String,
    media_id: String,
    duration: Option<f64>,
    width: Option<u32>,
    height: Option<u32>,
    qualities: Vec<QualityOption>,
    /// Prepared VOD HLS master playlist. Empty when no import-time package
    /// exists (legacy rows); the stream selection then falls back to the
    /// original file.
    master_url: String,
    /// Progressive delivery of the original file with HTTP Range support.
    direct_url: String,
    /// MIME type of the original file (used for `<source type>`).
    direct_content_type: String,
    /// An import-time HLS package exists and `/hls/...` will answer.
    hls_ready: bool,
    /// The original file can be decoded by browsers without transcoding.
    direct_play: bool,
    /// Server-side verdict on what to actually play: `"hls"`, `"file"` or
    /// `null` when no playable stream can be offered.
    stream_type: Option<&'static str>,
    /// URL of the selected stream; matches `stream_type`.
    stream_url: Option<String>,
    /// MIME type of the selected stream (`application/vnd.apple.mpegurl` for
    /// HLS so Safari can fall back to native playback).
    stream_mime: Option<String>,
    /// How the selected stream is produced: `direct`, `prepared_hls` or
    /// `transcode`.
    playback_engine: String,
    pub transcoding_enabled: bool,
    playback_mode: String,
    /// `disabled`, `local`, `remote` or `misconfigured`.
    transcode_mode: String,
    /// The live service answered its health check and a session exists.
    transcode_available: bool,
    /// Why live transcoding was not used (null when it was used or disabled).
    transcode_error: Option<String>,
    /// Live HLS master playlist (empty unless a session exists).
    live_url: String,
    /// Encoded size of the live stream (null when not transcoding).
    output_width: Option<u32>,
    output_height: Option<u32>,
    /// Display title (film title, or series title for an episode).
    title: Option<String>,
    /// Secondary label, e.g. "S02E05" for an episode.
    subtitle: Option<String>,
    /// Episode navigation (present only for `episode` media).
    seasons: Option<Vec<SeasonNav>>,
}

#[derive(Debug, Clone, Serialize)]
struct SeasonNav {
    number: i64,
    episodes: Vec<EpisodeNav>,
}

#[derive(Debug, Clone, Serialize)]
struct EpisodeNav {
    id: String,
    number: i64,
    title: Option<String>,
}

async fn playback_info(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let source = streaming::resolve_source_path(&state, &media_type, &media_id).await?;
    let probe = ffprobe::probe(&state.config.ffprobe_path, &source).await?;
    let prepared = prepared_path(&state, &media_type, &media_id).await?;
    let hls_ready = prepared.is_some();

    let direct_play = source_is_direct_playable(&source, &probe);
    let direct_url = format!("/api/player/file/{media_type}/{media_id}");
    let direct_content_type = streaming::content_type_for(&source).to_string();

    let transcoding = settings::transcoding(&state.pool, &state.config).await?;
    let playback_mode = settings::get(&state.pool, settings::KEY_PLAYBACK_MODE)
        .await?
        .unwrap_or_else(|| "auto".into());
    let master_url = if hls_ready {
        format!("/api/player/hls/{media_type}/{media_id}/master.m3u8")
    } else {
        String::new()
    };

    // ---- Live transcoding decision -------------------------------------
    // Only attempted when enabled globally, not disabled in Settings, and
    // the user did not ask to prefer Direct Play.
    let mut live: Option<Arc<transcoder::Session>> = None;
    let mut transcode_error: Option<String> = None;
    let mut health_ok = false;
    if state.config.transcoder.enabled && transcoding.enabled {
        let health = state.transcoder.health().await;
        health_ok = health.ok;
        if playback_mode != "direct_play" {
            if !health.ok {
                transcode_error = Some(format!("транскодер недоступен: {}", health.detail));
            } else if let Err(e) = state.config.transcoder.validate_for_mode() {
                transcode_error = Some(e);
            } else {
                match transcoder::decide_session(
                    &state,
                    &media_type,
                    &media_id,
                    &probe,
                    transcoding.max_resolution,
                )
                .await
                {
                    Ok(session) => live = Some(session),
                    Err(e) => {
                        let reason = e.reason();
                        tracing::warn!(
                            media = %format!("{media_type}/{media_id}"),
                            "live transcoding unavailable, falling back: {reason}"
                        );
                        transcode_error = Some(reason);
                    }
                }
            }
        }
    }

    let prefer_direct = playback_mode != "transcode";
    let live_url = if live.is_some() {
        format!("/api/player/live/{media_type}/{media_id}/master.m3u8")
    } else {
        String::new()
    };
    let hls_mime = "application/vnd.apple.mpegurl";

    let (stream_type, stream_url, stream_mime, engine) = if live.is_some() {
        (
            Some("hls"),
            Some(live_url.clone()),
            Some(hls_mime.to_string()),
            "transcode",
        )
    } else if prefer_direct && direct_play {
        (
            Some("file"),
            Some(direct_url.clone()),
            Some(direct_content_type.clone()),
            "direct",
        )
    } else if hls_ready {
        (
            Some("hls"),
            Some(master_url.clone()),
            Some(hls_mime.to_string()),
            "prepared_hls",
        )
    } else if direct_play {
        (
            Some("file"),
            Some(direct_url.clone()),
            Some(direct_content_type.clone()),
            "direct",
        )
    } else {
        (None, None, None, "none")
    };

    let qualities = if let Some(session) = &live {
        vec![QualityOption {
            label: format!("{}p", session.max_height),
            height: Some(session.out_h),
            copy: false,
            bandwidth: estimate_live_bandwidth(session.out_h),
        }]
    } else if hls_ready {
        variants::list_variants(&state, &media_type, &media_id)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|v| QualityOption {
                label: v.label,
                height: v.height,
                copy: v.is_original,
                bandwidth: v.bandwidth,
            })
            .collect()
    } else {
        Vec::new()
    };

    let (title, subtitle, seasons) = metadata_for(&state, &media_type, &media_id).await?;

    let info = PlaybackInfo {
        media_type: media_type.clone(),
        media_id: media_id.clone(),
        duration: probe.duration,
        width: probe.display_width.or(probe.width),
        height: probe.display_height.or(probe.height),
        qualities,
        master_url,
        direct_url,
        direct_content_type,
        hls_ready,
        direct_play,
        stream_type,
        stream_url,
        stream_mime,
        playback_engine: engine.into(),
        transcoding_enabled: transcoding.enabled,
        playback_mode,
        transcode_mode: state.config.transcoder.mode().into(),
        transcode_available: live.is_some(),
        transcode_error,
        live_url,
        output_width: live.as_ref().map(|s| s.out_w),
        output_height: live.as_ref().map(|s| s.out_h),
        title,
        subtitle,
        seasons,
    };
    let _ = health_ok;
    Ok(Json(json!(info)).into_response())
}

fn estimate_live_bandwidth(height: u32) -> u64 {
    match height {
        h if h <= 360 => 900_000,
        h if h <= 480 => 1_600_000,
        h if h <= 720 => 3_000_000,
        h if h <= 1080 => 5_500_000,
        _ => 14_000_000,
    }
}

/// Whether browsers can play the original file as-is (progressive download
/// with HTTP Range). Container and every elementary stream must be decodable.
fn source_is_direct_playable(source: &std::path::Path, probe: &ffprobe::MediaProbe) -> bool {
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "webm" | "ogv" | "ogg") {
        return false;
    }
    if probe.videos().next().is_none() {
        return false;
    }
    let video_ok = probe.videos().all(|v| {
        matches!(
            v.codec_name.as_deref(),
            Some("h264" | "avc1" | "vp8" | "vp9" | "av01")
        )
    });
    let audio_ok = probe.audios().all(|a| {
        matches!(
            a.codec_name.as_deref(),
            Some("aac" | "mp3" | "opus" | "vorbis")
        )
    });
    video_ok && audio_ok
}

async fn metadata_for(
    state: &AppState,
    media_type: &str,
    media_id: &str,
) -> ApiResult<(Option<String>, Option<String>, Option<Vec<SeasonNav>>)> {
    match media_type {
        "film" => {
            let f = media::get_film_row(&state.pool, media_id).await?;
            Ok((f.map(|f| f.title), None, None))
        }
        "episode" => {
            let Some((ep, season, series)) =
                media::get_episode_season_series(&state.pool, media_id).await?
            else {
                return Ok((None, None, None));
            };
            let subtitle = Some(format!("S{:02}E{:02}", season.number, ep.number));
            let detail = media::get_series_detail(&state.pool, &season.series_id).await?;
            let seasons = detail.map(|d| {
                d.seasons
                    .into_iter()
                    .map(|s| SeasonNav {
                        number: s.number,
                        episodes: s
                            .episodes
                            .into_iter()
                            .map(|e| EpisodeNav {
                                id: e.id,
                                number: e.number,
                                title: e.title,
                            })
                            .collect(),
                    })
                    .collect()
            });
            Ok((Some(series.title), subtitle, seasons))
        }
        _ => Ok((None, None, None)),
    }
}

// ---------------------------------------------------------------------
// Prepared (import-time) HLS package
// ---------------------------------------------------------------------

async fn master_playlist(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let Some(path) = prepared_path(&state, &media_type, &media_id).await? else {
        return Err(ApiError::bad_request(
            "This legacy item has no prepared HLS package; reimport it",
        ));
    };
    let raw = tokio::fs::read_to_string(path.join("index.m3u8")).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/vnd.apple.mpegurl"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        raw,
    )
        .into_response())
}

async fn variant_playlist(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id, target)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let Some(dir) = prepared_path(&state, &media_type, &media_id).await? else {
        return Err(ApiError::NotFound);
    };
    if target.contains("..") || target.contains('/') || target.contains('\\') {
        return Err(ApiError::bad_request("Invalid HLS target"));
    }
    let raw = tokio::fs::read_to_string(dir.join(&target).join("index.m3u8")).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/vnd.apple.mpegurl"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        raw,
    )
        .into_response())
}

async fn segment_file(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id, target, segment)): Path<(String, String, String, String)>,
) -> ApiResult<Response> {
    if segment.contains("..")
        || segment.contains('/')
        || segment.contains('\\')
        || target.contains("..")
        || target.contains('/')
    {
        return Err(ApiError::bad_request("Invalid HLS path"));
    }
    let Some(dir) = prepared_path(&state, &media_type, &media_id).await? else {
        return Err(ApiError::NotFound);
    };
    let path = dir.join(&target).join(&segment);
    if !path.is_file() {
        return Err(ApiError::NotFound);
    }
    let body = tokio::fs::read(&path).await?;
    let ctype = if segment.ends_with(".ts") {
        "video/mp2t"
    } else if segment.ends_with(".vtt") {
        "text/vtt; charset=utf-8"
    } else {
        "application/octet-stream"
    };
    Ok((
        [
            (header::CONTENT_TYPE, ctype),
            (header::CACHE_CONTROL, "private, max-age=3600"),
        ],
        body,
    )
        .into_response())
}

async fn prepared_path(
    state: &Arc<AppState>,
    media_type: &str,
    media_id: &str,
) -> ApiResult<Option<std::path::PathBuf>> {
    let path: Option<String> = sqlx::query_scalar(
        "SELECT hls_path FROM prepared_media WHERE media_type = ?1 AND media_id = ?2",
    )
    .bind(media_type)
    .bind(media_id)
    .fetch_optional(&state.pool)
    .await?;
    Ok(path
        .map(|p| state.data_dir.join(p))
        .filter(|p| p.join("index.m3u8").is_file()))
}

// ---------------------------------------------------------------------
// Live transcoder proxy
// ---------------------------------------------------------------------

fn valid_stream_path(rest: &str) -> bool {
    !rest.is_empty()
        && rest.len() <= 200
        && !rest.contains("..")
        && !rest.contains('\\')
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
}

/// Recreate a session if the backend restarted between playback-info and the
/// player's first segment request.
async fn live_session(
    state: &Arc<AppState>,
    media_type: &str,
    media_id: &str,
) -> ApiResult<Arc<transcoder::Session>> {
    let key = format!("{media_type}:{media_id}");
    if let Some(session) = state.transcoder.get_session(&key).await {
        session.touch();
        return Ok(session);
    }
    if !state.config.transcoder.enabled {
        return Err(ApiError::bad_request("Live transcoding is disabled"));
    }
    let transcoding = settings::transcoding(&state.pool, &state.config).await?;
    if !transcoding.enabled {
        return Err(ApiError::bad_request(
            "Live transcoding is disabled in Settings",
        ));
    }
    let source = streaming::resolve_source_path(state, media_type, media_id).await?;
    let probe = ffprobe::probe(&state.config.ffprobe_path, &source).await?;
    transcoder::decide_session(
        state,
        media_type,
        media_id,
        &probe,
        transcoding.max_resolution,
    )
    .await
    .map_err(|e| ApiError::External(e.reason()))
}

async fn proxy_live(
    state: &Arc<AppState>,
    media_type: &str,
    media_id: &str,
    rest: &str,
) -> Response {
    let rest = rest.trim_start_matches('/');
    if !valid_stream_path(rest) {
        return (StatusCode::BAD_REQUEST, "Invalid stream path").into_response();
    }
    let mut session = match live_session(state, media_type, media_id).await {
        Ok(session) => session,
        Err(e) => return e.into_response(),
    };
    let mut upstream = state.transcoder.fetch(&session.job_id, rest).await;
    // The transcoder may have restarted (its jobs are in-memory). Recreate
    // once instead of showing a dead stream.
    if matches!(&upstream, Ok((status, _, _)) if status.as_u16() == 404) {
        tracing::warn!(job = %session.job_id, "transcode job disappeared; recreating");
        let key = format!("{media_type}:{media_id}");
        state.transcoder.stop_session(&key).await;
        if let Ok(fresh) = live_session(state, media_type, media_id).await {
            session = fresh;
            upstream = state.transcoder.fetch(&session.job_id, rest).await;
        }
    }
    match upstream {
        Ok((status, ctype, bytes)) => {
            if !status.is_success() {
                tracing::warn!(
                    job = %session.job_id,
                    path = %rest,
                    "transcoder answered {}",
                    status
                );
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({ "error": format!("transcoder stream error ({status})") })),
                )
                    .into_response();
            }
            let is_playlist = rest.ends_with(".m3u8") || rest == "master.m3u8";
            let mut resp = (StatusCode::OK, bytes).into_response();
            let headers = resp.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_str(ctype.as_deref().unwrap_or("application/octet-stream"))
                    .unwrap_or(HeaderValue::from_static("application/octet-stream")),
            );
            headers.insert(
                header::CACHE_CONTROL,
                if is_playlist {
                    HeaderValue::from_static("no-cache")
                } else {
                    HeaderValue::from_static("private, max-age=3600")
                },
            );
            resp
        }
        Err(e) => {
            tracing::warn!(job = %session.job_id, "transcoder proxy failed: {}", e.reason());
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": e.reason() })),
            )
                .into_response()
        }
    }
}

async fn live_master(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id)): Path<(String, String)>,
) -> Response {
    proxy_live(&state, &media_type, &media_id, "master.m3u8").await
}

async fn live_media(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id, rest)): Path<(String, String, String)>,
) -> Response {
    proxy_live(&state, &media_type, &media_id, &rest).await
}

/// Explicit stop for the current media. The normal lifecycle is idle-based,
/// so closing a tab never kills a session another viewer is using.
async fn live_stop(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id)): Path<(String, String)>,
) -> Response {
    let key = format!("{media_type}:{media_id}");
    state.transcoder.stop_session(&key).await;
    StatusCode::NO_CONTENT.into_response()
}

// ---------------------------------------------------------------------
// Direct Play
// ---------------------------------------------------------------------

async fn stream_file_route(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id)): Path<(String, String)>,
    req: Request<Body>,
) -> ApiResult<Response> {
    let source = streaming::resolve_source_path(&state, &media_type, &media_id).await?;
    streaming::file_response(&source, req).await
}
