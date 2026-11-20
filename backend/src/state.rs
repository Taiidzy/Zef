//! Shared application state injected into all handlers.

use crate::config::Config;
use crate::services::torrent::QbClient;
use crate::services::transcoding::TranscodeManager;
use sqlx::SqlitePool;
use std::path::PathBuf;
use std::sync::Arc;

pub struct AppState {
    pub config: Config,
    pub pool: SqlitePool,
    /// Resolved media storage root (Data directory).
    pub data_dir: PathBuf,
    pub qb: QbClient,
    pub transcode: Arc<TranscodeManager>,
}
