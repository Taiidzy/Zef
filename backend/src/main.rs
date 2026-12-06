//! Zef — self-hosted home media server.

mod auth;
mod config;
mod database;
mod error;
mod models;
mod routes;
mod services;
mod state;
mod utils;

use config::Config;
use std::sync::Arc;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,tower_http=info".into()),
        )
        .init();

    let config = Config::from_env();
    if let Err(e) = ensure_data_dirs(&config.data_dir) {
        tracing::error!("failed to prepare data directory {}: {e}", config.data_dir.display());
        std::process::exit(1);
    }
    match database::migrate_legacy_database(&config.database_path, config.legacy_database_path.as_deref()) {
        Ok(true) => tracing::info!("copied legacy database into {} (original retained)", config.database_path.display()),
        Ok(false) => {},
        Err(e) => { tracing::error!("failed to migrate legacy database: {e}"); std::process::exit(1); }
    }
    let pool = match database::connect(config.database_path.to_string_lossy().as_ref()).await {
        Ok(p) => p,
        Err(e) => {
            tracing::error!("failed to init database: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = services::import_jobs::recover_after_restart(&pool).await {
        tracing::warn!("could not recover stale import jobs: {e}");
    }
    if let Err(e) = services::variants::recover_after_restart(&pool).await {
        tracing::warn!("could not recover stale variant jobs: {e}");
    }

    let data_dir = config.data_dir.clone();

    let qb = services::torrent::QbClient::new(pool.clone(), Arc::new(config.clone()));
    let transcoder = services::transcoder::Transcoder::new(config.transcoder.clone());

    let state = Arc::new(state::AppState {
        config,
        pool: pool.clone(),
        data_dir,
        qb,
        task_events: services::import_jobs::TaskEvents::new(),
        notify: services::notifications::NotificationEvents::new(),
        task_processes: services::import_jobs::TaskProcesses::default(),
        transcoder,
        poster_batches: services::poster_batch::PosterBatches::default(),
    });

    // Background maintenance tasks.
    spawn_sync(state.clone());
    spawn_download_cleanup(state.clone());
    spawn_upload_reaper(state.clone());
    services::transcoder::spawn_reaper(state.clone());
    tokio::spawn(services::transcoder::log_startup_state(state.clone()));

    let app = routes::build_router(state.clone()).with_state(state.clone());

    let addr = &state.config.addr;
    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("failed to bind {addr}: {e}");
            std::process::exit(1);
        }
    };
    tracing::info!("Zef listening on http://{addr}");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("server error");

    // Do not leave FFmpeg encoders behind when the backend is stopped.
    state.transcoder.stop_all().await;
}

fn ensure_data_dirs(data_dir: &std::path::Path) -> std::io::Result<()> {
    for sub in ["db", "films", "serials", "downloads", "uploads", "posters", "logs"] {
        std::fs::create_dir_all(data_dir.join(sub))?;
    }
    // Fail at startup instead of accepting imports that will later vanish.
    let probe = data_dir.join(".zef-write-check");
    std::fs::write(&probe, b"ok")?;
    std::fs::remove_file(probe)?;
    Ok(())
}

fn spawn_sync(state: Arc<state::AppState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            interval.tick().await;
            if let Err(e) = routes::downloads::sync_downloads(&state).await {
                tracing::debug!("sync skipped: {e}");
            }
        }
    });
}

/// Hourly removal of imported Zef-added downloads whose retention expired.
/// The scheduler itself is a no-op while retention is set to 0.
fn spawn_download_cleanup(state: Arc<state::AppState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            interval.tick().await;
            services::cleanup::run_due(&state).await;
        }
    });
}

/// Hourly finalization of abandoned upload sessions: releases storage
/// reservations of clients that never came back and of `importing` rows
/// whose import job is already gone. The first tick runs immediately, so
/// rows left behind by an older version are healed at startup.
fn spawn_upload_reaper(state: Arc<state::AppState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            interval.tick().await;
            routes::uploads::reap_stale(&state).await;
        }
    });
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.expect("ctrl_c handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("shutting down");
}
