-- Background import jobs.
--
-- An import runs in a spawned task so the user can close the page while it
-- finishes. Progress is written here and polled by the UI.
CREATE TABLE IF NOT EXISTS import_jobs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    download_id INTEGER NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
    status      TEXT NOT NULL DEFAULT 'running',   -- running | done | error
    phase       TEXT,
    total_files INTEGER NOT NULL DEFAULT 0,
    files_done  INTEGER NOT NULL DEFAULT 0,
    current_file TEXT,
    -- Library ids created by the import (JSON arrays), set when done.
    film_ids    TEXT,
    series_ids  TEXT,
    error       TEXT,
    created_at   TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at   TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_import_jobs_status ON import_jobs(status);
