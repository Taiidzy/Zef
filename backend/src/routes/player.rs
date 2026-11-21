//! Player routes: playback info, HLS manifests/variants, and direct file
//! streaming with Range support.

use crate::error::{ApiError, ApiResult};
use crate::services::ffprobe;
use crate::services::media;
use crate::services::streaming::{self, QualityOption};
use crate::services::settings;
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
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
    master_url: String,
    transcoding_enabled: bool,
    direct_play: bool,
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
    let runtime = settings::transcoding(&state.pool, &state.config).await?;
    let qualities = streaming::available_qualities(&probe, runtime.enabled, runtime.max_resolution);
    let direct_play = qualities.iter().any(|q| q.copy);
    let playback_mode = settings::get(&state.pool, settings::KEY_PLAYBACK_MODE)
        .await?.unwrap_or_else(|| "auto".into());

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
        master_url: format!(
            "/api/player/hls/{media_type}/{media_id}/master.m3u8"
        ),
        transcoding_enabled: runtime.enabled,
        direct_play,
        playback_mode,
        title,
        subtitle,
        seasons,
    };
    Ok(Json(json!(info)).into_response())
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

#[derive(Debug, Deserialize)]
struct PlaylistQuery {
    #[serde(default)]
    t: Option<f64>,
    #[serde(default)]
    start: Option<f64>,
}

async fn master_playlist(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id)): Path<(String, String)>,
    Query(q): Query<PlaylistQuery>,
) -> ApiResult<Response> {
    let source = streaming::resolve_source_path(&state, &media_type, &media_id).await?;
    let probe = ffprobe::probe(&state.config.ffprobe_path, &source).await?;
    let runtime = settings::transcoding(&state.pool, &state.config).await?;
    let qualities = streaming::available_qualities(&probe, runtime.enabled, runtime.max_resolution);

    let t = q.t.or(q.start).unwrap_or(0.0);
    let body = build_master(&media_type, &media_id, &qualities, t);

    Ok((
        [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
        body,
    )
        .into_response())
}

fn build_master(media_type: &str, media_id: &str, qualities: &[QualityOption], t: f64) -> String {
    let mut s = String::from("#EXTM3U\n#EXT-X-VERSION:3\n");
    for q in qualities {
        let height = q.height.unwrap_or(720);
        let width = (height as u64 * 16 / 9).max(1);
        let target = if q.copy { "original" } else { &q.label };
        s.push_str(&format!(
            "#EXT-X-STREAM-INF:BANDWIDTH={},RESOLUTION={}x{},NAME=\"{}\"\n",
            q.bandwidth, width, height, q.label
        ));
        s.push_str(&format!(
            "/api/player/hls/{media_type}/{media_id}/{target}/index.m3u8?start={t:.2}\n"
        ));
    }
    s
}

async fn variant_playlist(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id, target)): Path<(String, String, String)>,
    Query(q): Query<PlaylistQuery>,
) -> ApiResult<Response> {
    let source = streaming::resolve_source_path(&state, &media_type, &media_id).await?;
    let probe = ffprobe::probe(&state.config.ffprobe_path, &source).await?;
    let runtime = settings::transcoding(&state.pool, &state.config).await?;
    if !runtime.enabled {
        return Err(ApiError::bad_request("Transcoding is disabled; this file is not browser-compatible"));
    }
    let qualities = streaming::available_qualities(&probe, true, runtime.max_resolution);

    let offset = q.start.or(q.t).unwrap_or(0.0);

    let (copy, height) = if target == "original" {
        let orig = qualities.iter().find(|q| q.copy);
        match orig {
            Some(o) => (true, o.height),
            None => return Err(ApiError::bad_request("Original stream not available")),
        }
    } else {
        let opt = qualities.iter().find(|q| !q.copy && q.label == target);
        match opt {
            Some(o) => (false, o.height),
            None => return Err(ApiError::bad_request("Unknown quality")),
        }
    };

    let key = streaming::media_key(&media_type, &media_id);
    let dir = state
        .transcode
        .ensure_variant(&source, &key, &target, height, copy, offset)
        .await?;

    let playlist_path = dir.join("index.m3u8");
    // ffmpeg writes the playlist shortly after starting; wait for it.
    let body = wait_for_playlist(&playlist_path).await?;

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
    let key = streaming::media_key(&media_type, &media_id);
    let dir = state.transcode.quality_dir_public(&key, &target);
    let path = dir.join(&segment);
    if !path.exists() {
        return Err(ApiError::NotFound);
    }
    let body = tokio::fs::read(&path).await?;
    let ctype = if segment.ends_with(".ts") {
        "video/mp2t"
    } else {
        "application/octet-stream"
    };
    Ok(([(header::CONTENT_TYPE, ctype)], body).into_response())
}

async fn wait_for_playlist(
    playlist_path: &std::path::Path,
) -> ApiResult<std::vec::Vec<u8>> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if let Ok(bytes) = tokio::fs::read(playlist_path).await {
            if !bytes.is_empty() {
                return Ok(bytes);
            }
        }
        if std::time::Instant::now() > deadline {
            return Err(ApiError::External(
                "transcode did not produce output".into(),
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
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
    let range = req
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let len = std::fs::metadata(&source).map_err(|e| ApiError::Io(e))?.len();
    let ctype = content_type_for(&source);

    let Some(range) = range else {
        // Full file response.
        let body = tokio::fs::read(&source).await?;
        let mut resp = Response::new(Body::from(body));
        resp.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_str(ctype).unwrap());
        resp.headers_mut()
            .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        resp.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(len));
        return Ok(resp);
    };

    // Parse a single byte range: bytes=start-end
    if !range.starts_with("bytes=") {
        return Err(ApiError::bad_request("Invalid Range header"));
    }
    let spec = &range["bytes=".len()..];
    let (start, end) = if let Some((a, b)) = spec.split_once('-') {
        let start: u64 = a.trim().parse().map_err(|_| ApiError::bad_request("Invalid range"))?;
        let end: u64 = if b.trim().is_empty() {
            len - 1
        } else {
            b.trim().parse::<u64>().map_err(|_| ApiError::bad_request("Invalid range"))?.min(len - 1)
        };
        (start, end)
    } else {
        return Err(ApiError::bad_request("Invalid Range header"));
    };

    if start >= len || end < start {
        return Err(ApiError::bad_request("Invalid range"));
    }

    let count = end - start + 1;
    let file = std::fs::File::open(&source).map_err(|e| ApiError::Io(e))?;
    let mut buf = vec![0u8; count as usize];
    let n = read_at(&file, &mut buf, start)?;
    buf.truncate(n);

    let content_range = format!("bytes {start}-{end}/{len}");
    let body_len = buf.len();
    let mut resp = Response::new(Body::from(buf));
    *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_str(ctype).unwrap());
    resp.headers_mut()
        .insert(header::CONTENT_RANGE, HeaderValue::from_str(&content_range).unwrap());
    resp.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(body_len));
    resp.headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    Ok(resp)
}

#[cfg(unix)]
fn read_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.read_at(buf, offset)
}

#[cfg(not(unix))]
fn read_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = file.try_clone()?;
    f.seek(SeekFrom::Start(offset))?;
    f.read(buf)
}
