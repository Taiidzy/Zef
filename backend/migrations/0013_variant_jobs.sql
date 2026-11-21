-- User-requested lower-resolution variants ("convert to smaller quality").
-- A variant is an additional video rendition inside the prepared HLS package;
-- audio/subtitle groups are shared with the original and therefore not copied.

-- Durable conversion jobs. Status lifecycle mirrors import_jobs so the Tasks
-- UI and the process-control plumbing behave the same way.
CREATE TABLE IF NOT EXISTS variant_jobs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    media_type  TEXT NOT NULL CHECK(media_type IN ('film', 'episode')),
    media_id    TEXT NOT NULL,
    height      INTEGER NOT NULL,
    status      TEXT NOT NULL DEFAULT 'queued'
                CHECK(status IN ('queued','running','paused','completed','failed','cancelled')),
    phase       TEXT,
    progress    REAL NOT NULL DEFAULT 0,
    error       TEXT,
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_variant_jobs_status ON variant_jobs(status);
CREATE INDEX IF NOT EXISTS idx_variant_jobs_media ON variant_jobs(media_type, media_id);

-- Materialised variants inside a prepared HLS package (dir relative to the
-- package root, e.g. "video" for the original, "video_720p" for a variant).
CREATE TABLE IF NOT EXISTS prepared_variants (
    media_type  TEXT NOT NULL,
    media_id    TEXT NOT NULL,
    dir         TEXT NOT NULL,
    label       TEXT NOT NULL,
    height      INTEGER,
    width       INTEGER,
    bandwidth   INTEGER NOT NULL DEFAULT 5000000,
    is_original INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (media_type, media_id, dir)
);
