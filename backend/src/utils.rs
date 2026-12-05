//! Small shared helpers.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, Local};
use rand::RngCore;

/// Generate a cryptographically-random URL-safe token (32 bytes).
pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Current local time as RFC3339 string.
pub fn now_rfc3339() -> String {
    let now: DateTime<Local> = Local::now();
    now.to_rfc3339()
}

/// Current local time + duration, RFC3339 string.
pub fn now_plus_seconds(secs: i64) -> String {
    let now: DateTime<Local> = Local::now();
    (now + chrono::Duration::seconds(secs)).to_rfc3339()
}

/// `?,?,?` — placeholders for an `IN (…)` clause with `n` bound values.
/// Keeps batched lookups to one round trip instead of one query per row.
pub fn in_placeholders(n: usize) -> String {
    (0..n).map(|_| "?").collect::<Vec<_>>().join(",")
}

/// Parse a `Cookie` header value into a map of name -> value.
pub fn parse_cookies(header: Option<&str>) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    if let Some(h) = header {
        for pair in h.split(';') {
            let pair = pair.trim();
            if let Some((k, v)) = pair.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    map
}
