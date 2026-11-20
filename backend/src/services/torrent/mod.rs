//! qBittorrent Web API client.
//!
//! Credentials are read from runtime settings on every operation so that
//! changes made by an admin take effect immediately. Credentials are never
//! exposed to the frontend.

use crate::config::Config;
use crate::error::{ApiError, ApiResult};
use crate::services::settings;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Debug, Clone, Deserialize)]
pub struct TorrentInfo {
    pub hash: String,
    pub name: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub dlspeed: i64,
    #[serde(default)]
    pub upspeed: i64,
    #[serde(default)]
    pub downloaded: i64,
    #[serde(default)]
    pub ratio: f64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub save_path: String,
    #[serde(default)]
    pub content_path: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub eta: i64,
    #[serde(default)]
    pub num_seeds: i64,
    #[serde(default)]
    pub num_leechs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentFile {
    pub index: i64,
    pub name: String,
    pub size: i64,
    pub progress: f64,
    pub priority: i64,
}

pub struct QbClient {
    pool: SqlitePool,
    config: Arc<Config>,
    http: reqwest::Client,
    sid: Mutex<Option<String>>,
}

fn encode_form(fields: &[(&str, &str)]) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in fields {
        ser.append_pair(k, v);
    }
    ser.finish()
}

impl QbClient {
    pub fn new(pool: SqlitePool, config: Arc<Config>) -> Self {
        Self {
            pool,
            config,
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .expect("reqwest client"),
            sid: Mutex::new(None),
        }
    }

    async fn creds(&self) -> ApiResult<settings::QbCreds> {
        settings::qb_creds(&self.pool, &self.config).await
    }

    async fn sid(&self) -> ApiResult<String> {
        {
            let guard = self.sid.lock().await;
            if let Some(s) = guard.as_ref() {
                return Ok(s.clone());
            }
        }
        self.login().await
    }

    async fn login(&self) -> ApiResult<String> {
        let creds = self.creds().await?;
        let login_url = format!("{}/api/v2/auth/login", creds.url.trim_end_matches('/'));
        let body = encode_form(&[
            ("username", creds.username.as_str()),
            ("password", creds.password.as_str()),
        ]);
        let resp = self
            .http
            .post(&login_url)
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| ApiError::External(format!("qb connect failed: {e}")))?;

