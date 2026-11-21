-- HLS is prepared before publication.  `file_path` remains the retained
-- original; this table points to an atomically-finalised playback package.
CREATE TABLE IF NOT EXISTS prepared_media (
    media_type TEXT NOT NULL CHECK(media_type IN ('film', 'episode')),
    media_id TEXT NOT NULL,
    hls_path TEXT NOT NULL,
    video_codec TEXT NOT NULL,
    audio_codec TEXT NOT NULL,
    width INTEGER,
    height INTEGER,
    prepared_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (media_type, media_id)
);
