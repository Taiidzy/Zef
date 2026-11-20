use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Favorite {
    pub id: i64,
    pub user_id: i64,
    pub media_type: String,
    pub media_id: String,
    pub added_at: String,
}

/// Payload returned to the frontend with resolved display metadata.
#[derive(Debug, Serialize)]
pub struct FavoriteView {
    pub media_type: String,
    pub media_id: String,
    pub title: String,
    pub year: Option<i64>,
    pub poster_url: Option<String>,
    pub added_at: String,
}

#[derive(Debug, Deserialize)]
pub struct AddFavoriteRequest {
    pub media_type: String,
    pub media_id: String,
}
