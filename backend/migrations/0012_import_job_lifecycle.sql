-- Normalize terminal names while preserving all historical rows.
UPDATE import_jobs SET status = 'completed' WHERE status = 'done';
UPDATE import_jobs SET status = 'failed' WHERE status = 'error';
