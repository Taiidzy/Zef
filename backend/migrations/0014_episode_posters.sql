-- Each episode gets its own generated poster (a frame from the episode file,
-- extracted at import time). NULL means "not generated yet" and the UI shows
-- a placeholder; regenerating replaces the file and the relative filename.
ALTER TABLE episodes ADD COLUMN poster_path TEXT;
