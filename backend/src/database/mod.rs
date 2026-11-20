//! Database pool setup and migrations.

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::path::Path;

/// Copy a legacy database into the data directory on first start. The source
/// is deliberately retained: a failed/cancelled migration must never destroy
/// a user's only library database.
pub fn migrate_legacy_database(target: &Path, legacy: Option<&Path>) -> std::io::Result<bool> {
    if target.exists() {
        return Ok(false);
    }
    let Some(source) = legacy.filter(|p| p.exists()) else { return Ok(false) };
    if source == target {
        return Ok(false);
    }
    if let Some(parent) = target.parent() { std::fs::create_dir_all(parent)?; }
    std::fs::copy(source, target)?;
    // A clean shutdown normally removes these, but preserving them makes a
    // copy from an older WAL-mode deployment safer.
    for suffix in ["-wal", "-shm"] {
        let src = std::path::PathBuf::from(format!("{}{}", source.display(), suffix));
        if src.exists() {
            let dst = std::path::PathBuf::from(format!("{}{}", target.display(), suffix));
            let _ = std::fs::copy(src, dst);
        }
    }
    Ok(true)
}

pub async fn connect(path: &str) -> Result<SqlitePool, sqlx::Error> {
    let db_path = Path::new(path);
    // Ensure the parent directory exists.
    if let Some(parent) = db_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }

    let opts = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(10)
        .connect_with(opts)
        .await?;
    // WAL gives predictable concurrent reads for the player and UI. Do not
    // run more than one Zef process against the same bind-mounted database.
    sqlx::query("PRAGMA journal_mode = WAL").execute(&pool).await?;
    sqlx::query("PRAGMA busy_timeout = 5000").execute(&pool).await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}
