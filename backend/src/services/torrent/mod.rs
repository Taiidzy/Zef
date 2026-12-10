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
    /// Absolute path of the torrent content (the video file for a
    /// single-file torrent, the folder for a multi-file one). qBittorrent
    /// reports it since 4.3; older builds simply omit the field.
    #[serde(default, alias = "contentPath")]
    pub content_path: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub eta: i64,
    #[serde(default)]
    pub num_seeds: i64,
    #[serde(default)]
    pub num_leechs: i64,
    /// qBittorrent tags. The `zef` tag marks torrents added through Zef —
    /// only those are ever removed by the cleanup task. Deserialized
    /// leniently (array, single string, `null` or missing all accepted).
    #[serde(default, deserialize_with = "de_tags")]
    pub tags: Vec<String>,
}

/// Tolerant reader for qBittorrent `tags` — some builds report an array, a
/// single string, or `null`; all of those must not break the whole list.
fn de_tags<'de, D>(d: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value: Option<serde_json::Value> = Option::deserialize(d)?;
    Ok(match value {
        Some(serde_json::Value::Array(arr)) => arr
            .into_iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        Some(serde_json::Value::String(s)) => {
            s.split_whitespace().map(String::from).collect()
        }
        _ => Vec::new(),
    })
}

/// Tag applied to every torrent Zef adds to qBittorrent.
pub const ZEF_TAG: &str = "zef";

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
    /// (base url, session cookie). The url is part of the key so that
    /// changing `qb_url` in settings never reuses a cookie issued by the
    /// previous server.
    sid: Mutex<Option<(String, String)>>,
}

fn encode_form(fields: &[(&str, &str)]) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in fields {
        ser.append_pair(k, v);
    }
    ser.finish()
}

/// Extract the session cookie (`name=value`) from a single raw
/// `Set-Cookie` header value, regardless of the cookie's name.
///
/// qBittorrent <= 4.x issues a cookie named `SID`; 5.2+ issues
/// `QBT_SID_<port>`. We take the first `name=value` component,
/// which works for both.
fn parse_set_cookie(value: &str) -> Option<String> {
    value
        .split(';')
        .next()
        .map(str::trim)
        .filter(|comp| {
            let mut it = comp.splitn(2, '=');
            matches!((it.next(), it.next()), (Some(k), Some(v)) if !k.is_empty() && !v.is_empty())
        })
        .map(str::to_owned)
}

