//! Application configuration loaded from environment variables.
//! Operational settings that can be changed by admins at runtime are stored
//! in the `settings` table and expose via the [crate::services::settings].

use std::path::PathBuf;

fn env_flag(keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|key| {
        std::env::var(key).ok().map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
    })
}

fn env_text(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        std::env::var(key)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    })
}

/// How the backend reaches the separate transcoder service.
#[derive(Debug, Clone)]
pub struct TranscoderConfig {
    /// Global environment switch (`transcode`). The runtime settings switch
    /// (`transcoding_enabled`) still applies on top of it.
    pub enabled: bool,
    /// `local_transcode`: the service runs on the same machine as the backend.
    pub local: bool,
    /// `server_transcode`: host/IP of the remote service.
    pub server: Option<String>,
    pub port: u16,
    /// `TRANSCODER_LOCAL_URL` overrides the derived loopback URL (Docker uses
    /// `http://transcoder:4041`).
    pub local_url: Option<String>,
    /// Shared secret sent to the service (`TRANSCODER_TOKEN` on both sides).
    pub token: Option<String>,
    /// Address the *transcoder* must use to pull source files from this
    /// backend. Must be reachable from the other machine in remote mode.
    pub internal_base_url: String,
    /// Capability token protecting the source endpoint. Random per process.
    pub internal_token: String,
}

