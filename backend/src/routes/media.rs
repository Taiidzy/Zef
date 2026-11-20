//! Static media assets: posters and other served files.

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new().route("/poster/{filename}", axum::routing::get(poster))
}

async fn poster(
    State(state): State<Arc<AppState>>,
    Path(filename): Path<String>,
) -> ApiResult<Response> {
    // Prevent path traversal.
    if filename.contains("..") || filename.contains('/') || filename.contains('\\') {
        return Err(ApiError::bad_request("Invalid filename"));
    }
    let path = state.data_dir.join("posters").join(&filename);
    if !path.exists() {
        return Err(ApiError::NotFound);
    }
    let data = tokio::fs::read(&path).await?;
    let ctype = match path.extension().and_then(|e| e.to_str()) {
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        _ => "image/jpeg",
    };
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, ctype)],
        data,
    )
        .into_response())
}
