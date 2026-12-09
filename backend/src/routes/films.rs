//! Films routes: list, view, update metadata, poster upload, delete.

use crate::error::{ApiError, ApiResult};
use crate::models::film::FilmView;
use crate::services::{media, posters, storage};
use crate::state::AppState;
use axum::body::Bytes;
use axum::extract::{Multipart, Path, State};
use axum::Json;
use serde::Deserialize;
use std::sync::Arc;
use uuid::Uuid;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/", axum::routing::get(list))
        .route(
            "/{id}",
            axum::routing::get(get_one)
                .patch(update_one)
                .delete(delete_one),
        )
        .route("/{id}/poster", axum::routing::post(upload_poster))
        .route("/{id}/backdrop", axum::routing::post(upload_backdrop))
}

async fn list(State(state): State<Arc<AppState>>) -> ApiResult<Json<Vec<FilmView>>> {
    Ok(Json(media::list_films(&state.pool).await?))
}

async fn get_one(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<FilmView>> {
    let film = media::get_film(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
    Ok(Json(film))
}

#[derive(Debug, Deserialize)]
pub struct UpdateFilmPayload {
    pub title: Option<String>,
    pub description: Option<String>,
    pub year: Option<i64>,
}

async fn update_one(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateFilmPayload>,
) -> ApiResult<Json<FilmView>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    let film = media::get_film_row(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
    let title = req.title.filter(|t| !t.trim().is_empty()).unwrap_or(film.title);
    let description = req.description.or(film.description);
    let year = req.year.or(film.year);

    sqlx::query("UPDATE films SET title=?1, description=?2, year=?3 WHERE id=?4")
        .bind(&title)
        .bind(&description)
        .bind(year)
        .bind(&id)
        .execute(&state.pool)
        .await?;

    let updated = media::get_film(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
    Ok(Json(updated))
}

fn poster_extension(ctype: Option<&str>) -> &'static str {
    match ctype.unwrap_or("") {
        "image/png" => "png",
        "image/webp" => "webp",
        _ => "jpg",
    }
}

/// Saves an uploaded image and returns its relative storage filename.
async fn save_image(state: &AppState, data: Bytes, ctype: String) -> ApiResult<String> {
    let ext = poster_extension(Some(&ctype));
    let rel = format!("{}.{ext}", Uuid::new_v4());
    let posters_dir = state.data_dir.join("posters");
    tokio::fs::create_dir_all(&posters_dir)
        .await
        .map_err(ApiError::Io)?;
    tokio::fs::write(posters_dir.join(&rel), &data)
        .await
        .map_err(ApiError::Io)?;
    Ok(rel)
}

async fn upload_poster(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    mut mp: Multipart,
) -> ApiResult<Json<FilmView>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    media::get_film_row(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;

    let mut uploaded: Option<(Bytes, String)> = None;
    while let Some(field) = mp.next_field().await.map_err(|e| ApiError::bad_request(e.to_string()))? {
        if field.name() == Some("poster") {
            let ctype = field.content_type().map(|s| s.to_string());
            let data = field.bytes().await.map_err(|e| ApiError::bad_request(e.to_string()))?;
            if data.is_empty() {
                return Err(ApiError::bad_request("Empty poster file"));
            }
            uploaded = Some((data, ctype.unwrap_or_default()));
        }
    }
    let Some((data, ctype)) = uploaded else {
        return Err(ApiError::bad_request("Missing poster file"));
    };

    // Persist the new poster first and drop the old blob only afterwards:
    // the previous order (delete old → write new → UPDATE) lost the poster
    // entirely when the write failed, leaving the row pointing at a file
    // that no longer existed.
    let rel = save_image(&state, data, ctype).await?;
    let old = media::get_film_row(&state.pool, &id).await?.and_then(|f| f.poster_path);
    if let Err(e) = sqlx::query("UPDATE films SET poster_path=?1 WHERE id=?2")
        .bind(&rel)
        .bind(&id)
        .execute(&state.pool)
        .await
    {
        // The row still references the old file: remove only the new blob.
        posters::remove_poster(&state.data_dir.join("posters"), &rel).await;
        return Err(e.into());
    }
    if let Some(old) = old.filter(|o| *o != rel) {
        posters::remove_poster(&state.data_dir.join("posters"), &old).await;
    }

    let updated = media::get_film(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
    Ok(Json(updated))
}

async fn upload_backdrop(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    mut mp: Multipart,
) -> ApiResult<Json<FilmView>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    media::get_film_row(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;

    let mut uploaded: Option<(Bytes, String)> = None;
    while let Some(field) = mp.next_field().await.map_err(|e| ApiError::bad_request(e.to_string()))? {
        if field.name() == Some("backdrop") {
            let ctype = field.content_type().map(|s| s.to_string());
            let data = field.bytes().await.map_err(|e| ApiError::bad_request(e.to_string()))?;
            if data.is_empty() {
                return Err(ApiError::bad_request("Empty backdrop file"));
            }
            uploaded = Some((data, ctype.unwrap_or_default()));
        }
    }
    let Some((data, ctype)) = uploaded else {
        return Err(ApiError::bad_request("Missing backdrop file"));
    };

    // Same order as the poster: persist first, drop the old blob afterwards.
    let rel = save_image(&state, data, ctype).await?;
    let old = media::get_film_row(&state.pool, &id).await?.and_then(|f| f.backdrop_path);
    if let Err(e) = sqlx::query("UPDATE films SET backdrop_path=?1 WHERE id=?2")
        .bind(&rel)
        .bind(&id)
        .execute(&state.pool)
        .await
    {
        posters::remove_poster(&state.data_dir.join("posters"), &rel).await;
        return Err(e.into());
    }
    if let Some(old) = old.filter(|o| *o != rel) {
        posters::remove_poster(&state.data_dir.join("posters"), &old).await;
    }

    let updated = media::get_film(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
    Ok(Json(updated))
}

async fn delete_one(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
) -> ApiResult<axum::http::StatusCode> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    let film = media::get_film_row(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
    // Poster/backdrop blobs live in `data/posters/` while the row stores
    // only the bare filename: `remove_owned_file(data_dir, …)` looked at
    // `data/<name>` and silently never found them.
    if let Some(poster) = &film.poster_path {
        posters::remove_poster(&state.data_dir.join("posters"), poster).await;
    }
    if let Some(backdrop) = &film.backdrop_path {
        posters::remove_poster(&state.data_dir.join("posters"), backdrop).await;
    }
    // The retained original is Zef's own imported file: freeing the film row
    // must free it too (it used to leak on disk after every delete).
    if !film.file_path.is_empty() {
        storage::remove_owned_file(&state.data_dir, &film.file_path);
    }
    // Cancel live conversions first: their worker writes back into the HLS
    // package and would recreate it as an orphan after the folder is gone.
    crate::services::variants::cancel_active_variants(&state, "film", std::slice::from_ref(&id)).await;
    // Remove the generated HLS package and its variant jobs too: they are not
    // FK-bound and would otherwise stay on disk after the film is deleted.
    let hls_paths: Vec<String> = sqlx::query_scalar(
        "SELECT hls_path FROM prepared_media WHERE media_type = 'film' AND media_id = ?1",
    )
    .bind(&id)
    .fetch_all(&state.pool)
    .await?;
    for hls in &hls_paths {
        storage::remove_owned_dir(&state.data_dir, hls).await;
    }
    sqlx::query("DELETE FROM prepared_media WHERE media_type = 'film' AND media_id = ?1")
        .bind(&id)
        .execute(&state.pool)
        .await?;
    sqlx::query("DELETE FROM prepared_variants WHERE media_type = 'film' AND media_id = ?1")
        .bind(&id)
        .execute(&state.pool)
        .await?;
    sqlx::query("DELETE FROM variant_jobs WHERE media_type = 'film' AND media_id = ?1")
        .bind(&id)
        .execute(&state.pool)
        .await?;
    media::delete_film(&state.pool, &id).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