impl TranscoderConfig {
    /// A deterministic disabled configuration, useful for tests and for
    /// call sites that do not exercise live transcoding.
    #[allow(dead_code)]
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            local: true,
            server: None,
            port: 4041,
            local_url: None,
            token: None,
            internal_base_url: "http://127.0.0.1:4040".into(),
            internal_token: "test-token".into(),
        }
    }

    /// `disabled`, `local`, `remote` or `misconfigured`.
    pub fn mode(&self) -> &'static str {
        if !self.enabled {
            "disabled"
        } else if self.local {
            "local"
        } else if self.server.is_some() {
            "remote"
        } else {
            "misconfigured"
        }
    }

    /// Base URL of the transcoder API.
    pub fn base_url(&self) -> Result<String, String> {
        if !self.enabled {
            return Err("transcoding is disabled (transcode=false)".into());
        }
        if self.local {
            if let Some(url) = &self.local_url {
                return Ok(url.trim_end_matches('/').to_string());
            }
            return Ok(format!("http://127.0.0.1:{}", self.port));
        }
        let server = self
            .server
            .as_deref()
            .ok_or_else(|| "server_transcode is not configured".to_string())?;
        if server.starts_with("http://") || server.starts_with("https://") {
            let mut base = server.trim_end_matches('/').to_string();
            // Append the port only when the URL does not already carry one.
            let authority = base.split("://").nth(1).unwrap_or("");
            let host_port = authority.rsplit('/').next().unwrap_or("");
            let has_port = if let Some(rest) = host_port.strip_prefix('[') {
                // Bracketed IPv6: `[::1]` has no port, `[::1]:4041` does.
                rest.contains("]:")
            } else {
                host_port
                    .rsplit_once(':')
                    .map(|(_, p)| p.parse::<u16>().is_ok())
                    .unwrap_or(false)
            };
            if !has_port {
                base.push_str(&format!(":{}", self.port));
            }
            Ok(base)
        } else if let Some((host, port)) = server.rsplit_once(':') {
            // Bare `host:port`; IPv6 addresses must be bracketed.
            if !host.is_empty() && port.parse::<u16>().is_ok() {
                Ok(format!("http://{server}"))
            } else {
                Ok(format!("http://{}:{}", server, self.port))
            }
        } else {
            Ok(format!("http://{}:{}", server, self.port))
        }
    }

    /// URL the backend uses on its own loopback for the source endpoint.
    pub fn internal_source_url(&self, media_type: &str, media_id: &str) -> String {
        format!(
            "{}/api/internal/source/{}/{}?token={}",
            self.internal_base_url.trim_end_matches('/'),
            media_type,
            media_id,
            self.internal_token
        )
    }

    /// URL the transcoder uses to pull an arbitrary file *inside* the data
    /// directory — the import source (a just-copied download file) and the
    /// variant source both need this: neither is library media yet.
    ///
    /// Returns `None` for anything that is not a plain relative path, so a
    /// malformed path can never become a request for a file outside `data/`.
    pub fn internal_file_url(&self, rel: &std::path::Path) -> Option<String> {
        use percent_encoding::utf8_percent_encode;
        // Keep separators readable; everything else (spaces, unicode, `?`,
        // `#`) is percent-encoded.
        const SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
            .remove(b'.')
            .remove(b'-')
            .remove(b'_')
            .remove(b'~');
        let mut encoded = String::new();
        for component in rel.components() {
            match component {
                std::path::Component::Normal(seg) => {
                    if !encoded.is_empty() {
                        encoded.push('/');
                    }
                    encoded.push_str(&utf8_percent_encode(&seg.to_string_lossy(), SEGMENT).to_string());
                }
                _ => return None,
            }
        }
        if encoded.is_empty() {
            return None;
        }
        Some(format!(
            "{}/api/internal/file/{}?token={}",
            self.internal_base_url.trim_end_matches('/'),
            encoded,
            utf8_percent_encode(&self.internal_token, SEGMENT),
        ))
    }

    /// In remote mode the transcoder cannot reach `127.0.0.1`; fail loudly
    /// instead of silently starting a job that can never read the file.
    pub fn validate_for_mode(&self) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        let base = self.base_url()?;
        if !self.local {
            let host = self.internal_base_url.to_ascii_lowercase();
            if host.contains("127.0.0.1") || host.contains("localhost") || host.contains("[::1]") {
                return Err(format!(
                    "remote transcoding is enabled but ZEF_INTERNAL_BASE_URL ({}) points at loopback; set it to an address reachable from {}",
                    self.internal_base_url, base
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Bind address, e.g. 127.0.0.1:4040
    pub addr: String,
    /// Root for every piece of mutable application data.
    pub data_dir: PathBuf,
    /// SQLite database, always kept below `data_dir`.
    pub database_path: PathBuf,
    /// An old database location to copy on first start. It is never removed.
    pub legacy_database_path: Option<PathBuf>,
    /// Whether cookies should be marked Secure.
    pub cookie_secure: bool,
    /// Session lifetime in days.
    pub session_ttl_days: i64,
    /// Maximum concurrent ffmpeg transcode jobs.
    pub transcode_max_concurrent: usize,
    /// Initial setting only; an admin can override it in SQLite.
    pub transcoding_enabled: bool,
    /// Initial ceiling for generated quality variants.
    pub transcode_max_resolution: u32,
    /// Path to ffmpeg binary.
    pub ffmpeg_path: String,
    /// Path to ffprobe binary.
    pub ffprobe_path: String,
    /// Video encoder for local (in-process) preparation: `libx264` or
    /// `h264_nvenc`. The external transcoder resolves its own setting.
    pub video_encoder: String,
    /// RGB controller API base URL, optional: Ambient Light is inert without it.
    pub rgb_controller_url: Option<String>,
    /// Private server-to-server credential; never serialized to the browser.
    pub rgb_controller_token: Option<String>,
    /// Separate on-the-fly transcoding service.
    pub transcoder: TranscoderConfig,
}

impl Config {
    pub fn from_env() -> Self {
        let addr = std::env::var("ZEF_ADDR").unwrap_or_else(|_| "127.0.0.1:4040".into());
        // DATA_DIR is the public configuration name. Keep ZEF_DATA_DIR as a
        // compatibility alias for existing deployments.
        let data_dir = PathBuf::from(
            std::env::var("DATA_DIR")
                .or_else(|_| std::env::var("ZEF_DATA_DIR"))
                .unwrap_or_else(|_| "data".into()),
        );
        let legacy_database_path = std::env::var("ZEF_DATABASE").ok().map(PathBuf::from);
        let database_path = data_dir.join("db").join("zef.sqlite3");
        let cookie_secure = std::env::var("ZEF_COOKIE_SECURE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let session_ttl_days = std::env::var("ZEF_SESSION_TTL_DAYS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30);
        let transcode_max_concurrent = std::env::var("ZEF_TRANSCODE_MAX_CONCURRENT")
            .or_else(|_| std::env::var("MAX_TRANSCODE_SESSIONS"))
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2);
        let transcoding_enabled = std::env::var("TRANSCODING_ENABLED")
            .or_else(|_| std::env::var("ZEF_TRANSCODING_ENABLED"))
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(true);
        let transcode_max_resolution = std::env::var("MAX_TRANSCODE_RESOLUTION")
            .or_else(|_| std::env::var("ZEF_TRANSCODE_MAX_RESOLUTION"))
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|v| matches!(*v, 360 | 480 | 720 | 1080 | 2160))
            .unwrap_or(1080);
        let ffmpeg_path = std::env::var("ZEF_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let ffprobe_path = std::env::var("ZEF_FFPROBE").unwrap_or_else(|_| "ffprobe".into());
        let video_encoder = std::env::var("ZEF_VIDEO_ENCODER")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| zef_media::prep::ENCODER_X264.into());
        let rgb_controller_url = std::env::var("ZEF_RGB_CONTROLLER_URL")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let rgb_controller_token = std::env::var("ZEF_RGB_CONTROLLER_TOKEN")
            .ok()
            .filter(|s| !s.is_empty());

        // `transcode` is the master switch from the deployment `.env`.
        // Without it the existing playback mechanism is used unchanged.
        let transcode_enabled = env_flag(&["transcode", "TRANSCODE"])
            .or_else(|| env_flag(&["ZEF_LIVE_TRANSCODE"]))
            .unwrap_or(false);
        let local_transcode = env_flag(&["local_transcode", "LOCAL_TRANSCODE"]).unwrap_or(true);
        let server_transcode = env_text(&["server_transcode", "SERVER_TRANSCODE"]);
        let transcoder_port = std::env::var("TRANSCODER_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .filter(|p| *p > 0)
            .unwrap_or(4041);
        let transcoder_local_url = env_text(&["TRANSCODER_LOCAL_URL"]);
        let transcoder_token = env_text(&["TRANSCODER_TOKEN"]);
        let internal_base_url = env_text(&["ZEF_INTERNAL_BASE_URL"]).unwrap_or_else(|| {
            let port = addr
                .rsplit(':')
                .next()
                .and_then(|p| p.parse::<u16>().ok())
                .unwrap_or(4040);
            format!("http://127.0.0.1:{port}")
        });
        let internal_token = env_text(&["ZEF_INTERNAL_TOKEN"]).unwrap_or_else(|| {
            use uuid::Uuid;
            format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
        });
        let transcoder = TranscoderConfig {
            enabled: transcode_enabled,
            local: local_transcode,
            server: server_transcode,
            port: transcoder_port,
            local_url: transcoder_local_url,
            token: transcoder_token,
            internal_base_url: internal_base_url.trim_end_matches('/').to_string(),
            internal_token,
        };

        Self {
            addr,
            data_dir,
            database_path,
            legacy_database_path,
            cookie_secure,
            session_ttl_days,
            transcode_max_concurrent,
            transcoding_enabled,
            transcode_max_resolution,
            ffmpeg_path,
            ffprobe_path,
            video_encoder,
            rgb_controller_url,
            rgb_controller_token,
            transcoder,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(server: &str) -> TranscoderConfig {
        TranscoderConfig {
            enabled: true,
            local: false,
            server: Some(server.into()),
            port: 4041,
            local_url: None,
            token: None,
            internal_base_url: "http://192.168.0.50:4040".into(),
            internal_token: "cap".into(),
        }
    }

    #[test]
    fn local_mode_uses_the_loopback_service() {
        let mut cfg = remote("unused");
        cfg.local = true;
        assert_eq!(cfg.mode(), "local");
        assert_eq!(cfg.base_url().unwrap(), "http://127.0.0.1:4041");
        cfg.local_url = Some("http://transcoder:4041/".into());
        assert_eq!(cfg.base_url().unwrap(), "http://transcoder:4041");
    }

    #[test]
    fn remote_host_gets_the_default_port() {
        let cfg = remote("192.168.0.100");
        assert_eq!(cfg.mode(), "remote");
        assert_eq!(cfg.base_url().unwrap(), "http://192.168.0.100:4041");
    }

    #[test]
    fn remote_host_with_explicit_port_is_not_doubled() {
        assert_eq!(
            remote("192.168.0.100:5000").base_url().unwrap(),
            "http://192.168.0.100:5000"
        );
        assert_eq!(
            remote("http://192.168.0.100:5000").base_url().unwrap(),
            "http://192.168.0.100:5000"
        );
        assert_eq!(
            remote("https://transcode.lan").base_url().unwrap(),
            "https://transcode.lan:4041"
        );
    }

    #[test]
    fn disabled_mode_has_no_base_url() {
        let cfg = TranscoderConfig::disabled();
        assert_eq!(cfg.mode(), "disabled");
        assert!(cfg.base_url().is_err());
    }

    #[test]
    fn remote_mode_rejects_a_loopback_source_address() {
        let mut cfg = remote("192.168.0.100");
        cfg.internal_base_url = "http://127.0.0.1:4040".into();
        assert!(cfg.validate_for_mode().is_err());
        cfg.local = true;
        assert!(cfg.validate_for_mode().is_ok());
        cfg.local = false;
        cfg.internal_base_url = "http://192.168.0.50:4040".into();
        assert!(cfg.validate_for_mode().is_ok());
    }

    #[test]
    fn source_url_contains_the_capability_token() {
        let cfg = remote("192.168.0.100");
        let url = cfg.internal_source_url("film", "abc");
        assert_eq!(
            url,
            "http://192.168.0.50:4040/api/internal/source/film/abc?token=cap"
        );
    }

    #[test]
    fn file_url_encodes_segments_and_keeps_the_token() {
        let cfg = remote("192.168.0.100");
        assert_eq!(
            cfg.internal_file_url(std::path::Path::new("films/abc.mp4")).as_deref(),
            Some("http://192.168.0.50:4040/api/internal/file/films/abc.mp4?token=cap")
        );
        // Spaces and unicode must survive the round trip through the URL.
        assert_eq!(
            cfg.internal_file_url(std::path::Path::new("films/my film-2.mp4")).as_deref(),
            Some("http://192.168.0.50:4040/api/internal/file/films/my%20film-2.mp4?token=cap")
        );
        assert_eq!(
            cfg.internal_file_url(std::path::Path::new("фильм/сезон 1/x.mkv")).as_deref(),
            Some("http://192.168.0.50:4040/api/internal/file/%D1%84%D0%B8%D0%BB%D1%8C%D0%BC/%D1%81%D0%B5%D0%B7%D0%BE%D0%BD%201/x.mkv?token=cap")
        );
    }

    #[test]
    fn file_url_refuses_paths_outside_the_data_dir() {
        let cfg = remote("192.168.0.100");
        assert_eq!(cfg.internal_file_url(std::path::Path::new("")), None);
        assert_eq!(cfg.internal_file_url(std::path::Path::new("/etc/passwd")), None);
        assert_eq!(cfg.internal_file_url(std::path::Path::new("films/../../etc/passwd")), None);
        assert_eq!(cfg.internal_file_url(std::path::Path::new(".")), None);
    }
}
