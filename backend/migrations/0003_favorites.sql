-- Per-user favorites ("My List") for films and series.
CREATE TABLE IF NOT EXISTS favorites (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    media_type TEXT NOT NULL CHECK (media_type IN ('film', 'series')),
    media_id   TEXT NOT NULL,
    added_at   TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (user_id, media_type, media_id)
);
CREATE INDEX IF NOT EXISTS idx_favorites_user ON favorites(user_id);
