use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct WatchProgress {
    pub id: i64,
    pub user_id: i64,
    pub media_type: String,
    pub media_id: String,
    pub position_seconds: f64,
    pub duration_seconds: Option<f64>,
    pub completed: i64,
    pub last_watched_at: String,
}

#[derive(Debug, Serialize)]
pub struct WatchProgressView {
    pub media_type: String,
    pub media_id: String,
    pub position_seconds: f64,
    pub duration_seconds: Option<f64>,
    pub completed: bool,
    pub last_watched_at: String,
}

impl WatchProgressView {
    pub fn from_row(p: &WatchProgress) -> Self {
        Self {
            media_type: p.media_type.clone(),
            media_id: p.media_id.clone(),
            position_seconds: p.position_seconds,
            duration_seconds: p.duration_seconds,
            completed: p.completed != 0,
            last_watched_at: p.last_watched_at.clone(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct SaveProgressRequest {
    pub media_type: String,
    pub media_id: String,
    pub position_seconds: f64,
    pub duration_seconds: Option<f64>,
}
