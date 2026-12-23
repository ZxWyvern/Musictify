-- Rustune Library Schema v2: add genre column to tracks (F-22)

ALTER TABLE tracks ADD COLUMN genre TEXT;
CREATE INDEX IF NOT EXISTS idx_tracks_genre ON tracks(genre);
