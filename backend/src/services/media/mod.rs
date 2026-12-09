//! Media library query helpers and poster URL utilities.

pub mod importer;
pub mod preparer;

use crate::error::ApiResult;
use crate::models::film::{Film, FilmView};
use crate::models::series::{Episode, EpisodeView, Season, SeasonView, Series, SeriesDetail, SeriesList};
use sqlx::SqlitePool;

pub const POSTER_BASE: &str = "/api/media/poster/";

pub fn poster_url(path: &Option<String>) -> Option<String> {
    path.as_ref().map(|p| format!("{POSTER_BASE}{p}"))
}

pub async fn list_films(pool: &SqlitePool) -> ApiResult<Vec<FilmView>> {
    let films: Vec<Film> =
        sqlx::query_as("SELECT * FROM films ORDER BY added_at DESC").fetch_all(pool).await?;
    Ok(films.iter().map(|f| FilmView::from_film(f, POSTER_BASE)).collect())
}

pub async fn get_film(pool: &SqlitePool, id: &str) -> ApiResult<Option<FilmView>> {
    let film: Option<Film> =
        sqlx::query_as("SELECT * FROM films WHERE id = ?1").bind(id).fetch_optional(pool).await?;
    Ok(film.as_ref().map(|f| FilmView::from_film(f, POSTER_BASE)))
}

