//! Session management: create/validate/delete opaque session tokens.

use crate::config::Config;
use crate::error::{ApiError, ApiResult};
use crate::models::user::User;
use crate::state::AppState;
use crate::utils;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use sqlx::SqlitePool;
use std::sync::Arc;

pub struct Session {
    pub token: String,
    pub csrf: String,
}

/// Authenticated user extracted from the session cookie.
pub struct AuthUser {
    pub user: User,
}

pub const COOKIE_NAME: &str = "zef_session";

fn cookie_header(parts: &Parts) -> Option<&str> {
    parts
        .headers
        .get(axum::http::header::COOKIE)
        .and_then(|h| h.to_str().ok())
}

pub async fn create_session(
    pool: &SqlitePool,
    user_id: i64,
    config: &Config,
) -> ApiResult<Session> {
    let token = utils::random_token();
    let csrf = utils::random_token();
    let expires = utils::now_plus_seconds(config.session_ttl_days * 86400);

    sqlx::query(
        "INSERT INTO sessions (token, user_id, csrf, expires_at) VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(&token)
    .bind(user_id)
    .bind(&csrf)
    .bind(&expires)
    .execute(pool)
    .await?;

    Ok(Session { token, csrf })
}

pub async fn get_user_by_token(
    pool: &SqlitePool,
    token: &str,
) -> ApiResult<Option<(User, String)>> {
    let row: Option<(String, String, i64)> = sqlx::query_as(
        "SELECT csrf, expires_at, user_id FROM sessions WHERE token = ?1",
    )
    .bind(token)
    .fetch_optional(pool)
    .await?;

    let Some((csrf, expires, user_id)) = row else {
        return Ok(None);
    };

    if let Ok(exp) = chrono::DateTime::parse_from_rfc3339(&expires) {
        if exp < chrono::Utc::now() {
            return Ok(None);
        }
    }

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = ?1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;

    Ok(user.map(|u| (u, csrf)))
}

pub async fn delete_session(pool: &SqlitePool, token: &str) -> ApiResult<()> {
    sqlx::query("DELETE FROM sessions WHERE token = ?1")
        .bind(token)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_all_user_sessions(pool: &SqlitePool, user_id: i64) -> ApiResult<()> {
    sqlx::query("DELETE FROM sessions WHERE user_id = ?1")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(())
}

impl FromRequestParts<Arc<AppState>> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let cookie = cookie_header(parts).ok_or(ApiError::Unauthorized)?;
        let cookies = utils::parse_cookies(Some(cookie));
        let token = cookies.get(COOKIE_NAME).ok_or(ApiError::Unauthorized)?;

        let Some((user, csrf)) = get_user_by_token(&state.pool, token).await? else {
            return Err(ApiError::Unauthorized);
        };

        // CSRF validation is performed by the route middleware before
        // extractors run; handlers only need the authenticated user.
        let _ = csrf;
        Ok(Self { user })
    }
}
