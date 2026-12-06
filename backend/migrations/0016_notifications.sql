-- In-app notifications: a per-user history plus the import initiator.
--
-- The site shows them as a bell with an unread badge, a history panel and
-- transient toasts (delivered live over SSE). Rows are the durable part: the
-- client recovers from reconnects by refetching this table.

CREATE TABLE IF NOT EXISTS notifications (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,          -- import_started | import_completed | import_failed | episode_added
    title      TEXT NOT NULL,
    body       TEXT,
    ref_type   TEXT,                   -- import_job | film | series
    ref_id     TEXT,
    read_at    TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_notifications_user ON notifications(user_id, id DESC);

-- Who triggered a job: notifications go to this user plus every admin.
ALTER TABLE import_jobs ADD COLUMN initiator_id INTEGER REFERENCES users(id) ON DELETE SET NULL;
