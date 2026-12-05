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
