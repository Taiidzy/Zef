//! User administration routes (admin only).

use crate::auth::passwords;
use crate::auth::session::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::models::user::{CreateUserRequest, PublicUser};
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> {
    axum::Router::new()
        .route("/", axum::routing::get(list).post(create))
        .route("/me", axum::routing::patch(update_me))
        .route("/{id}", axum::routing::patch(update_one).delete(delete_one))
        .route("/{id}/reset-password", axum::routing::post(reset_password))
}

fn ensure_admin(auth: &AuthUser) -> ApiResult<()> {
    if !auth.user.is_admin() {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

async fn list(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
) -> ApiResult<Json<Vec<PublicUser>>> {
    ensure_admin(&auth)?;
    let users: Vec<crate::models::user::User> =
        sqlx::query_as("SELECT * FROM users ORDER BY id").fetch_all(&state.pool).await?;
    Ok(Json(users.into_iter().map(PublicUser::from).collect()))
}

async fn create(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Json(req): Json<CreateUserRequest>,
) -> ApiResult<Json<PublicUser>> {
    ensure_admin(&auth)?;
    if req.username.trim().is_empty() || req.password.len() < 6 {
        return Err(ApiError::bad_request("Username required and password must be at least 6 characters"));
    }
    let role = req.role.clone().unwrap_or_else(|| "user".into());
    if role != "admin" && role != "user" {
        return Err(ApiError::bad_request("Invalid role"));
    }
    let hash = passwords::hash_password(&req.password)?;
    let result = sqlx::query("INSERT INTO users (username, email, password_hash, role) VALUES (?1, ?2, ?3, ?4)")
        .bind(req.username.trim())
        .bind(req.email)
        .bind(&hash)
        .bind(&role)
        .execute(&state.pool)
        .await
        .map_err(|e| {
            if e.to_string().contains("UNIQUE") {
                ApiError::Conflict("Username already exists".to_string())
            } else {
                ApiError::Db(e)
            }
        })?;
    let id = result.last_insert_rowid();
    let user = sqlx::query_as::<_, crate::models::user::User>("SELECT * FROM users WHERE id = ?1")
        .bind(id)
        .fetch_one(&state.pool)
        .await?;
    Ok(Json(PublicUser::from(user)))
}

#[derive(Debug, Deserialize)]
struct UpdateUserPayload {
    role: Option<String>,
    email: Option<String>,
}

async fn update_one(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(req): Json<UpdateUserPayload>,
) -> ApiResult<Json<PublicUser>> {
    ensure_admin(&auth)?;
    if id == auth.user.id && req.role.is_some() && req.role.as_deref() != Some("admin") {
        return Err(ApiError::bad_request("You cannot change your own role"));
    }
    if let Some(role) = &req.role {
        if role != "admin" && role != "user" {
            return Err(ApiError::bad_request("Invalid role"));
        }
        sqlx::query("UPDATE users SET role = ?1 WHERE id = ?2")
            .bind(role)
            .bind(id)
            .execute(&state.pool)
            .await?;
    }
    if let Some(email) = &req.email {
        sqlx::query("UPDATE users SET email = ?1 WHERE id = ?2")
            .bind(email)
            .bind(id)
            .execute(&state.pool)
            .await?;
    }
    let user = sqlx::query_as::<_, crate::models::user::User>("SELECT * FROM users WHERE id = ?1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(PublicUser::from(user)))
}

async fn delete_one(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<axum::http::StatusCode> {
    ensure_admin(&auth)?;
    if id == auth.user.id {
        return Err(ApiError::bad_request("You cannot delete your own account"));
    }
    let admins: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE role = 'admin'")
        .fetch_one(&state.pool)
        .await?;
    let target_role: Option<String> = sqlx::query_scalar("SELECT role FROM users WHERE id = ?1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
    if target_role.as_deref() == Some("admin") && admins <= 1 {
        return Err(ApiError::bad_request("Cannot delete the last administrator"));
    }
    sqlx::query("DELETE FROM users WHERE id = ?1").bind(id).execute(&state.pool).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct ResetPasswordPayload {
    password: String,
}

async fn reset_password(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(req): Json<ResetPasswordPayload>,
) -> ApiResult<axum::http::StatusCode> {
    ensure_admin(&auth)?;
    if req.password.len() < 6 {
        return Err(ApiError::bad_request("Password must be at least 6 characters"));
    }
    let hash = passwords::hash_password(&req.password)?;
    let result = sqlx::query("UPDATE users SET password_hash = ?1 WHERE id = ?2")
        .bind(&hash)
        .bind(id)
        .execute(&state.pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    // Invalidate existing sessions of that user.
    crate::auth::session::delete_all_user_sessions(&state.pool, id).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct UpdateMePayload {
    email: Option<String>,
    current_password: Option<String>,
    new_password: Option<String>,
}

async fn update_me(
    State(state): State<Arc<AppState>>,
    auth: AuthUser,
    Json(req): Json<UpdateMePayload>,
) -> ApiResult<Json<PublicUser>> {
    // Optionally change password.
    if req.new_password.is_some() {
        let current = req.current_password.clone().unwrap_or_default();
        if !passwords::verify_password(&current, &auth.user.password_hash) {
            return Err(ApiError::Unauthorized);
        }
        if req.new_password.as_ref().map(|p| p.len()).unwrap_or(0) < 6 {
            return Err(ApiError::bad_request("New password must be at least 6 characters"));
        }
        let hash = passwords::hash_password(req.new_password.as_ref().unwrap())?;
        sqlx::query("UPDATE users SET password_hash = ?1 WHERE id = ?2")
            .bind(&hash)
            .bind(auth.user.id)
            .execute(&state.pool)
            .await?;
    }
    if let Some(email) = &req.email {
        sqlx::query("UPDATE users SET email = ?1 WHERE id = ?2")
            .bind(email)
            .bind(auth.user.id)
            .execute(&state.pool)
            .await?;
    }
    let user = sqlx::query_as::<_, crate::models::user::User>("SELECT * FROM users WHERE id = ?1")
        .bind(auth.user.id)
        .fetch_one(&state.pool)
        .await?;
    Ok(Json(PublicUser::from(user)))
}

