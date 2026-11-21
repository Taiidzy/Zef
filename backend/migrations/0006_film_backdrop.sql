-- Separate backdrop/banner image for films, displayed in the header instead
-- of stretching the poster. Optional: when empty the UI falls back to the
-- poster.
ALTER TABLE films ADD COLUMN backdrop_path TEXT;
