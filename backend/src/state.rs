//! Shared application state injected into all handlers.

use crate::config::Config;
use crate::services::torrent::QbClient;
use crate::services::import_jobs::TaskEvents;
use sqlx::SqlitePool;
use std::path::PathBuf;

pub struct AppState {
    pub config: Config,
    pub pool: SqlitePool,
    /// Resolved media storage root (Data directory).
    pub data_dir: PathBuf,
    pub qb: QbClient,
    pub task_events: TaskEvents,
    pub task_processes: crate::services::import_jobs::TaskProcesses,
}
