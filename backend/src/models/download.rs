use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Download {
    pub id: i64,
    pub hash: Option<String>,
    pub name: String,
    pub magnet_url: Option<String>,
    pub save_path: Option<String>,
    pub content_path: Option<String>,
    pub status: String,
    pub progress: f64,
    pub downloaded_size: i64,
    pub total_size: i64,
    pub download_speed: i64,
    pub upload_speed: i64,
    pub ratio: f64,
    pub eta_seconds: Option<i64>,
    pub seeds: i64,
    pub leeches: i64,
    pub category: Option<String>,
    pub imported: i64,
    pub import_state: Option<String>,
    /// Added through Zef (tagged `zef` in qBittorrent) — eligible for
    /// automatic cleanup after import.
    pub zef_added: i64,
    /// When the torrent and its source files may be removed from qBittorrent.
    pub cleanup_after: Option<String>,
    /// NULL while pending, `deleted` once removed from qBittorrent.
    pub cleanup_state: Option<String>,
    pub added_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
pub struct DownloadView {
    pub id: i64,
    pub hash: Option<String>,
    pub name: String,
    pub status: String,
    pub progress: f64,
    pub downloaded_size: i64,
    pub total_size: i64,
    pub download_speed: i64,
    pub upload_speed: i64,
    pub ratio: f64,
    pub eta_seconds: Option<i64>,
    pub seeds: i64,
    pub leeches: i64,
    pub category: Option<String>,
    pub imported: bool,
    pub import_state: Option<String>,
    pub zef_added: bool,
    pub cleanup_after: Option<String>,
    pub cleanup_state: Option<String>,
    pub added_at: String,
    pub updated_at: String,
}

impl DownloadView {
    pub fn from_download(d: &Download) -> Self {
        Self {
            id: d.id,
            hash: d.hash.clone(),
            name: d.name.clone(),
            status: d.status.clone(),
            progress: d.progress,
            downloaded_size: d.downloaded_size,
            total_size: d.total_size,
            download_speed: d.download_speed,
            upload_speed: d.upload_speed,
            ratio: d.ratio,
            eta_seconds: d.eta_seconds,
            seeds: d.seeds,
            leeches: d.leeches,
            category: d.category.clone(),
            imported: d.imported != 0,
            import_state: d.import_state.clone(),
            zef_added: d.zef_added != 0,
            cleanup_after: d.cleanup_after.clone(),
            cleanup_state: d.cleanup_state.clone(),
            added_at: d.added_at.clone(),
            updated_at: d.updated_at.clone(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct AddMagnetRequest {
    pub urls: Vec<String>,
    pub category: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DeleteDownloadRequest {
    pub delete_files: Option<bool>,
}
