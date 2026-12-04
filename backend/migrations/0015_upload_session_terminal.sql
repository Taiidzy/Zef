-- Upload sessions had no success state: once the import finished, the row
-- stayed in 'importing' forever and its reserved_bytes was counted against
-- free storage for the rest of time. 'completed' becomes a real terminal
-- state; the release itself happens when the import job reaches an outcome.
--
-- SQLite cannot extend a CHECK constraint in place, so the table is rebuilt.
-- upload_chunks is rebuilt alongside it because with foreign_keys ON the
-- implicit DELETE fired by DROP TABLE would cascade its rows away, and an
-- upload in flight during the upgrade must keep its chunks.
CREATE TABLE upload_sessions_new (
    id TEXT PRIMARY KEY,
    filename TEXT NOT NULL,
    total_size INTEGER NOT NULL CHECK(total_size > 0),
    chunk_size INTEGER NOT NULL CHECK(chunk_size > 0),
    chunks_total INTEGER NOT NULL CHECK(chunks_total > 0),
    received_bytes INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'uploading' CHECK(status IN ('uploading','assembling','importing','completed','failed','cancelled')),
    kind TEXT,
    title TEXT,
    description TEXT,
    error TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now')),
    reserved_bytes INTEGER NOT NULL DEFAULT 0
);

INSERT INTO upload_sessions_new
    (id, filename, total_size, chunk_size, chunks_total, received_bytes,
     status, kind, title, description, error, created_at, updated_at, reserved_bytes)
SELECT id, filename, total_size, chunk_size, chunks_total, received_bytes,
       status, kind, title, description, error, created_at, updated_at, reserved_bytes
FROM upload_sessions;

-- FK points at the *new* parent so dropping the old table cannot cascade
-- these rows away; the RENAME below rewrites the reference automatically.
CREATE TABLE upload_chunks_new (
    upload_id TEXT NOT NULL REFERENCES upload_sessions_new(id) ON DELETE CASCADE,
    chunk_index INTEGER NOT NULL CHECK(chunk_index >= 0),
    byte_size INTEGER NOT NULL CHECK(byte_size >= 0),
    sha256 TEXT NOT NULL,
    PRIMARY KEY(upload_id, chunk_index)
);
INSERT INTO upload_chunks_new SELECT * FROM upload_chunks;

DROP TABLE upload_chunks;
DROP TABLE upload_sessions;
ALTER TABLE upload_sessions_new RENAME TO upload_sessions;
ALTER TABLE upload_chunks_new RENAME TO upload_chunks;