        let cookie = resp.headers().get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(|v| v.split(';').find(|part| part.trim_start().starts_with("SID=")).map(str::trim).map(str::to_owned));
        let text = resp.text().await.unwrap_or_default();
        if !text.starts_with("Ok") {
            return Err(ApiError::External("qBittorrent login failed".into()));
        }
        let sid = cookie.ok_or_else(|| ApiError::External("qBittorrent did not return a session cookie".into()))?;
        *self.sid.lock().await = Some(sid.clone());
        Ok(sid)
    }

    async fn auth_header(&self) -> ApiResult<(String, String)> {
        let sid = self.sid().await?;
        let creds = self.creds().await?;
        let referer = format!("{}/", creds.url.trim_end_matches('/'));
        Ok((sid, referer))
    }

    async fn post_form(&self, action: &str, fields: &[(&str, &str)]) -> ApiResult<reqwest::Response> {
        let creds = self.creds().await?;
        let url = format!("{}/api/v2/{action}", creds.url.trim_end_matches('/'));
        let (sid, referer) = self.auth_header().await?;
        let body = encode_form(fields);
        self.http
            .post(&url)
            .header("Cookie", &sid)
            .header("Referer", &referer)
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| ApiError::External(format!("qb {action}: {e}")))
    }

    pub async fn check_health(&self) -> ApiResult<String> {
        let creds = self.creds().await?;
        let url = format!("{}/api/v2/app/version", creds.url.trim_end_matches('/'));
        let (sid, referer) = self.auth_header().await?;
        let resp = self
            .http
            .get(&url)
            .header("Cookie", &sid)
            .header("Referer", &referer)
            .send()
            .await
            .map_err(|e| ApiError::External(format!("qb unreachable: {e}")))?;
        let text = resp.text().await.unwrap_or_default();
        if text.trim().is_empty() {
            return Err(ApiError::External("qBittorrent returned empty version".into()));
        }
        Ok(text.trim().to_string())
    }

    pub async fn torrents(&self) -> ApiResult<Vec<TorrentInfo>> {
        let creds = self.creds().await?;
        let url = format!(
            "{}/api/v2/torrents/info?filter=all",
            creds.url.trim_end_matches('/')
        );
        let (sid, referer) = self.auth_header().await?;
        let resp = self
            .http
            .get(&url)
            .header("Cookie", &sid)
            .header("Referer", &referer)
            .send()
            .await
            .map_err(|e| ApiError::External(format!("qb torrents: {e}")))?;
        let data: Vec<TorrentInfo> = resp
            .json()
            .await
            .map_err(|e| ApiError::External(format!("qb parse: {e}")))?;
        Ok(data)
    }

    pub async fn add_magnets(&self, urls: &[String], category: Option<&str>) -> ApiResult<()> {
        let joined = urls.join("\n");
        let mut fields: Vec<(&str, &str)> = vec![("urls", &joined)];
        if let Some(c) = category {
            fields.push(("category", c));
        }
        let resp = self.post_form("torrents/add", &fields).await?;
        if !resp.status().is_success() {
            return Err(ApiError::External(format!("qb add failed: {}", resp.status())));
        }
        Ok(())
    }

    pub async fn add_torrent_file(
        &self,
        bytes: Vec<u8>,
        filename: &str,
        category: Option<&str>,
    ) -> ApiResult<()> {
        let creds = self.creds().await?;
        let url = format!("{}/api/v2/torrents/add", creds.url.trim_end_matches('/'));
        let (sid, referer) = self.auth_header().await?;
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(filename.to_string())
            .mime_str("application/x-bittorrent")
            .unwrap();
        let mut form = reqwest::multipart::Form::new().part("torrents", part);
        if let Some(c) = category {
            form = form.text("category", c.to_string());
        }
        let resp = self
            .http
            .post(&url)
            .header("Cookie", &sid)
            .header("Referer", &referer)
            .multipart(form)
            .send()
            .await
            .map_err(|e| ApiError::External(format!("qb add file: {e}")))?;
        if !resp.status().is_success() {
            return Err(ApiError::External(format!("qb add file failed: {}", resp.status())));
        }
        Ok(())
    }

    /// List the individual files of a torrent (qBittorrent `torrents/files`).
    pub async fn files(&self, hash: &str) -> ApiResult<Vec<TorrentFile>> {
        let creds = self.creds().await?;
        let url = format!(
            "{}/api/v2/torrents/files?hash={}",
            creds.url.trim_end_matches('/'),
            hash
        );
        let (sid, referer) = self.auth_header().await?;
        let resp = self
            .http
            .get(&url)
            .header("Cookie", &sid)
            .header("Referer", &referer)
            .send()
            .await
            .map_err(|e| ApiError::External(format!("qb files: {e}")))?;
        let data: Vec<TorrentFile> = resp
            .json()
            .await
            .map_err(|e| ApiError::External(format!("qb files parse: {e}")))?;
        Ok(data)
    }

    /// Set download priority for specific files (0 = skip, 1 = normal,
    /// 6 = high, 7 = maximum). This enables selective download.
    pub async fn set_file_priority(
        &self,
        hash: &str,
        ids: &[i64],
        priority: i64,
    ) -> ApiResult<()> {
        let ids_joined = ids
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("|");
        let priority_str = priority.to_string();
        self.post_form(
            "torrents/filePrio",
            &[("hash", hash), ("id", &ids_joined), ("priority", &priority_str)],
        )
        .await?;
        Ok(())
    }

    pub async fn pause(&self, hashes: &[String]) -> ApiResult<()> {
        self.post_form("torrents/pause", &[("hashes", &hashes.join("|"))]).await?;
        Ok(())
    }

    pub async fn resume(&self, hashes: &[String]) -> ApiResult<()> {
        self.post_form("torrents/resume", &[("hashes", &hashes.join("|"))]).await?;
        Ok(())
    }

    pub async fn delete(&self, hashes: &[String], delete_files: bool) -> ApiResult<()> {
        let df = if delete_files { "true" } else { "false" };
        self.post_form("torrents/delete", &[("hashes", &hashes.join("|")), ("deleteFiles", df)]).await?;
        Ok(())
    }
}

