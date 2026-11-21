-- Reservation is deliberately kept with the resumable session, rather than
-- inferred from files on disk: parallel sessions must be accounted for before
-- their first chunk arrives.
ALTER TABLE upload_sessions ADD COLUMN reserved_bytes INTEGER NOT NULL DEFAULT 0;
