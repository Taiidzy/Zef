//! Shared application state injected into all handlers.

use crate::config::Config;
use crate::services::import_jobs::TaskEvents;
use crate::services::torrent::QbClient;
use sqlx::SqlitePool;
use std::path::PathBuf;

pub struct AppState {
    pub config: Config,
    pub pool: SqlitePool,
    /// Resolved media storage root (Data directory).
    pub data_dir: PathBuf,
    pub qb: QbClient,
    pub task_events: TaskEvents,
    /// Broadcast bus for in-app notification events (bell toasts).
    pub notify: crate::services::notifications::NotificationEvents,
    pub task_processes: crate::services::import_jobs::TaskProcesses,
    /// Client for the separate on-the-fly transcoder service.
    pub transcoder: crate::services::transcoder::Transcoder,
    /// Progress of background episode-poster regeneration batches.
    pub poster_batches: crate::services::poster_batch::PosterBatches,
}
