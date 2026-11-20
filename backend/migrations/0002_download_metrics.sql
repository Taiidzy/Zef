-- Kept separately from the initial schema so existing installations migrate
-- without recreating their download history.
ALTER TABLE downloads ADD COLUMN eta_seconds INTEGER;
ALTER TABLE downloads ADD COLUMN seeds INTEGER NOT NULL DEFAULT 0;
ALTER TABLE downloads ADD COLUMN leeches INTEGER NOT NULL DEFAULT 0;
