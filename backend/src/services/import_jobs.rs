//! Background import jobs.
//!
//! A completed torrent's import can take a while (ffprobe validation plus
//! copying every file). Instead of holding the HTTP request open, we record a
//! job, spawn a task that performs the import, and let the UI poll progress.
//! Because the task runs in the server process, the user may close the page
//! or navigate away — the import keeps going and the job row tracks it.

use crate::error::{ApiError, ApiResult};
use crate::models::download::Download;
use crate::services::media::importer::{self, ForceKind, ProgressHandle};
use crate::state::AppState;
use serde::Serialize;
use sqlx::SqlitePool;
use std::sync::Arc;

#[derive(Debug, Serialize)]
pub struct ImportJobView {
    pub id: i64,
    pub download_id: i64,
    pub hash: Option<String>,
    pub download_name: String,
    pub status: String,
    pub phase: Option<String>,
    /// `film`/`series` once the importer has decided (null during resolve).
    pub kind: Option<String>,
    pub total_files: i64,
    pub files_done: i64,
    pub current_file: Option<String>,
    /// Library ids created by the import (empty until it finishes).
    pub film_ids: Vec<String>,
    pub series_ids: Vec<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

fn row_to_view(row: sqlx::sqlite::SqliteRow) -> ImportJobView {
    use sqlx::Row;
    let film_ids: Option<String> = row.get("film_ids");
    let series_ids: Option<String> = row.get("series_ids");
    ImportJobView {
        id: row.get("id"),
        download_id: row.get("download_id"),
        hash: row.get("hash"),
        download_name: row.get("name"),
        status: row.get("status"),
        phase: row.get("phase"),
        kind: row.get("kind"),
        total_files: row.get("total_files"),
        files_done: row.get("files_done"),
        current_file: row.get("current_file"),
        film_ids: parse_id_list(film_ids),
        series_ids: parse_id_list(series_ids),
        error: row.get("error"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

fn parse_id_list(raw: Option<String>) -> Vec<String> {
    raw.and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Kick off an import for a downloaded torrent. Returns the new job id; the
/// actual work runs in a spawned task.
pub async fn start_import(
    state: &Arc<AppState>,
    hash: &str,
    force: Option<ForceKind>,
    title: Option<String>,
    description: Option<String>,
) -> ApiResult<i64> {
    let dl: Option<Download> = sqlx::query_as("SELECT * FROM downloads WHERE hash = ?1")
        .bind(hash)
        .fetch_optional(&state.pool)
        .await?;
    let Some(dl) = dl else { return Err(ApiError::NotFound) };

    let res = sqlx::query("INSERT INTO import_jobs (download_id, status) VALUES (?1, 'running')")
        .bind(dl.id)
        .execute(&state.pool)
        .await?;
    let job_id = res.last_insert_rowid();

    let st = state.clone();
    let download_id = dl.id;
    tokio::spawn(async move {
        let handle = ProgressHandle { pool: st.pool.clone(), job_id };
        let result = importer::import_download(
            &st.pool,
            &st.data_dir,
            &st.config.ffprobe_path,
            &st.config.ffmpeg_path,
            download_id,
            force,
            title,
            description,
            Some(&handle),
        )
        .await;
        match result {
            Ok(outcome) => {
                let film_ids = serde_json::to_string(&outcome.film_ids).unwrap_or_else(|_| "[]".into());
                let series_ids = serde_json::to_string(&outcome.series_ids).unwrap_or_else(|_| "[]".into());
                let _ = sqlx::query(
                    "UPDATE import_jobs
                     SET status = 'done', error = NULL, film_ids = ?1, series_ids = ?2,
                         updated_at = datetime('now')
                     WHERE id = ?3",
                )
                .bind(film_ids)
                .bind(series_ids)
                .bind(job_id)
                .execute(&st.pool)
                .await;
            }
            Err(e) => {
                let _ = sqlx::query(
                    "UPDATE import_jobs SET status = 'error', error = ?1, updated_at = datetime('now') WHERE id = ?2",
                )
                .bind(e.to_string())
                .bind(job_id)
                .execute(&st.pool)
                .await;
            }
        }
    });

    Ok(job_id)
}

pub async fn get_job(pool: &SqlitePool, id: i64) -> ApiResult<ImportJobView> {
    let row = sqlx::query(
        "SELECT ij.id, ij.download_id, d.hash, d.name,
                ij.status, ij.phase, ij.kind, ij.total_files, ij.files_done, ij.current_file,
                ij.film_ids, ij.series_ids, ij.error, ij.created_at, ij.updated_at
         FROM import_jobs ij LEFT JOIN downloads d ON d.id = ij.download_id
         WHERE ij.id = ?1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else { return Err(ApiError::NotFound) };
    Ok(row_to_view(row))
}

/// Running import jobs (used by the Downloads page to show progress even when
/// the page was opened after the import started).
pub async fn active_jobs(pool: &SqlitePool) -> ApiResult<Vec<ImportJobView>> {
    let rows = sqlx::query(
        "SELECT ij.id, ij.download_id, d.hash, d.name,
                ij.status, ij.phase, ij.kind, ij.total_files, ij.files_done, ij.current_file,
                ij.film_ids, ij.series_ids, ij.error, ij.created_at, ij.updated_at
         FROM import_jobs ij LEFT JOIN downloads d ON d.id = ij.download_id
         WHERE ij.status = 'running' ORDER BY ij.created_at DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(row_to_view).collect())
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

    #[tokio::test]
    async fn job_view_roundtrips() {
        let pool = pool().await;
        let dl = sqlx::query(
            "INSERT INTO downloads (name, hash, status, progress) VALUES ('Movie', 'hash1', 'uploading', 100)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let dl_id = dl.last_insert_rowid();

        let j = sqlx::query(
            "INSERT INTO import_jobs (download_id, status, total_files, files_done) VALUES (?1, 'running', 3, 1)",
        )
        .bind(dl_id)
        .execute(&pool)
        .await
        .unwrap();
        let job_id = j.last_insert_rowid();

        let view = get_job(&pool, job_id).await.expect("job");
        assert_eq!(view.download_name, "Movie");
        assert_eq!(view.hash.as_deref(), Some("hash1"));
        assert_eq!(view.total_files, 3);
        assert_eq!(view.files_done, 1);
        assert_eq!(view.status, "running");

        let active = active_jobs(&pool).await.expect("active");
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, job_id);
    }
}
