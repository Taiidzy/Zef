//! Player routes: playback info, HLS manifests/variants, and direct file
//! streaming with Range support.

use crate::error::{ApiError, ApiResult};
use crate::services::ffprobe;
use crate::services::media;
use crate::services::streaming::{self, QualityOption};
use crate::services::settings;
use crate::state::AppState;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/{media_type}/{media_id}/playback", axum::routing::get(playback_info))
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
    transcoding_enabled: bool,
    playback_mode: String,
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

    // A library item is playable once either its import-time VOD package has
    // been finalised, or the original file is something browsers decode
    // natively. Legacy rows that were imported before HLS preparation can
    // still be served through the Range-capable file route.
    let direct_play = source_is_direct_playable(&source, &probe);
    let direct_url = format!("/api/player/file/{media_type}/{media_id}");
    let direct_content_type = content_type_for(&source).to_string();

    let qualities = if hls_ready {
        crate::services::variants::list_variants(&state, &media_type, &media_id)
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

    let transcoding = settings::transcoding(&state.pool, &state.config).await?;
    let playback_mode = settings::get(&state.pool, settings::KEY_PLAYBACK_MODE)
        .await?.unwrap_or_else(|| "auto".into());
    let master_url = if hls_ready {
        format!("/api/player/hls/{media_type}/{media_id}/master.m3u8")
    } else {
        String::new()
    };

    // Decide the stream the client should use. The server owns this choice so
    // the settings ("Автоматически", "Предпочитать Direct Play", "Предпочитать
    // транскодирование", "Транскодирование выкл.") actually reach playback
    // instead of being a frontend-only decoration.
    //
    // `allow_hls` respects the transcoding switch, but never at the cost of
    // leaving a file that only the VOD package can play without a stream.
    let allow_hls = hls_ready && (transcoding.enabled || !direct_play);
    let prefer_direct = match playback_mode.as_str() {
        "transcode" => false,
        // Auto and "prefer direct play" both start from the cheapest source:
        // the original file costs no server CPU and seeks instantly.
        _ => true,
    };
    let (stream_type, stream_url, stream_mime) = if prefer_direct && direct_play {
        (Some("file"), Some(direct_url.clone()), Some(direct_content_type.clone()))
    } else if allow_hls {
        (
            Some("hls"),
            Some(master_url.clone()),
            Some("application/vnd.apple.mpegurl".into()),
        )
    } else if direct_play {
        (Some("file"), Some(direct_url.clone()), Some(direct_content_type.clone()))
    } else {
        (None, None, None)
    };

    // Metadata for the player header and (for episodes) season/episode
    // navigation.
    let (title, subtitle, seasons) = metadata_for(&state, &media_type, &media_id).await?;

    let info = PlaybackInfo {
        media_type: media_type.clone(),
        media_id: media_id.clone(),
        duration: probe.duration,
        width: probe.width,
        height: probe.height,
        qualities,
        master_url,
        direct_url,
        direct_content_type,
        hls_ready,
        direct_play,
        stream_type,
        stream_url,
        stream_mime,
        transcoding_enabled: transcoding.enabled,
        playback_mode,
        title,
        subtitle,
        seasons,
    };
    Ok(Json(json!(info)).into_response())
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
    // Without a video stream there is nothing to watch, whatever the codecs are.
    if probe.videos().next().is_none() {
        return false;
    }
    let video_ok = probe
        .videos()
        .all(|v| matches!(v.codec_name.as_deref(), Some("h264" | "avc1" | "vp8" | "vp9" | "av01")));
    // A file without an audio track is still watchable.
    let audio_ok = probe
        .audios()
        .all(|a| matches!(a.codec_name.as_deref(), Some("aac" | "mp3" | "opus" | "vorbis")));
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

async fn master_playlist(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let Some(path) = prepared_path(&state, &media_type, &media_id).await? else { return Err(ApiError::bad_request("This legacy item has no prepared HLS package; reimport it")); };
    let raw = tokio::fs::read_to_string(path.join("index.m3u8")).await?;
    let body = raw;

    Ok((
        [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
        body,
    )
        .into_response())
}

async fn variant_playlist(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id, target)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let Some(dir) = prepared_path(&state, &media_type, &media_id).await? else { return Err(ApiError::NotFound); };
    if target.contains("..") || target.contains('/') { return Err(ApiError::bad_request("Invalid HLS target")); }
    let raw = tokio::fs::read_to_string(dir.join(&target).join("index.m3u8")).await?;
    let body = raw;

    Ok((
        [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
        body,
    )
        .into_response())
}

async fn segment_file(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id, target, segment)): Path<(String, String, String, String)>,
) -> ApiResult<Response> {
    // Segment files are static within the transcode cache; validate the name
    // to avoid path traversal.
    if segment.contains("..") || segment.contains('/') {
        return Err(ApiError::bad_request("Invalid segment"));
    }
    let Some(dir) = prepared_path(&state, &media_type, &media_id).await? else { return Err(ApiError::NotFound); };
    if target.contains("..") || target.contains('/') { return Err(ApiError::bad_request("Invalid HLS target")); }
    let path = dir.join(&target).join(&segment);
    if !path.exists() {
        return Err(ApiError::NotFound);
    }
    let body = tokio::fs::read(&path).await?;
    let ctype = if segment.ends_with(".ts") {
        "video/mp2t"
    } else if segment.ends_with(".vtt") {
        "text/vtt"
    } else {
        "application/octet-stream"
    };
    Ok(([(header::CONTENT_TYPE, ctype)], body).into_response())
}

