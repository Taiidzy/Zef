//! Removal of imported downloads from qBittorrent.
//!
//! The library keeps its own copy of every imported file, so once an import
//! is verified the original download only wastes space. Zef may delete a
//! torrent **and its files** when all of the following hold:
//!
//! - the torrent was added through Zef (tagged `zef` in qBittorrent —
//!   downloads added directly in qBittorrent belong to the user and are
//!   never touched);
//! - the import finished successfully (`import_state = 'imported'`);
//! - retention is enabled and the scheduled time has passed, or the user
//!   pressed "delete now" in the UI.
//!
//! Deletion goes through the qBittorrent API with `deleteFiles=true`; files
//! inside Zef's own storage are not affected.

use crate::error::{ApiError, ApiResult};
use crate::models::download::Download;
use crate::services::settings;
use crate::state::AppState;
use sqlx::SqlitePool;
use std::sync::Arc;

/// Downloads whose scheduled cleanup time has passed. Only successfully
/// imported, Zef-added torrents qualify; the `deleted` state is excluded so
/// a removed torrent is never processed twice.
pub async fn due_for_cleanup(pool: &SqlitePool) -> ApiResult<Vec<Download>> {
    let rows: Vec<Download> = sqlx::query_as(
        "SELECT * FROM downloads
         WHERE zef_added = 1
           AND imported = 1
           AND import_state = 'imported'
           AND cleanup_after IS NOT NULL
           AND cleanup_after <= datetime('now')
           AND (cleanup_state IS NULL OR cleanup_state <> 'deleted')
           AND hash IS NOT NULL
         ORDER BY cleanup_after",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Record that the torrent and its files are gone from qBittorrent. The row
/// itself is kept as import history, with live counters zeroed out.
pub async fn mark_removed(pool: &SqlitePool, id: i64) -> ApiResult<()> {
    sqlx::query(
        "UPDATE downloads
         SET cleanup_state = 'deleted',
             status = 'removed',
             download_speed = 0,
             upload_speed = 0,
             seeds = 0,
             leeches = 0,
             eta_seconds = NULL
         WHERE id = ?1",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Delete a torrent from qBittorrent together with its files.
///
/// When qBittorrent reports an error the torrent's absence is re-checked: a
/// torrent deleted by hand in the qBittorrent UI must not keep the cleanup
/// retrying forever.
async fn delete_torrent(state: &Arc<AppState>, hash: &str) -> ApiResult<()> {
    match state.qb.delete(&[hash.to_string()], true).await {
        Ok(()) => Ok(()),
        Err(e) => {
            let still_there = state
                .qb
                .torrents()
                .await
                .map(|list| list.iter().any(|t| t.hash == hash))
                .unwrap_or(true); // cannot verify → keep the original error
            if still_there {
                return Err(e);
            }
            tracing::info!("cleanup: torrent {hash} is already gone from qBittorrent");
            Ok(())
        }
    }
}

/// Process every download whose retention period has expired. Called from a
/// background task; a failure of one torrent never blocks the others.
pub async fn run_due(state: &Arc<AppState>) -> usize {
    // Retention 0 disables the scheduler entirely (the manual button keeps
    // working), so the setting doubles as a global off switch.
    let days = match settings::import_cleanup_days(&state.pool).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!("cleanup: cannot read retention setting: {e}");
            return 0;
        }
    };
    if days <= 0 {
        return 0;
    }

    let due = match due_for_cleanup(&state.pool).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!("cleanup: cannot list due downloads: {e}");
            return 0;
        }
    };

    let mut done = 0;
    for dl in due {
        let Some(hash) = dl.hash.clone().filter(|h| !h.is_empty()) else { continue };
        match delete_torrent(state, &hash).await {
            Ok(()) => {
                match mark_removed(&state.pool, dl.id).await {
                    Ok(()) => {
                        done += 1;
                        tracing::info!(
                            "cleanup: removed \"{}\" ({hash}) from qBittorrent with its files",
                            dl.name
                        );
                    }
                    Err(e) => tracing::warn!("cleanup: cannot mark \"{}\" removed: {e}", dl.name),
                }
            }
            Err(e) => tracing::warn!(
                "cleanup: failed to remove \"{}\" ({hash}), will retry: {e}",
                dl.name
            ),
        }
    }
    done
}

