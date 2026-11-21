//! Video delivery: source resolution and playback metadata for prepared media.

use crate::error::{ApiError, ApiResult};
use crate::services::media;
use crate::state::AppState;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, serde::Serialize)]
pub struct QualityOption {
    pub label: String,
    pub height: Option<u32>,
    pub copy: bool,
    pub bandwidth: u64,
}

/// Resolve a media reference to an absolute source file path.
pub async fn resolve_source_path(
    state: &Arc<AppState>,
    media_type: &str,
    media_id: &str,
) -> ApiResult<PathBuf> {
    let rel = match media_type {
        "film" => {
            let f = media::get_film_row(&state.pool, media_id).await?;
            f.ok_or(ApiError::NotFound)?.file_path
        }
        "episode" => {
            let e = media::get_episode_row(&state.pool, media_id).await?;
            e.ok_or(ApiError::NotFound)?.file_path
        }
        _ => return Err(ApiError::bad_request("unknown media type")),
    };
    let path = state.data_dir.join(rel);
    if !path.exists() {
        return Err(ApiError::NotFound);
    }
    Ok(path)
}