async fn prepared_path(state: &Arc<AppState>, media_type: &str, media_id: &str) -> ApiResult<Option<std::path::PathBuf>> {
    let path: Option<String> = sqlx::query_scalar("SELECT hls_path FROM prepared_media WHERE media_type = ?1 AND media_id = ?2")
        .bind(media_type).bind(media_id).fetch_optional(&state.pool).await?;
    Ok(path.map(|p| state.data_dir.join(p)).filter(|p| p.join("index.m3u8").is_file()))
}

fn content_type_for(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("mkv") => "video/x-matroska",
        _ => "application/octet-stream",
    }
}

async fn stream_file_route(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id)): Path<(String, String)>,
    req: Request<Body>,
) -> ApiResult<Response> {
    let source = streaming::resolve_source_path(&state, &media_type, &media_id).await?;
    let is_head = req.method() == axum::http::Method::HEAD;
    let range = req
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let len = tokio::fs::metadata(&source)
        .await
        .map_err(ApiError::Io)?
        .len();
    let ctype = content_type_for(&source);

    let base_headers = |resp: &mut Response| {
        resp.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_str(ctype).unwrap());
        resp.headers_mut()
            .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    };

    // No Range header: the complete representation.
    let Some(range) = range else {
        let mut resp = Response::new(if is_head {
            Body::empty()
        } else {
            ranged_body(source, 0, len).await?
        });
        base_headers(&mut resp);
        resp.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
        return Ok(resp);
    };

    let Some((start, end)) = parse_range(&range, len) else {
        // RFC 9110: an unsatisfiable range answers 416, never 400, otherwise
        // browsers abort the whole progressive download instead of retrying.
        let mut resp = Response::new(Body::empty());
        *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
        resp.headers_mut().insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes */{len}")).unwrap(),
        );
        resp.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
        return Ok(resp);
    };

    let count = end - start + 1;
    let mut resp = Response::new(if is_head {
        Body::empty()
    } else {
        ranged_body(source, start, count).await?
    });
    *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
    base_headers(&mut resp);
    resp.headers_mut()
        .insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes {start}-{end}/{len}")).unwrap());
    resp.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(count));
    Ok(resp)
}

/// Parse a byte range against a representation of `len` bytes.
/// Supported forms: `bytes=a-b`, `bytes=a-`, `bytes=-suffix`.
/// Returns `None` when the range is unsatisfiable or malformed, which the
/// caller maps to HTTP 416. For multi-range requests only the first range is
/// served, which RFC 9110 §14.1.1 explicitly allows.
fn parse_range(spec: &str, len: u64) -> Option<(u64, u64)> {
    let spec = spec.trim();
    let rest = spec.strip_prefix("bytes=")?;
    let rest = rest.split(',').next()?.trim();
    if len == 0 {
        return None;
    }
    let (start_s, end_s) = rest.split_once('-')?;
    if start_s.is_empty() {
        // Suffix range: the last N bytes.
        let n: u64 = end_s.trim().parse().ok()?;
        if n == 0 {
            return None;
        }
        let start = len.saturating_sub(n);
        return Some((start, len - 1));
    }
    let start: u64 = start_s.trim().parse().ok()?;
    if start >= len {
        return None;
    }
    let end = if end_s.trim().is_empty() {
        len - 1
    } else {
        end_s.trim().parse::<u64>().ok()?.min(len - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

/// Stream `count` bytes of `path` starting at `offset` without ever holding
/// more than one chunk in memory. The previous implementation read the whole
/// requested range into a `Vec`, which meant a browser probe of `bytes=0-`
/// allocated the entire file.
async fn ranged_body(
    path: std::path::PathBuf,
    offset: u64,
    count: u64,
) -> ApiResult<Body> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
    let mut file = tokio::fs::File::open(&path).await.map_err(ApiError::Io)?;
    if offset > 0 {
        file.seek(SeekFrom::Start(offset)).await.map_err(ApiError::Io)?;
    }
    let stream = futures::stream::unfold((file, count), |(mut file, remaining)| async move {
        if remaining == 0 {
            return None;
        }
        let take = remaining.min(128 * 1024);
        let mut buf = vec![0u8; take as usize];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((
                    Ok::<Bytes, std::io::Error>(Bytes::from(buf)),
                    (file, remaining - n as u64),
                ))
            }
            Err(e) => Some((Err(e), (file, 0))),
        }
    });
    Ok(Body::from_stream(stream))
}
