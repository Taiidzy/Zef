-- Auto-cleanup of imported downloads.
--
-- zef_added      — the torrent was added through Zef (marked with the `zef`
--                  tag in qBittorrent); only such torrents may be removed
--                  automatically, downloads added straight in qBittorrent
--                  belong to the user and are never touched.
-- cleanup_after  — local time (UTC, `datetime('now')` format) when the
--                  torrent + source files may be deleted from qBittorrent.
--                  Set after a successful import when retention is enabled.
-- cleanup_state  — NULL while pending, 'deleted' once the torrent and its
--                  files were removed from qBittorrent.
ALTER TABLE downloads ADD COLUMN zef_added INTEGER NOT NULL DEFAULT 0;
ALTER TABLE downloads ADD COLUMN cleanup_after TEXT;
ALTER TABLE downloads ADD COLUMN cleanup_state TEXT;
