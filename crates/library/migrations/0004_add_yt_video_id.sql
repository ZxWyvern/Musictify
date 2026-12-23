-- Rustune Library Schema v4: add yt_video_id column for deduplication (F-14)

ALTER TABLE tracks ADD COLUMN yt_video_id TEXT;
CREATE UNIQUE INDEX IF NOT EXISTS idx_tracks_yt_video_id
    ON tracks(yt_video_id)
    WHERE yt_video_id IS NOT NULL;
