//! Favorites ("My List") routes: list, add, remove for the current user.

use crate::auth::session::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::models::favorite::{AddFavoriteRequest, Favorite, FavoriteView};
use crate::models::film::Film;
use crate::models::series::Series;
use crate::services::media;
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::Json;
use std::collections::HashMap;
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

    // Batch the lookups: one query per media type instead of one per row (N+1).
    let film_ids: Vec<&str> = rows
        .iter()
        .filter(|f| f.media_type == "film")
        .map(|f| f.media_id.as_str())
        .collect();
    let series_ids: Vec<&str> = rows
        .iter()
        .filter(|f| f.media_type == "series")
        .map(|f| f.media_id.as_str())
        .collect();

    let mut films: HashMap<String, Film> = HashMap::new();
    if !film_ids.is_empty() {
        let sql = format!(
            "SELECT * FROM films WHERE id IN ({})",
            crate::utils::in_placeholders(film_ids.len())
        );
        let mut query = sqlx::query_as::<_, Film>(sqlx::AssertSqlSafe(sql));
        for id in &film_ids {
            query = query.bind(*id);
        }
        for film in query.fetch_all(&state.pool).await? {
            films.insert(film.id.clone(), film);
        }
    }

    let mut series_map: HashMap<String, Series> = HashMap::new();
    if !series_ids.is_empty() {
        let sql = format!(
            "SELECT * FROM series WHERE id IN ({})",
            crate::utils::in_placeholders(series_ids.len())
        );
        let mut query = sqlx::query_as::<_, Series>(sqlx::AssertSqlSafe(sql));
        for id in &series_ids {
            query = query.bind(*id);
        }
        for series in query.fetch_all(&state.pool).await? {
            series_map.insert(series.id.clone(), series);
        }
    }

    let mut items = Vec::new();
    for row in rows {
        let (media_type, media_id, title, year, poster_url) = match row.media_type.as_str() {
            "film" => match films.get(&row.media_id) {
                Some(f) => (
                    row.media_type.clone(),
                    f.id.clone(),
                    f.title.clone(),
                    f.year,
                    media::poster_url(&f.poster_path),
                ),
                None => continue,
            },
            "series" => match series_map.get(&row.media_id) {
                Some(s) => (
                    row.media_type.clone(),
                    s.id.clone(),
                    s.title.clone(),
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
