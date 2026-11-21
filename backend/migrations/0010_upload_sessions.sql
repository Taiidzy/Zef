-- Resumable browser uploads. Parts live outside the media library until the
-- session is complete and handed to the normal import pipeline.
CREATE TABLE IF NOT EXISTS upload_sessions (
    id TEXT PRIMARY KEY,
    filename TEXT NOT NULL,
    total_size INTEGER NOT NULL CHECK(total_size > 0),
    chunk_size INTEGER NOT NULL CHECK(chunk_size > 0),
    chunks_total INTEGER NOT NULL CHECK(chunks_total > 0),
    received_bytes INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'uploading' CHECK(status IN ('uploading','assembling','importing','failed','cancelled')),
    kind TEXT,
    title TEXT,
    description TEXT,
    error TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS upload_chunks (
    upload_id TEXT NOT NULL REFERENCES upload_sessions(id) ON DELETE CASCADE,
    chunk_index INTEGER NOT NULL CHECK(chunk_index >= 0),
    byte_size INTEGER NOT NULL CHECK(byte_size >= 0),
    sha256 TEXT NOT NULL,
    PRIMARY KEY(upload_id, chunk_index)
);
