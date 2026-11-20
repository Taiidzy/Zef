//! Authentication routes: setup, login, logout, status.

use crate::auth::passwords;
use crate::auth::session::{self, COOKIE_NAME};
use crate::error::{ApiError, ApiResult};
use crate::models::user::PublicUser;
use crate::state::AppState;
use axum::extract::State;
use axum::http::header::{COOKIE as H_COOKIE, SET_COOKIE};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/status", get(status))
        .route("/setup_required", get(setup_required))
        .route("/setup", post(setup))
        .route("/login", post(login))
        .route("/logout", post(logout))
}

fn set_session_cookie(state: &Arc<AppState>, token: &str) -> String {
    let max_age = state.config.session_ttl_days * 86400;
    let secure = if state.config.cookie_secure { "; Secure" } else { "" };
    format!(
        "{COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
    )
}

fn clear_session_cookie() -> String {
    format!("{COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}

async fn status(
    State(state): State<Arc<AppState>>,
    parts: axum::http::request::Parts,
) -> Response {
    let cookie = parts.headers.get(H_COOKIE).and_then(|h| h.to_str().ok());
    let cookies = crate::utils::parse_cookies(cookie);
    let token = cookies.get(COOKIE_NAME);
    if let Some(token) = token {
        if let Some((user, csrf)) = session::get_user_by_token(&state.pool, token).await.ok().flatten() {
            return Json(json!({ "authenticated": true, "user": PublicUser::from(user), "csrf": csrf }))
                .into_response();
        }
    }
    Json(json!({ "authenticated": false, "user": null, "csrf": null })).into_response()
}

#[derive(Debug, Deserialize)]
struct SetupRequest {
    username: String,
    password: String,
    email: Option<String>,
}

async fn setup_required(State(state): State<Arc<AppState>>) -> Response {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    let locked: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM settings WHERE key = 'setup_complete'")
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    let required = count == 0 && locked == 0;
    Json(json!({ "setup_required": required })).into_response()
}

/// Atomic creation of the first (admin) user.
async fn setup(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SetupRequest>,
) -> ApiResult<Response> {
    if req.username.trim().is_empty() || req.password.len() < 6 {
        return Err(ApiError::bad_request("Username required and password must be at least 6 characters"));
    }

    let mut tx = state.pool.begin().await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *tx)
        .await?;
    let locked: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM settings WHERE key = 'setup_complete'")
        .fetch_one(&mut *tx)
        .await?;
    if count > 0 || locked > 0 {
        return Err(ApiError::Conflict("Initial setup already completed".to_string()));
    }

    let email = req.email.clone();
    let hash = passwords::hash_password(&req.password)?;
    let result = sqlx::query("INSERT INTO users (username, email, password_hash, role) VALUES (?1, ?2, ?3, 'admin')")
        .bind(req.username.trim())
        .bind(email)
        .bind(&hash)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO settings (key, value) VALUES ('setup_complete', '1')")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let user_id = result.last_insert_rowid();
    let sess = session::create_session(&state.pool, user_id, &state.config).await?;
    let cookie = set_session_cookie(&state, &sess.token);

    Ok((
        StatusCode::OK,
        [(SET_COOKIE, cookie)],
        Json(json!({
            "user": PublicUser { id: user_id, username: req.username.trim().to_string(), email: req.email, role: "admin".into(), created_at: String::new() },
            "csrf": sess.csrf
        })),
    )
        .into_response())
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

async fn login(
    State(state): State<Arc<AppState>>,
    Json(req): Json<LoginRequest>,
) -> ApiResult<Response> {
    let user = sqlx::query_as::<_, crate::models::user::User>("SELECT * FROM users WHERE username = ?1")
        .bind(req.username.trim())
        .fetch_optional(&state.pool)
        .await?
        .ok_or(ApiError::Unauthorized)?;

    if !passwords::verify_password(&req.password, &user.password_hash) {
        return Err(ApiError::Unauthorized);
    }

    let sess = session::create_session(&state.pool, user.id, &state.config).await?;
    let cookie = set_session_cookie(&state, &sess.token);

    Ok(([
        (SET_COOKIE, cookie),
    ], Json(json!({ "user": PublicUser::from(user), "csrf": sess.csrf }))).into_response())
}

async fn logout(
    State(state): State<Arc<AppState>>,
    parts: axum::http::request::Parts,
) -> ApiResult<Response> {
    let cookie = parts.headers.get(H_COOKIE).and_then(|h| h.to_str().ok());
    let cookies = crate::utils::parse_cookies(cookie);
    if let Some(token) = cookies.get(COOKIE_NAME) {
        session::delete_session(&state.pool, token).await?;
    }
    Ok(([(SET_COOKIE, clear_session_cookie())], StatusCode::NO_CONTENT).into_response())
}