/// Manual "delete now" from the UI. Same guards as the scheduler, but the
/// scheduled time is not required.
pub async fn cleanup_now(state: &Arc<AppState>, dl: &Download) -> ApiResult<()> {
    if dl.zef_added == 0 {
        return Err(ApiError::bad_request(
            "Only downloads added through Zef can be removed automatically",
        ));
    }
    if dl.imported == 0 || dl.import_state.as_deref() != Some("imported") {
        return Err(ApiError::bad_request(
            "Import this download into the library before deleting its source files",
        ));
    }
    if dl.cleanup_state.as_deref() == Some("deleted") {
        return Ok(()); // already gone
    }
    let hash = dl
        .hash
        .as_deref()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| ApiError::bad_request("Torrent has no hash (still resolving)"))?;

    delete_torrent(state, hash).await?;
    mark_removed(&state.pool, dl.id).await?;
    tracing::info!("cleanup: \"{}\" removed on user request", dl.name);
    Ok(())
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

    /// Insert a download and return its id.
    async fn insert(
        pool: &SqlitePool,
        name: &str,
        zef_added: i64,
        imported: i64,
        import_state: Option<&str>,
        cleanup_after: Option<&str>,
    ) -> i64 {
        let res = sqlx::query(
            "INSERT INTO downloads (name, hash, status, progress, zef_added, imported, import_state, cleanup_after)
             VALUES (?1, 'somehash', 'uploading', 100, ?2, ?3, ?4, ?5)",
        )
        .bind(name)
        .bind(zef_added)
        .bind(imported)
        .bind(import_state)
        .bind(cleanup_after)
        .execute(pool)
        .await
        .expect("insert");
        res.last_insert_rowid()
    }

    #[tokio::test]
    async fn only_due_zef_added_imported_downloads_are_selected() {
        let pool = pool().await;
        let now = "2000-01-01 00:00:00";
        let future = "2999-01-01 00:00:00";

        // qualifies
        insert(&pool, "due", 1, 1, Some("imported"), Some(now)).await;
        // added directly in qBittorrent → never
        insert(&pool, "foreign", 0, 1, Some("imported"), Some(now)).await;
        // not imported yet
        insert(&pool, "pending", 1, 0, None, Some(now)).await;
        // import failed
        insert(&pool, "failed", 1, 1, Some("failed"), Some(now)).await;
        // retention not reached
        insert(&pool, "later", 1, 1, Some("imported"), Some(future)).await;
        // no schedule (retention disabled at import time)
        insert(&pool, "never", 1, 1, Some("imported"), None).await;
        // already removed
        let removed = insert(&pool, "gone", 1, 1, Some("imported"), Some(now)).await;
        sqlx::query("UPDATE downloads SET cleanup_state = 'deleted' WHERE id = ?1")
            .bind(removed)
            .execute(&pool)
            .await
            .unwrap();

        let due = due_for_cleanup(&pool).await.expect("select");
        let names: Vec<&str> = due.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["due"]);
    }

    #[tokio::test]
    async fn marking_removed_keeps_the_row_and_zeroes_live_counters() {
        let pool = pool().await;
        let id = insert(&pool, "due", 1, 1, Some("imported"), Some("2000-01-01 00:00:00")).await;
        sqlx::query("UPDATE downloads SET download_speed = 500, upload_speed = 100, seeds = 7 WHERE id = ?1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();

        mark_removed(&pool, id).await.expect("mark");
        let row: (String, i64, i64, i64, Option<String>) = sqlx::query_as(
            "SELECT status, download_speed, upload_speed, seeds, cleanup_state FROM downloads WHERE id = ?1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, "removed");
        assert_eq!((row.1, row.2, row.3), (0, 0, 0));
        assert_eq!(row.4.as_deref(), Some("deleted"));

        // Excluded from a second pass.
        assert!(due_for_cleanup(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn manual_cleanup_rejects_downloads_zef_did_not_add() {
        let pool = pool().await;
        let id = insert(&pool, "foreign", 0, 1, Some("imported"), None).await;
        let dl: Download = sqlx::query_as("SELECT * FROM downloads WHERE id = ?1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();

        // Build a state with an unreachable qBittorrent: reaching it would
        // mean the guard failed and a network call was attempted.
        let config = crate::config::Config::from_env();
        let qb = crate::services::torrent::QbClient::new(pool.clone(), std::sync::Arc::new(config));
        let state = std::sync::Arc::new(AppState {
            config: crate::config::Config::from_env(),
            pool: pool.clone(),
            data_dir: std::path::PathBuf::from("/nonexistent"),
            qb,
            task_events: crate::services::import_jobs::TaskEvents::new(),
            notify: crate::services::notifications::NotificationEvents::new(),
            task_processes: crate::services::import_jobs::TaskProcesses::default(),
            transcoder: crate::services::transcoder::Transcoder::new(
                crate::config::TranscoderConfig::disabled(),
            ),
            poster_batches: crate::services::poster_batch::PosterBatches::default(),
        });

        let err = cleanup_now(&state, &dl).await.expect_err("must be rejected");
        assert!(err.to_string().contains("added through Zef"), "{err}");
    }

    #[tokio::test]
    async fn manual_cleanup_rejects_downloads_not_imported_yet() {
        let pool = pool().await;
        let id = insert(&pool, "fresh", 1, 0, None, None).await;
        let dl: Download = sqlx::query_as("SELECT * FROM downloads WHERE id = ?1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();

        let config = crate::config::Config::from_env();
        let qb = crate::services::torrent::QbClient::new(pool.clone(), std::sync::Arc::new(config.clone()));
        let state = std::sync::Arc::new(AppState {
            config,
            pool: pool.clone(),
            data_dir: std::path::PathBuf::from("/nonexistent"),
            qb,
            task_events: crate::services::import_jobs::TaskEvents::new(),
            notify: crate::services::notifications::NotificationEvents::new(),
            task_processes: crate::services::import_jobs::TaskProcesses::default(),
            transcoder: crate::services::transcoder::Transcoder::new(
                crate::config::TranscoderConfig::disabled(),
            ),
            poster_batches: crate::services::poster_batch::PosterBatches::default(),
        });

        let err = cleanup_now(&state, &dl).await.expect_err("must be rejected");
        assert!(err.to_string().contains("Import this download"), "{err}");
    }
}
