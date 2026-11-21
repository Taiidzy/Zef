use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Film {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub year: Option<i64>,
    pub duration_seconds: Option<i64>,
    pub file_path: String,
    pub original_name: Option<String>,
    pub container_format: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub added_at: String,
}

/// Payload returned to the frontend (no raw server filesystem paths).
#[derive(Debug, Serialize)]
pub struct FilmView {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub year: Option<i64>,
    pub duration_seconds: Option<i64>,
    pub container_format: Option<String>,
    pub poster_url: Option<String>,
    /// Wide backdrop/banner; `None` when only a poster exists.
    pub backdrop_url: Option<String>,
    pub added_at: String,
}

impl FilmView {
    pub fn from_film(f: &Film, base_poster: &str) -> Self {
        Self {
            id: f.id.clone(),
            title: f.title.clone(),
            description: f.description.clone(),
            year: f.year,
            duration_seconds: f.duration_seconds,
            container_format: f.container_format.clone(),
            poster_url: f.poster_path.as_ref().map(|p| format!("{base_poster}{p}")),
            backdrop_url: f.backdrop_path.as_ref().map(|p| format!("{base_poster}{p}")),
            added_at: f.added_at.clone(),
        }
    }
}


