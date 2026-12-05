//! Private endpoints used by the separate transcoder service.
//!
//! The service may run on another machine, so it cannot read the library by
//! path. The backend instead exposes the source file over HTTP with Range
//! support, protected by a random per-process capability token. These routes
//! are exempt from session auth *only* because the handler enforces the token.

use crate::error::{ApiError, ApiResult};
use crate::services::streaming;
use crate::state::AppState;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::response::Response;
use axum::routing::get;
use serde::Deserialize;
use std::sync::Arc;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/source/{media_type}/{media_id}", get(source).head(source))
        // Arbitrary file inside the data directory: the import pipeline sends
        // the just-copied source to the transcoder before it is library media.
        .route("/file/{*path}", get(file).head(file))
}

#[derive(Debug, Deserialize)]
struct SourceQuery {
    token: String,
}

fn constant_time_eq(expected: &str, given: &str) -> bool {
    if expected.len() != given.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in expected.bytes().zip(given.bytes()) {
        diff |= a ^ b;
    }
    diff == 0
}

async fn source(
    State(state): State<Arc<AppState>>,
    Path((media_type, media_id)): Path<(String, String)>,
    Query(query): Query<SourceQuery>,
    req: Request<Body>,
) -> ApiResult<Response> {
    if !constant_time_eq(&state.config.transcoder.internal_token, &query.token) {
        return Err(ApiError::Unauthorized);
    }
    if media_type != "film" && media_type != "episode" {
        return Err(ApiError::bad_request("unknown media type"));
    }
    let path = streaming::resolve_source_path(&state, &media_type, &media_id).await?;
    streaming::file_response(&path, req).await
}

/// Serve an arbitrary file inside the data directory (import/variant source).
///
/// The path is untrusted: it is checked against the data directory with the
/// same lexical guard as the library paths, so `..` segments and absolute
/// paths are refused before any filesystem access. Both the raw and the
/// percent-decoded form are tried, because `Path` extraction may hand back
/// either depending on the axum version.
async fn file(
    State(state): State<Arc<AppState>>,
    Path(path): Path<String>,
    Query(query): Query<SourceQuery>,
    req: Request<Body>,
) -> ApiResult<Response> {
    if !constant_time_eq(&state.config.transcoder.internal_token, &query.token) {
        return Err(ApiError::Unauthorized);
    }
    let mut candidates = vec![path.clone()];
    if let Ok(decoded) = percent_encoding::percent_decode_str(&path).decode_utf8()
        && decoded != path
    {
        candidates.push(decoded.to_string());
    }

    let mut invalid = false;
    for candidate in &candidates {
        match crate::services::storage::owned_path(&state.data_dir, candidate) {
            Some(full) if full.is_file() => {
                return streaming::file_response(&full, req).await;
            }
            Some(_) => {}
            None => invalid = true,
        }
    }
    if invalid {
        return Err(ApiError::bad_request("invalid file path"));
    }
    Err(ApiError::NotFound)
}
