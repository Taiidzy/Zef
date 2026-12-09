//! Private proxy for RGB Controller. Browser clients submit only sampled RGB;
//! controller address and credentials never leave the server.
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::{extract::State, http::StatusCode, Json};
use serde::Deserialize;
use std::sync::Arc;

pub fn router() -> axum::Router<Arc<AppState>> { axum::Router::new().route("/color", axum::routing::post(set_color)) }
#[derive(Deserialize)] struct Color { r: u8, g: u8, b: u8 }

async fn set_color(State(state): State<Arc<AppState>>, Json(c): Json<Color>) -> ApiResult<StatusCode> {
    let (base, token) = crate::services::settings::rgb_credentials(&state.pool, &state.config).await?;
    let Some(base) = base else { return Err(ApiError::bad_request("Ambient Light is not configured")); };
    let url = format!("{}/api/v1/commands", base.trim_end_matches('/'));
    // A hung controller must fail fast instead of holding the request open.
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|e| ApiError::External(format!("RGB client setup failed: {e}")))?;
    let mut request = client.post(url).json(&serde_json::json!({"type":"set_color","color":{"r":c.r,"g":c.g,"b":c.b}}));
    if let Some(token) = token.filter(|s| !s.is_empty()) { request = request.bearer_auth(token); }
    let response = request.send().await.map_err(|e| ApiError::External(format!("RGB Controller unavailable: {e}")))?;
    if !response.status().is_success() { return Err(ApiError::External(format!("RGB Controller rejected color ({})", response.status()))); }
    Ok(StatusCode::NO_CONTENT)
}
