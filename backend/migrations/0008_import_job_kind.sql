-- Kind of a running import: 'film' or 'series' (null until the importer
-- has decided). Used by the UI to label progress ("серий" vs "фильмов").
ALTER TABLE import_jobs ADD COLUMN kind TEXT;
