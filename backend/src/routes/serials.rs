//! Series routes: list, view, update metadata, poster upload, delete.

use crate::error::{ApiError, ApiResult};
use crate::models::series::{SeriesDetail, SeriesList};
use crate::services::media;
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

async fn list(State(state): State<Arc<AppState>>) -> ApiResult<Json<Vec<SeriesList>>> {
    Ok(Json(media::list_series(&state.pool).await?))
}

async fn get_one(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> ApiResult<Json<SeriesDetail>> {
    let detail = media::get_series_detail(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
    Ok(Json(detail))
}

#[derive(Debug, Deserialize)]
struct UpdateSeriesPayload {
    title: Option<String>,
    description: Option<String>,
    year: Option<i64>,
}

async fn update_one(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateSeriesPayload>,
) -> ApiResult<Json<SeriesDetail>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    let series = media::get_series_row(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
    let title = req.title.filter(|t| !t.trim().is_empty()).unwrap_or(series.title);
    let description = req.description.or(series.description);
    let year = req.year.or(series.year);

    sqlx::query("UPDATE series SET title=?1, description=?2, year=?3 WHERE id=?4")
        .bind(&title)
        .bind(&description)
        .bind(year)
        .bind(&id)
        .execute(&state.pool)
        .await?;

    let updated = media::get_series_detail(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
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
    std::fs::create_dir_all(&posters_dir).ok();
    std::fs::write(posters_dir.join(&rel), &data).map_err(ApiError::Io)?;
    Ok(rel)
}

async fn upload_poster(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    mut mp: Multipart,
) -> ApiResult<Json<SeriesDetail>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    media::get_series_row(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;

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

    if let Some(old) = media::get_series_row(&state.pool, &id).await?.and_then(|s| s.poster_path) {
        let _ = std::fs::remove_file(state.data_dir.join(old));
    }

    let rel = save_image(&state, data, ctype).await?;
    sqlx::query("UPDATE series SET poster_path=?1 WHERE id=?2")
        .bind(&rel)
        .bind(&id)
        .execute(&state.pool)
        .await?;

    let updated = media::get_series_detail(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
    Ok(Json(updated))
}

async fn upload_backdrop(
    State(state): State<Arc<AppState>>,
    auth: crate::auth::session::AuthUser,
    Path(id): Path<String>,
    mut mp: Multipart,
) -> ApiResult<Json<SeriesDetail>> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    media::get_series_row(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;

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

    if let Some(old) = media::get_series_row(&state.pool, &id).await?.and_then(|s| s.backdrop_path) {
        let _ = std::fs::remove_file(state.data_dir.join(old));
    }

    let rel = save_image(&state, data, ctype).await?;
    sqlx::query("UPDATE series SET backdrop_path=?1 WHERE id=?2")
        .bind(&rel)
        .bind(&id)
        .execute(&state.pool)
        .await?;

    let updated = media::get_series_detail(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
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
    let series = media::get_series_row(&state.pool, &id).await?.ok_or(ApiError::NotFound)?;
    if let Some(poster) = &series.poster_path {
        let p = state.data_dir.join(poster);
        let _ = std::fs::remove_file(p);
    }
    if let Some(backdrop) = &series.backdrop_path {
        let p = state.data_dir.join(backdrop);
        let _ = std::fs::remove_file(p);
    }
    media::delete_series(&state.pool, &id).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
