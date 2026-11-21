//! Storage cleanup: wipe the media library and related data.
//!
//! Two scopes:
//! - `full`: everything except users (and their sessions), settings and the
//!   qBittorrent web UI config. Drops the download history too.
//! - `partial`: same, but keeps the `downloads` table (torrent history).
//!
//! Only Zef's generated data is touched (DB rows + `data/films`,
//! `data/serials`, `data/posters`, `data/cache/transcoding`). Source files in
//! the qBittorrent download directory are never modified here.

use crate::error::ApiResult;
use crate::state::AppState;
use std::path::Path;
use std::sync::Arc;

pub async fn cleanup(state: &Arc<AppState>, keep_downloads: bool) -> ApiResult<serde_json::Value> {
    let pool = &state.pool;

    // Children before parents (foreign keys).
    sqlx::query("DELETE FROM favorites").execute(pool).await?;
    sqlx::query("DELETE FROM watch_progress").execute(pool).await?;
    sqlx::query("DELETE FROM episodes").execute(pool).await?;
    sqlx::query("DELETE FROM seasons").execute(pool).await?;
    sqlx::query("DELETE FROM import_jobs").execute(pool).await?;
    sqlx::query("DELETE FROM films").execute(pool).await?;
    sqlx::query("DELETE FROM series").execute(pool).await?;
    if !keep_downloads {
        sqlx::query("DELETE FROM downloads").execute(pool).await?;
    }

    wipe_subdir(&state.data_dir, "films");
    wipe_subdir(&state.data_dir, "serials");
    wipe_subdir(&state.data_dir, "posters");
    wipe_subdir(&state.data_dir.join("cache"), "transcoding");

    tracing::info!(
        "storage cleanup: {} (keep_downloads={keep_downloads})",
        state.data_dir.display()
    );

    Ok(serde_json::json!({ "ok": true, "keep_downloads": keep_downloads }))
}

/// Remove everything inside `<base>/<sub>` (files and subdirectories),
/// leaving the directory itself in place.
fn wipe_subdir(base: &Path, sub: &str) {
    let dir = base.join(sub);
    tracing::info!("storage cleanup: wiping {}", dir.display());
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        let result = if p.is_dir() {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
        if let Err(e) = result {
            tracing::warn!("storage cleanup: failed to remove {}: {e}", p.display());
        }
    }
}
