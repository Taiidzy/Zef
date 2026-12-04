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
    Router::new().route("/source/{media_type}/{media_id}", get(source).head(source))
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
