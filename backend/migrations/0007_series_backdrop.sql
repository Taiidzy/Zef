-- Separate backdrop/banner image for series, displayed in the header instead
-- of stretching the poster. Optional: when empty the UI falls back to the
-- poster.
ALTER TABLE series ADD COLUMN backdrop_path TEXT;
