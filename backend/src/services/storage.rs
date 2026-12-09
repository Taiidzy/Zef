//! Storage cleanup: wipe the media library and related data.
//!
//! Two scopes:
//! - `full`: everything except users (and their sessions), settings and the
//!   qBittorrent web UI config. Drops the download history too.
//! - `partial`: same, but keeps the `downloads` table (torrent history). The
//!   kept downloads have their `imported` flag reset so the media can be
//!   imported again after the library was wiped.
//!
//! Only Zef's generated data is touched (DB rows + `data/films`,
//! `data/serials`, `data/posters`, `data/cache/transcoding`). Source files in
//! the qBittorrent download directory are never modified here.

use crate::error::ApiResult;
use sqlx::SqlitePool;
use std::path::{Component, Path, PathBuf};

pub async fn cleanup(
    pool: &SqlitePool,
    data_dir: &Path,
    keep_downloads: bool,
) -> ApiResult<serde_json::Value> {
    // Children before parents (foreign keys).
    sqlx::query("DELETE FROM favorites").execute(pool).await?;
    sqlx::query("DELETE FROM watch_progress").execute(pool).await?;
    sqlx::query("DELETE FROM episodes").execute(pool).await?;
    sqlx::query("DELETE FROM seasons").execute(pool).await?;
    sqlx::query("DELETE FROM import_jobs").execute(pool).await?;
    sqlx::query("DELETE FROM films").execute(pool).await?;
    sqlx::query("DELETE FROM series").execute(pool).await?;
    // HLS packages and their variants follow the media rows (not FK-bound).
    sqlx::query("DELETE FROM prepared_media").execute(pool).await?;
    sqlx::query("DELETE FROM prepared_variants").execute(pool).await?;
    sqlx::query("DELETE FROM variant_jobs").execute(pool).await?;
    sqlx::query("DELETE FROM upload_sessions").execute(pool).await?;
    if keep_downloads {
        // The library is gone, so importing again must be possible: clear the
        // imported flag on the kept download history.
        sqlx::query("UPDATE downloads SET imported = 0, import_state = NULL")
            .execute(pool)
            .await?;
    } else {
        sqlx::query("DELETE FROM downloads").execute(pool).await?;
    }

    wipe_subdir(data_dir, "films");
    wipe_subdir(data_dir, "serials");
    wipe_subdir(data_dir, "posters");
    wipe_subdir(data_dir, "uploads");
    wipe_subdir(&data_dir.join("cache"), "transcoding");

    tracing::info!(
        "storage cleanup: {} (keep_downloads={keep_downloads})",
        data_dir.display()
    );

    Ok(serde_json::json!({ "ok": true, "keep_downloads": keep_downloads }))
}

/// Resolve a database-recorded relative path under `base` for deletion or
/// reading. Refuses absolute paths and any `..` component so a tampered (or
/// legacy) row can never point Zef outside its own storage. A plain
/// `Path::starts_with` check is not enough: `data/x/../../etc` still
/// "starts with" `data` lexically while resolving to `/etc`.
pub fn owned_path(base: &Path, rel: &str) -> Option<PathBuf> {
    let rel = Path::new(rel);
    if rel.is_absolute() {
        return None;
    }
    if rel
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return None;
    }
    Some(base.join(rel))
}

/// Delete `base/<rel>` when the path is genuinely inside `base`; otherwise
/// refuse and log — never follow a path out of Zef's storage.
pub fn remove_owned_file(base: &Path, rel: &str) {
    match owned_path(base, rel) {
        Some(path) => {
            let _ = std::fs::remove_file(path);
        }
        None => tracing::warn!(
            "refusing to delete {rel:?}: outside of {}",
            base.display()
        ),
    }
}

/// [`owned_path`] + `remove_dir_all`, for HLS packages.
pub async fn remove_owned_dir(base: &Path, rel: &str) {
    match owned_path(base, rel) {
        Some(path) => {
            let _ = tokio::fs::remove_dir_all(path).await;
        }
        None => tracing::warn!(
            "refusing to delete directory {rel:?}: outside of {}",
            base.display()
        ),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("sqlite");
        sqlx::migrate!("./migrations").run(&pool).await.expect("migrations");
        pool
    }

    async fn insert_download(pool: &SqlitePool, imported: i64) -> i64 {
        let res = sqlx::query(
            "INSERT INTO downloads (name, hash, status, progress, imported, import_state)
             VALUES ('Movie', 'hash1', 'uploading', 100, ?1, 'imported')",
        )
        .bind(imported)
        .execute(pool)
        .await
        .unwrap();
        res.last_insert_rowid()
    }

    #[tokio::test]
    async fn partial_cleanup_keeps_downloads_but_resets_imported() {
        let pool = pool().await;
        let id = insert_download(&pool, 1).await;

        cleanup(&pool, Path::new("/tmp/zef-storage-test"), true)
            .await
            .expect("cleanup");

        let (imported, import_state): (i64, Option<String>) = sqlx::query_as(
            "SELECT imported, import_state FROM downloads WHERE id = ?1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(imported, 0, "must be importable again");
        assert_eq!(import_state, None);
    }

    #[tokio::test]
    async fn full_cleanup_drops_downloads() {
        let pool = pool().await;
        insert_download(&pool, 1).await;

        cleanup(&pool, Path::new("/tmp/zef-storage-test"), false)
            .await
            .expect("cleanup");

        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM downloads")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn owned_path_keeps_paths_inside_the_data_dir() {
        let base = Path::new("/data");
        assert_eq!(
            owned_path(base, "posters/a.jpg"),
            Some(PathBuf::from("/data/posters/a.jpg"))
        );
        assert_eq!(
            owned_path(base, "films/uuid.hls/index.m3u8"),
            Some(PathBuf::from("/data/films/uuid.hls/index.m3u8"))
        );
    }

    #[test]
    fn owned_path_refuses_escaping_and_absolute_paths() {
        let base = Path::new("/data");
        // `starts_with` alone would accept this: it still lexically starts
        // with /data while resolving to /etc.
        assert_eq!(owned_path(base, "films/../../etc/passwd"), None);
        assert_eq!(owned_path(base, ".."), None);
        assert_eq!(owned_path(base, "/etc/passwd"), None);
        assert_eq!(owned_path(base, "posters/../../secret"), None);
    }
}