/// Whether a qBittorrent login response is successful.
///
/// Older versions (<= 4.x) return HTTP 200 with a body of `Ok.`;
/// newer versions (5.2+) return HTTP 204 No Content with an empty
/// body. Any other status is treated as a failure.
fn login_response_ok(status: reqwest::StatusCode, body: &str) -> bool {
    match status.as_u16() {
        200 => body.trim_start().starts_with("Ok"),
        204 => true,
        _ => false,
    }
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
        let creds = self.creds().await?;
        let url = creds.url.trim_end_matches('/').to_string();
        {
            let guard = self.sid.lock().await;
            if let Some((sid_url, cookie)) = guard.as_ref()
                && *sid_url == url
            {
                return Ok(cookie.clone());
            }
        }
        // No cookie yet, or `qb_url` changed since the last login: the old
        // cookie was issued by another server and must not be reused.
        self.login().await
    }

    async fn login(&self) -> ApiResult<String> {
        let creds = self.creds().await?;
        let base = creds.url.trim_end_matches('/').to_string();
        let login_url = format!("{base}/api/v2/auth/login");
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

        // Reject any HTTP error status before inspecting the body.
        let status = resp.status();
        if !status.is_success() {
            return Err(ApiError::External(format!(
                "qBittorrent login failed: {status}"
            )));
        }

        // Accept both legacy (200 + "Ok.") and modern (204 + empty body)
        // success responses and keep masking nothing.
        // Extract the cookie from headers first, since `text()` consumes resp.
        let cookie = resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(parse_set_cookie);
        let text = resp.text().await.unwrap_or_default();
        if !login_response_ok(status, &text) {
            return Err(ApiError::External("qBittorrent login failed".into()));
        }

        // The cookie name differs between versions: extract whichever
        // `name=value` the server returns, rather than hardcoding `SID`.
        let sid = cookie.ok_or_else(|| {
            ApiError::External("qBittorrent did not return a session cookie".into())
        })?;
        *self.sid.lock().await = Some((base, sid.clone()));
        Ok(sid)
    }

    async fn auth_header(&self) -> ApiResult<(String, String)> {
        let sid = self.sid().await?;
        let creds = self.creds().await?;
        let referer = format!("{}/", creds.url.trim_end_matches('/'));
        Ok((sid, referer))
    }

    /// Drop a specific session cookie — and only if it is still the cached
    /// one, so a concurrent re-login is not clobbered.
    async fn invalidate(&self, sid: &str) {
        let mut guard = self.sid.lock().await;
        if guard.as_ref().is_some_and(|(_, cookie)| cookie == sid) {
            *guard = None;
        }
    }

    /// Send an authorized request, re-authenticating exactly once when
    /// qBittorrent rejects the cached session. `build` receives the session
    /// cookie and referer of the current attempt.
    async fn send_authorized(
        &self,
        action: &str,
        build: impl Fn(&str, &str) -> reqwest::RequestBuilder,
    ) -> ApiResult<reqwest::Response> {
        let (sid, referer) = self.auth_header().await?;
        let resp = build(&sid, &referer)
            .send()
            .await
            .map_err(|e| ApiError::External(format!("qb {action}: {e}")))?;
        if !matches!(resp.status().as_u16(), 401 | 403) {
            return Ok(resp);
        }
        // The cached session died — qBittorrent was restarted or upgraded
        // and invalidated the cookie. Drop exactly that cookie and retry
        // once with a fresh login instead of failing every operation until
        // Zef itself is restarted.
        self.invalidate(&sid).await;
        let (sid, referer) = self.auth_header().await?;
        let resp = build(&sid, &referer)
            .send()
            .await
            .map_err(|e| ApiError::External(format!("qb {action}: {e}")))?;
        if matches!(resp.status().as_u16(), 401 | 403) {
            return Err(ApiError::External(format!(
                "qb {action}: session rejected after re-login ({})",
                resp.status()
            )));
        }
        Ok(resp)
    }

    async fn post_form(&self, action: &str, fields: &[(&str, &str)]) -> ApiResult<reqwest::Response> {
        let creds = self.creds().await?;
        let url = format!("{}/api/v2/{action}", creds.url.trim_end_matches('/'));
        let body = encode_form(fields);
        self.send_authorized(action, |sid, referer| {
            self.http
                .post(&url)
                .header("Cookie", sid)
                .header("Referer", referer)
                .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(body.clone())
        })
        .await
    }

    pub async fn check_health(&self) -> ApiResult<String> {
        let creds = self.creds().await?;
        let url = format!("{}/api/v2/app/version", creds.url.trim_end_matches('/'));
        let resp = self
            .send_authorized("health", |sid, referer| {
                self.http.get(&url).header("Cookie", sid).header("Referer", referer)
            })
            .await?;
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
        let resp = self
            .send_authorized("torrents", |sid, referer| {
                self.http.get(&url).header("Cookie", sid).header("Referer", referer)
            })
            .await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(ApiError::External(format!("qb torrents: http {status}")));
        }
        let data: Vec<TorrentInfo> = serde_json::from_str(&text).map_err(|e| {
            // Show the actual payload so a flaky reverse proxy (HTML error
            // page, auth challenge, …) is distinguishable from a schema issue.
            let snippet: String = text.chars().take(300).collect();
            ApiError::External(format!("qb parse: {e}; body starts with: {snippet:?}"))
        })?;
        Ok(data)
    }

    pub async fn add_magnets(&self, urls: &[String], category: Option<&str>) -> ApiResult<()> {
        let joined = urls.join("\n");
        // The tag records provenance in qBittorrent itself, so it survives
        // Zef restarts and works for both magnets and .torrent uploads.
        let mut fields: Vec<(&str, &str)> = vec![("urls", &joined), ("tags", ZEF_TAG)];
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
        let resp = self
            .send_authorized("add file", |sid, referer| {
                // Rebuilt per attempt: a retry must not reuse a consumed
                // multipart body.
                let part = reqwest::multipart::Part::bytes(bytes.clone())
                    .file_name(filename.to_string())
                    .mime_str("application/x-bittorrent")
                    .unwrap();
                let mut form = reqwest::multipart::Form::new().part("torrents", part);
                form = form.text("tags", ZEF_TAG.to_string());
                if let Some(c) = category {
                    form = form.text("category", c.to_string());
                }
                self.http
                    .post(&url)
                    .header("Cookie", sid)
                    .header("Referer", referer)
                    .multipart(form)
            })
            .await?;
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
        let resp = self
            .send_authorized("files", |sid, referer| {
                self.http.get(&url).header("Cookie", sid).header("Referer", referer)
            })
            .await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(ApiError::External(format!("qb files: http {status}")));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_legacy_sid_cookie() {
        // qBittorrent <= 4.x: SID cookie.
        let value = "SID=abc123def456; path=/; HttpOnly";
        assert_eq!(
            parse_set_cookie(value).as_deref(),
            Some("SID=abc123def456")
        );
    }

    #[test]
    fn extracts_modern_qbt_sid_cookie() {
        // qBittorrent 5.2+: QBT_SID_<port> cookie.
        let value = "QBT_SID_8080=xyz789; path=/; SameSite=Lax";
        assert_eq!(
            parse_set_cookie(value).as_deref(),
            Some("QBT_SID_8080=xyz789")
        );
    }

    #[test]
    fn parse_set_cookie_returns_none_when_no_value() {
        // A header without a `name=value` pair (e.g. only a flag) is ignored.
        assert_eq!(parse_set_cookie("HttpOnly; path=/"), None);
        assert_eq!(parse_set_cookie("SID=; path=/"), None);
    }

    #[test]
    fn legacy_login_200_with_ok_body_is_success() {
        assert!(login_response_ok(reqwest::StatusCode::OK, "Ok."));
        assert!(login_response_ok(reqwest::StatusCode::OK, "  Ok."));
    }

    #[test]
    fn legacy_login_200_with_fails_body_is_failure() {
        // qBittorrent <= 4.x returns "Fails." on a failed login.
        assert!(!login_response_ok(reqwest::StatusCode::OK, "Fails."));
    }

    #[test]
    fn modern_login_204_empty_body_is_success() {
        assert!(login_response_ok(reqwest::StatusCode::NO_CONTENT, ""));
    }

    #[test]
    fn non_2xx_status_is_failure() {
        assert!(!login_response_ok(reqwest::StatusCode::UNAUTHORIZED, ""));
        assert!(!login_response_ok(reqwest::StatusCode::FORBIDDEN, "Ok."));
        assert!(!login_response_ok(reqwest::StatusCode::BAD_REQUEST, "Fails."));
    }

    // ---- End-to-end tests against a mock qBittorrent server ----

    use std::collections::HashMap;
    use std::net::SocketAddr;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum MockKind {
        /// qBittorrent <= 4.x: HTTP 200 + body "Ok." + `SID` cookie.
        Legacy,
        /// qBittorrent 5.2+: HTTP 204 + empty body + `QBT_SID_<port>` cookie.
        Modern,
        /// Issues a new cookie per login, then rejects the first session with
        /// 403 — simulating a qBittorrent restart that invalidated it.
        Expiring,
    }

    /// A minimal fake qBittorrent web API that records the `Cookie` header it
    /// receives on the torrent-list request.
    struct MockQb {
        listener: TcpListener,
        addr: SocketAddr,
        kind: MockKind,
        seen_cookie: Arc<std::sync::Mutex<Option<String>>>,
        logins: Arc<std::sync::Mutex<u32>>,
    }

    impl MockQb {
        async fn spawn(
            kind: MockKind,
            seen_cookie: Arc<std::sync::Mutex<Option<String>>>,
            logins: Arc<std::sync::Mutex<u32>>,
        ) -> SocketAddr {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let qb = MockQb { listener, addr, kind, seen_cookie, logins };
            tokio::spawn(async move {
                qb.serve().await;
            });
            addr
        }

        async fn serve(self) {
            let kind = self.kind;
            let cookie_name = format!("QBT_SID_{}", self.addr.port());
            let seen_cookie = self.seen_cookie.clone();
            let logins = self.logins.clone();
            loop {
                let Ok((sock, _)) = self.listener.accept().await else {
                    break;
                };
                let seen_cookie = seen_cookie.clone();
                let cookie_name = cookie_name.clone();
                let logins = logins.clone();
                tokio::spawn(async move {
                    handle_conn(sock, kind, &cookie_name, &seen_cookie, &logins).await;
                });
            }
        }
    }

    async fn handle_conn(
        mut sock: TcpStream,
        kind: MockKind,
        cookie_name: &str,
        seen_cookie: &Arc<std::sync::Mutex<Option<String>>>,
        logins: &Arc<std::sync::Mutex<u32>>,
    ) {
        let (request_line, headers, _body) = read_http_request(&mut sock).await;
        let path = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("/")
            .split('?')
            .next()
            .unwrap_or("/");

        if path == "/api/v2/auth/login" {
            let n = {
                let mut count = logins.lock().unwrap();
                *count += 1;
                *count
            };
            // Distinguish the two response formats that the fix must accept.
            match kind {
                MockKind::Legacy => {
                    write_http_response(
                        &mut sock,
                        "200 OK",
                        &[("Set-Cookie", "SID=legacytoken; path=/; HttpOnly")],
                        b"Ok.",
                    )
                    .await;
                }
                MockKind::Modern => {
                    let cookie = format!("{cookie_name}=moderntoken; path=/; HttpOnly");
                    write_http_response(
                        &mut sock,
                        "204 No Content",
                        &[("Set-Cookie", &cookie)],
                        b"",
                    )
                    .await;
                }
                MockKind::Expiring => {
                    let cookie = format!("SID=token{n}; path=/; HttpOnly");
                    write_http_response(
                        &mut sock,
                        "200 OK",
                        &[("Set-Cookie", &cookie)],
                        b"Ok.",
                    )
                    .await;
                }
            }
        } else if path == "/api/v2/torrents/info" {
            // For requirement 4: the session cookie must be forwarded.
            if let Some(cookie) = headers.get("cookie") {
                *seen_cookie.lock().unwrap() = Some(cookie.clone());
            }
            // The first session was invalidated by a "restart": reject it so
            // the client must re-login and retry.
            let stale = kind == MockKind::Expiring
                && headers
                    .get("cookie")
                    .map(|c| c.contains("token1"))
                    .unwrap_or(false);
            if stale {
                write_http_response(&mut sock, "403 Forbidden", &[], b"").await;
            } else {
                let body = br#"[{"hash":"0123456789abcdef0123456789abcdef","name":"Big Buck Bunny"}]"#;
                write_http_response(
                    &mut sock,
                    "200 OK",
                    &[("Content-Type", "application/json")],
                    body,
                )
                .await;
            }
        } else {
            write_http_response(&mut sock, "404 Not Found", &[], b"").await;
        }
    }

    async fn read_http_request(sock: &mut TcpStream) -> (String, HashMap<String, String>, Vec<u8>) {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        loop {
            let n = sock.read(&mut tmp).await.unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let header_end = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4).unwrap_or(buf.len());
        let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let body = buf[header_end..].to_vec();

        let mut lines = head.split("\r\n");
        let request_line = lines.next().unwrap_or_default().to_string();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some(i) = line.find(':') {
                headers.insert(line[..i].trim().to_ascii_lowercase(), line[i + 1..].trim().to_string());
            }
        }
        (request_line, headers, body)
    }

    async fn write_http_response(sock: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &[u8]) {
        let mut resp = format!("HTTP/1.1 {status}\r\n");
        for (k, v) in headers {
            resp.push_str(&format!("{k}: {v}\r\n"));
        }
        resp.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        sock.write_all(resp.as_bytes()).await.unwrap();
        sock.write_all(body).await.unwrap();
        let _ = sock.shutdown().await;
    }

    /// Serializes tests that mutate process-global environment variables.
    static ENV_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();

    /// Serialized under ENV_LOCK; single-threaded writes to env vars.
    async fn run_integration(kind: MockKind) {
        let _guard = ENV_LOCK
            .get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            // Recover from a poisoned lock left by an earlier panic, if any.
            .unwrap_or_else(|e| e.into_inner());

        let seen_cookie = Arc::new(std::sync::Mutex::new(None));
        let logins = Arc::new(std::sync::Mutex::new(0));
        let addr = MockQb::spawn(kind, seen_cookie.clone(), logins).await;

        // Serialized under ENV_LOCK; single-threaded writes to env vars.
        unsafe {
            std::env::set_var("QBITTORRENT_URL", format!("http://{addr}"));
            std::env::set_var("QBITTORRENT_USERNAME", "admin");
            std::env::set_var("QBITTORRENT_PASSWORD", "secret");
        }

        let client = QbClient::new(memory_pool().await, test_config());

        // Requirement 5: the full path — login, cookie forwarding, and the
        // actual torrent-list synchronization — must succeed.
        let torrents = client.torrents().await.expect("torrent sync should succeed");
        assert_eq!(torrents.len(), 1, "expected one torrent from mock");
        assert_eq!(torrents[0].name, "Big Buck Bunny");

        // Requirement 4: the session cookie must be sent on the torrents request.
        let sent = seen_cookie.lock().unwrap().clone();
        let sent = sent.expect("session cookie was not forwarded to torrents request");
        match kind {
            MockKind::Legacy => assert!(sent.contains("SID="), "expected legacy cookie in request, got {sent:?}"),
            MockKind::Modern => assert!(sent.contains("QBT_SID_"), "expected modern cookie in request, got {sent:?}"),
            MockKind::Expiring => unreachable!("run_integration is only used for legacy/modern"),
        }
    }

    #[tokio::test]
    async fn modern_qb_auth_and_torrent_sync() {
        run_integration(MockKind::Modern).await;
    }

    #[tokio::test]
    async fn legacy_qb_auth_and_torrent_sync() {
        run_integration(MockKind::Legacy).await;
    }

    /// A qBittorrent restart invalidates the cookie Zef cached. Before the
    /// fix the SID was written once and never refreshed, so every download
    /// operation failed until Zef itself was restarted.
    #[tokio::test]
    async fn expired_session_is_re_logged_in_automatically() {
        let _guard = ENV_LOCK
            .get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let seen_cookie = Arc::new(std::sync::Mutex::new(None));
        let logins = Arc::new(std::sync::Mutex::new(0));
        let addr = MockQb::spawn(MockKind::Expiring, seen_cookie.clone(), logins.clone()).await;

        unsafe {
            std::env::set_var("QBITTORRENT_URL", format!("http://{addr}"));
            std::env::set_var("QBITTORRENT_USERNAME", "admin");
            std::env::set_var("QBITTORRENT_PASSWORD", "secret");
        }

        let client = QbClient::new(memory_pool().await, test_config());

        let torrents = client
            .torrents()
            .await
            .expect("an invalidated session must be re-established transparently");
        assert_eq!(torrents.len(), 1);
        assert_eq!(
            *logins.lock().unwrap(),
            2,
            "the 403 must trigger exactly one re-login and one retry"
        );
    }

    /// Changing `qb_url` in settings must not carry the old server's cookie
    /// to the new server.
    #[tokio::test]
    async fn changing_the_qb_url_re_logins_against_the_new_server() {
        let _guard = ENV_LOCK
            .get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let cookie_a = Arc::new(std::sync::Mutex::new(None));
        let logins_a = Arc::new(std::sync::Mutex::new(0));
        let addr_a = MockQb::spawn(MockKind::Legacy, cookie_a, logins_a.clone()).await;
        let cookie_b = Arc::new(std::sync::Mutex::new(None));
        let logins_b = Arc::new(std::sync::Mutex::new(0));
        let addr_b = MockQb::spawn(MockKind::Legacy, cookie_b, logins_b.clone()).await;

        unsafe {
            std::env::set_var("QBITTORRENT_URL", format!("http://{addr_a}"));
            std::env::set_var("QBITTORRENT_USERNAME", "admin");
            std::env::set_var("QBITTORRENT_PASSWORD", "secret");
        }

        let client = QbClient::new(memory_pool().await, test_config());
        client.torrents().await.expect("first server must work");
        assert_eq!(*logins_a.lock().unwrap(), 1);
        assert_eq!(*logins_b.lock().unwrap(), 0);

        // The admin repoints Zef at another qBittorrent instance.
        unsafe {
            std::env::set_var("QBITTORRENT_URL", format!("http://{addr_b}"));
        }
        client.torrents().await.expect("second server must work");
        assert_eq!(
            *logins_b.lock().unwrap(),
            1,
            "the cookie from server A must never be sent to server B"
        );
    }

    async fn memory_pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(2)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    fn test_config() -> Arc<Config> {
        Arc::new(Config {
            addr: "127.0.0.1:0".into(),
            data_dir: PathBuf::from("/tmp/zef-test-data"),
            database_path: PathBuf::from("/tmp/zef-test-data/db/zef.sqlite3"),
            legacy_database_path: None,
            cookie_secure: false,
            session_ttl_days: 30,
            transcode_max_concurrent: 2,
            transcoding_enabled: true,
            transcode_max_resolution: 1080,
            ffmpeg_path: "ffmpeg".into(),
            ffprobe_path: "ffprobe".into(),
            video_encoder: zef_media::prep::ENCODER_X264.into(),
            rgb_controller_url: None,
            rgb_controller_token: None,
            transcoder: crate::config::TranscoderConfig::disabled(),
        })
    }
}