pub async fn get_film_row(pool: &SqlitePool, id: &str) -> ApiResult<Option<Film>> {
    Ok(sqlx::query_as("SELECT * FROM films WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

pub async fn delete_film(pool: &SqlitePool, id: &str) -> ApiResult<()> {
    sqlx::query("DELETE FROM films WHERE id = ?1").bind(id).execute(pool).await?;
    Ok(())
}

pub async fn list_series(pool: &SqlitePool) -> ApiResult<Vec<SeriesList>> {
    let rows: Vec<Series> =
        sqlx::query_as("SELECT * FROM series ORDER BY added_at DESC").fetch_all(pool).await?;
    Ok(rows
        .iter()
        .map(|s| SeriesList {
            id: s.id.clone(),
            title: s.title.clone(),
            year: s.year,
            poster_url: poster_url(&s.poster_path),
            added_at: s.added_at.clone(),
        })
        .collect())
}

pub async fn get_series_detail(pool: &SqlitePool, id: &str) -> ApiResult<Option<SeriesDetail>> {
    let series: Option<Series> = sqlx::query_as("SELECT * FROM series WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    let Some(series) = series else {
        return Ok(None);
    };

    let seasons: Vec<Season> =
        sqlx::query_as("SELECT * FROM seasons WHERE series_id = ?1 ORDER BY number")
            .bind(id)
            .fetch_all(pool)
            .await?;

    // One query for every episode instead of one per season (N+1). The
    // `season_id, number` order preserves the per-season numbering the UI
    // expects after grouping.
    let mut by_season: std::collections::HashMap<String, Vec<Episode>> =
        std::collections::HashMap::new();
    if !seasons.is_empty() {
        let sql = format!(
            "SELECT * FROM episodes WHERE season_id IN ({}) ORDER BY season_id, number",
            crate::utils::in_placeholders(seasons.len())
        );
        let mut query = sqlx::query_as::<_, Episode>(sqlx::AssertSqlSafe(sql));
        for season in &seasons {
            query = query.bind(&season.id);
        }
        for episode in query.fetch_all(pool).await? {
            by_season
                .entry(episode.season_id.clone())
                .or_default()
                .push(episode);
        }
    }

    let mut season_views = Vec::new();
    for season in &seasons {
        let episodes = by_season.remove(&season.id).unwrap_or_default();
        season_views.push(SeasonView {
            id: season.id.clone(),
            number: season.number,
            episodes: episodes
                .iter()
                .map(|e| EpisodeView::from_episode(e, POSTER_BASE))
                .collect(),
        });
    }

    Ok(Some(SeriesDetail {
        id: series.id.clone(),
        title: series.title.clone(),
        description: series.description.clone(),
        year: series.year,
        poster_url: poster_url(&series.poster_path),
        backdrop_url: poster_url(&series.backdrop_path),
        added_at: series.added_at.clone(),
        seasons: season_views,
    }))
}

pub async fn get_series_row(pool: &SqlitePool, id: &str) -> ApiResult<Option<Series>> {
    Ok(sqlx::query_as("SELECT * FROM series WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

pub async fn delete_series(pool: &SqlitePool, id: &str) -> ApiResult<()> {
    sqlx::query("DELETE FROM series WHERE id = ?1").bind(id).execute(pool).await?;
    Ok(())
}

pub async fn get_episode_row(pool: &SqlitePool, id: &str) -> ApiResult<Option<Episode>> {
    Ok(sqlx::query_as("SELECT * FROM episodes WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

pub async fn get_episode_season_series(pool: &SqlitePool, episode_id: &str) -> ApiResult<Option<(Episode, Season, Series)>> {
    let episode: Option<Episode> = sqlx::query_as("SELECT * FROM episodes WHERE id = ?1")
        .bind(episode_id)
        .fetch_optional(pool)
        .await?;
    let Some(episode) = episode else { return Ok(None) };
    let season: Option<Season> = sqlx::query_as("SELECT * FROM seasons WHERE id = ?1")
        .bind(&episode.season_id)
        .fetch_optional(pool)
        .await?;
    let Some(season) = season else { return Ok(None) };
    let series: Option<Series> = sqlx::query_as("SELECT * FROM series WHERE id = ?1")
        .bind(&season.series_id)
        .fetch_optional(pool)
        .await?;
    let Some(series) = series else { return Ok(None) };
    Ok(Some((episode, season, series)))
}

/// Delete the retained source files of every episode of a series.
///
/// A multi-episode source is shared by several rows and must be removed only
/// once (hence DISTINCT). `storage::remove_owned_file` refuses paths outside
/// the data directory, so a poisoned row can never escape storage. An empty
/// `file_path` is skipped by the query itself.
pub async fn remove_series_sources(
    pool: &SqlitePool,
    data_dir: &std::path::Path,
    series_id: &str,
) -> ApiResult<()> {
    let sources: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT e.file_path FROM episodes e
         JOIN seasons s ON s.id = e.season_id
         WHERE s.series_id = ?1 AND e.file_path <> ''",
    )
    .bind(series_id)
    .fetch_all(pool)
    .await?;
    for source in &sources {
        crate::services::storage::remove_owned_file(data_dir, source);
    }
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

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("zef-src-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// Seed a show whose episodes share one file, have a solo file, an empty
    /// path and an escaping path.
    async fn seed(pool: &SqlitePool) {
        sqlx::query("INSERT INTO series (id, title) VALUES ('s', 'Show')")
            .execute(pool).await.unwrap();
        sqlx::query("INSERT INTO seasons (id, series_id, number) VALUES ('se', 's', 1)")
            .execute(pool).await.unwrap();
        for (i, (id, path)) in [
            ("e1", "shared.mkv"),
            ("e2", "shared.mkv"),   // multi-episode file: one disk file, two rows
            ("e3", "solo.mkv"),
            ("e4", ""),             // row without a retained source
            ("e5", "../escape.mkv"), // poisoned row: outside the data dir
        ]
        .into_iter()
        .enumerate()
        {
            sqlx::query("INSERT INTO episodes (id, season_id, number, file_path) VALUES (?1, 'se', ?2, ?3)")
                .bind(id)
                .bind(i as i64 + 1)
                .bind(path)
                .execute(pool)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn series_sources_are_freed_once_and_never_escape() {
        let pool = pool().await;
        seed(&pool).await;
        let data = temp_dir("series");
        let parent = data.parent().unwrap().to_path_buf();

        std::fs::write(data.join("shared.mkv"), b"a").unwrap();
        std::fs::write(data.join("solo.mkv"), b"b").unwrap();
        std::fs::write(parent.join("escape.mkv"), b"c").unwrap();

        remove_series_sources(&pool, &data, "s").await.expect("cleanup");
        // Shared file (two rows) and the solo file are gone; the empty path
        // is a no-op; the escaping path was never touched.
        assert!(!data.join("shared.mkv").exists());
        assert!(!data.join("solo.mkv").exists());
        assert!(parent.join("escape.mkv").exists());

        // Idempotent: a second pass (rows already deleted) still succeeds.
        remove_series_sources(&pool, &data, "s").await.expect("second pass");
        remove_series_sources(&pool, &data, "missing").await.expect("unknown series");

        let _ = std::fs::remove_dir_all(&data);
        let _ = std::fs::remove_file(parent.join("escape.mkv"));
    }
}
