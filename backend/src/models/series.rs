use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Series {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub year: Option<i64>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub added_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Season {
    pub id: String,
    pub series_id: String,
    pub number: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Episode {
    pub id: String,
    pub season_id: String,
    pub number: i64,
    pub title: Option<String>,
    pub duration_seconds: Option<i64>,
    pub file_path: String,
    pub original_name: Option<String>,
    pub container_format: Option<String>,
    /// Relative filename below `data/posters`, generated from the episode
    /// video at import time. `None` renders the UI placeholder.
    pub poster_path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct EpisodeView {
    pub id: String,
    pub number: i64,
    pub title: Option<String>,
    pub duration_seconds: Option<i64>,
    pub container_format: Option<String>,
    /// Poster for this exact episode (never the series poster).
    pub poster_url: Option<String>,
}

impl EpisodeView {
    pub fn from_episode(e: &Episode, poster_base: &str) -> Self {
        Self {
            id: e.id.clone(),
            number: e.number,
            title: e.title.clone(),
            duration_seconds: e.duration_seconds,
            container_format: e.container_format.clone(),
            poster_url: e.poster_path.as_ref().map(|p| format!("{poster_base}{p}")),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SeasonView {
    pub id: String,
    pub number: i64,
    pub episodes: Vec<EpisodeView>,
}

#[derive(Debug, Serialize)]
pub struct SeriesDetail {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub year: Option<i64>,
    pub poster_url: Option<String>,
    /// Wide backdrop/banner; `None` when only a poster exists.
    pub backdrop_url: Option<String>,
    pub added_at: String,
    pub seasons: Vec<SeasonView>,
}

#[derive(Debug, Serialize)]
pub struct SeriesList {
    pub id: String,
    pub title: String,
    pub year: Option<i64>,
    pub poster_url: Option<String>,
    pub added_at: String,
}
