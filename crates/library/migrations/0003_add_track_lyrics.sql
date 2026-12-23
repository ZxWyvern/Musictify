-- Rustune Library Schema v3: local lyrics cache for offline-first playback

CREATE TABLE IF NOT EXISTS track_lyrics (
    track_id TEXT PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    synced_lrc TEXT,
    plain_lyrics TEXT,
    source TEXT NOT NULL DEFAULT 'lrclib',
    fetched_at_ms INTEGER NOT NULL
);
