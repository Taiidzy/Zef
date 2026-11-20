-- Initial schema for Zef home media server.

CREATE TABLE IF NOT EXISTS users (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    username      TEXT NOT NULL UNIQUE,
    email         TEXT,
    password_hash TEXT NOT NULL,
    role          TEXT NOT NULL DEFAULT 'user' CHECK (role IN ('admin', 'user')),
    created_at    TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS sessions (
    token      TEXT PRIMARY KEY,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    csrf      TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    expires_at TEXT NOT NULL,
    user_agent TEXT
);
CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);

CREATE TABLE IF NOT EXISTS films (
    id              TEXT PRIMARY KEY,           -- uuid
    title           TEXT NOT NULL,
    description     TEXT,
    year            INTEGER,
    duration_seconds INTEGER,
    file_path       TEXT NOT NULL,
    original_name   TEXT,
    container_format TEXT,
    poster_path     TEXT,
    added_at        TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS series (
    id          TEXT PRIMARY KEY,
    title       TEXT NOT NULL,
    description TEXT,
    year        INTEGER,
    poster_path TEXT,
    added_at    TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS seasons (
    id       TEXT PRIMARY KEY,
    series_id TEXT NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    number   INTEGER NOT NULL,
    UNIQUE (series_id, number)
);

CREATE TABLE IF NOT EXISTS episodes (
    id              TEXT PRIMARY KEY,
    season_id       TEXT NOT NULL REFERENCES seasons(id) ON DELETE CASCADE,
    number          INTEGER NOT NULL,
    title           TEXT,
    duration_seconds INTEGER,
    file_path       TEXT NOT NULL,
    original_name   TEXT,
    container_format TEXT,
    UNIQUE (season_id, number)
);

CREATE TABLE IF NOT EXISTS watch_progress (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    media_type      TEXT NOT NULL CHECK (media_type IN ('film', 'episode')),
    media_id        TEXT NOT NULL,
    position_seconds REAL NOT NULL DEFAULT 0,
    duration_seconds REAL,
    completed        INTEGER NOT NULL DEFAULT 0,
    last_watched_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (user_id, media_type, media_id)
);
CREATE INDEX IF NOT EXISTS idx_progress_user ON watch_progress(user_id);
CREATE INDEX IF NOT EXISTS idx_progress_media ON watch_progress(media_type, media_id);

CREATE TABLE IF NOT EXISTS downloads (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    hash          TEXT,
    name          TEXT NOT NULL,
    magnet_url    TEXT,
    save_path     TEXT,
    content_path  TEXT,
    status        TEXT NOT NULL DEFAULT 'unknown',
    progress      REAL NOT NULL DEFAULT 0,
    downloaded_size INTEGER NOT NULL DEFAULT 0,
    total_size    INTEGER NOT NULL DEFAULT 0,
    download_speed INTEGER NOT NULL DEFAULT 0,
    upload_speed  INTEGER NOT NULL DEFAULT 0,
    ratio         REAL NOT NULL DEFAULT 0,
    category      TEXT,
    imported      INTEGER NOT NULL DEFAULT 0,
    import_state  TEXT,
    added_at      TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at    TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_downloads_status ON downloads(status);

CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
