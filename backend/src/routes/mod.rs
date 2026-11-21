//! API router assembly and CSRF protection middleware.

use crate::auth::session::COOKIE_NAME;
use crate::error::ApiError;
use crate::state::AppState;
use crate::utils;
use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Router;
use std::sync::Arc;

pub(crate) mod auth;
pub(crate) mod ambient;
pub(crate) mod downloads;
pub(crate) mod favorites;
pub(crate) mod films;
pub(crate) mod media;
pub(crate) mod player;
pub(crate) mod serials;
pub(crate) mod settings;
pub(crate) mod system;
pub(crate) mod tasks;
pub(crate) mod users;
pub(crate) mod uploads;
pub(crate) mod variants;
pub(crate) mod watch;

const PUBLIC_POST_PATHS: &[&str] = &[
    "/api/auth/login",
    "/api/auth/setup",
    "/api/auth/status",
    "/api/auth/setup_required",
];

async fn csrf_guard(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    if method == Method::GET || method == Method::HEAD || method == Method::OPTIONS {
        return next.run(req).await;
    }
    if PUBLIC_POST_PATHS.iter().any(|p| path.starts_with(p)) {
        return next.run(req).await;
    }

    // Require a valid CSRF token header matching the session.
    let cookie = req.headers().get(header::COOKIE).and_then(|h| h.to_str().ok());
    let cookies = utils::parse_cookies(cookie);
    let Some(token) = cookies.get(COOKIE_NAME) else {
        // No session -> the handler itself will reject with 401.
        return next.run(req).await;
    };

    let header_token = req.headers().get("x-csrf-token").and_then(|h| h.to_str().ok());
    if let Some(header_token) = header_token {
        use crate::auth::session::get_user_by_token;
        if let Ok(Some((_user, csrf))) = get_user_by_token(&state.pool, token).await {
            if csrf == header_token {
                return next.run(req).await;
            }
        }
    }

    (StatusCode::FORBIDDEN, "CSRF validation failed").into_response()
}

/// API data must never be available merely because a client can guess an ID.
/// Individual handlers still perform admin checks for mutations/settings.
async fn require_session(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    if req.uri().path().starts_with("/api/auth/") {
        return next.run(req).await;
    }
    let cookie = req.headers().get(header::COOKIE).and_then(|h| h.to_str().ok());
    let cookies = utils::parse_cookies(cookie);
    let Some(token) = cookies.get(COOKIE_NAME) else {
        return ApiError::Unauthorized.into_response();
    };
    match crate::auth::session::get_user_by_token(&state.pool, token).await {
        Ok(Some(_)) => next.run(req).await,
        _ => ApiError::Unauthorized.into_response(),
    }
}

/// Build the full HTTP router including the API and the (optional) frontend
/// static file serving.
pub fn build_router(state: Arc<AppState>) -> Router<Arc<AppState>> {
    let api = Router::new()
        .nest("/api/auth", auth::router())
        .nest("/api/ambient", ambient::router())
        .nest("/api/users", users::router())
        .nest("/api/films", films::router())
        .nest("/api/serials", serials::router())
        .nest("/api/favorites", favorites::router())
        .nest("/api/watch", watch::router())
        .nest("/api/downloads", downloads::router())
        .nest("/api/uploads", uploads::router())
        .nest("/api/tasks", tasks::router())
        .nest("/api/variants", variants::router())
        .nest("/api/player", player::router())
        .nest("/api/settings", settings::router())
        .nest("/api/system", system::router())
        .nest("/api/media", media::router());

    let api = api
        .layer(axum::middleware::from_fn_with_state(state.clone(), require_session))
        .layer(axum::middleware::from_fn_with_state(state.clone(), csrf_guard));

    let static_dir = std::path::Path::new("frontend/dist");
    if static_dir.exists() {
        let fallback = axum::routing::get(move |_req: Request| async move {
            let index = static_dir.join("index.html");
            match tokio::fs::read(&index).await {
                Ok(body) => (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/html")],
                    body,
                ).into_response(),
                Err(_) => ApiError::NotFound.into_response(),
            }
        });
        Router::new()
            .merge(api)
            .nest_service(
                "/assets",
                tower_http::services::ServeDir::new(static_dir.join("assets")),
            )
            .fallback(fallback)
    } else {
        api
    }
}
