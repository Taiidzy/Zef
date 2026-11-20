//! Favorites ("My List") routes: list, add, remove for the current user.

use crate::auth::session::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::models::favorite::{AddFavoriteRequest, Favorite, FavoriteView};
use crate::services::media;
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::Json;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/", axum::routing::get(list).post(add))
        .route("/{media_type}/{media_id}", axum::routing::delete(remove))
}

async fn list(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
) -> ApiResult<Json<Vec<FavoriteView>>> {
    let rows: Vec<Favorite> =
        sqlx::query_as("SELECT * FROM favorites WHERE user_id = ?1 ORDER BY added_at DESC")
            .bind(auth.user.id)
            .fetch_all(&state.pool)
            .await?;

    let mut items = Vec::new();
    for row in rows {
        let (media_type, media_id, title, year, poster_url) = match row.media_type.as_str() {
            "film" => match media::get_film(&state.pool, &row.media_id).await? {
                Some(f) => (row.media_type, f.id, f.title, f.year, f.poster_url),
                None => continue,
            },
            "series" => match media::get_series_row(&state.pool, &row.media_id).await? {
                Some(s) => (
                    row.media_type,
                    s.id,
                    s.title,
                    s.year,
                    media::poster_url(&s.poster_path),
                ),
                None => continue,
            },
            _ => continue,
        };
        items.push(FavoriteView {
            media_type,
            media_id,
            title,
            year,
            poster_url,
            added_at: row.added_at,
        });
    }
    Ok(Json(items))
}

async fn add(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Json(req): Json<AddFavoriteRequest>,
) -> ApiResult<axum::http::StatusCode> {
    if req.media_type != "film" && req.media_type != "series" {
        return Err(ApiError::bad_request("Invalid media type"));
    }
    // Ensure the referenced media exists.
    let exists = match req.media_type.as_str() {
        "film" => media::get_film_row(&state.pool, &req.media_id).await?.is_some(),
        "series" => media::get_series_row(&state.pool, &req.media_id).await?.is_some(),
        _ => false,
    };
    if !exists {
        return Err(ApiError::NotFound);
    }

    sqlx::query(
        "INSERT INTO favorites (user_id, media_type, media_id) VALUES (?1, ?2, ?3)
         ON CONFLICT(user_id, media_type, media_id) DO NOTHING",
    )
    .bind(auth.user.id)
    .bind(&req.media_type)
    .bind(&req.media_id)
    .execute(&state.pool)
    .await?;

    Ok(axum::http::StatusCode::NO_CONTENT)
}

async fn remove(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path((media_type, media_id)): Path<(String, String)>,
) -> ApiResult<axum::http::StatusCode> {
    sqlx::query("DELETE FROM favorites WHERE user_id = ?1 AND media_type = ?2 AND media_id = ?3")
        .bind(auth.user.id)
        .bind(&media_type)
        .bind(&media_id)
        .execute(&state.pool)
        .await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
