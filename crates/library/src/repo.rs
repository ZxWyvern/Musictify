use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use rustune_core::normalizer::split_artists;
use rustune_core::{
    CoreError, CoreResult, DownloadItem, LibraryStore, PlayEvent, Playlist, PlaylistSource, Track,
};

use crate::db::LibraryDb;
use crate::error::LibraryError;

/// Incremental-scan fingerprint for an already-indexed track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IndexedFileStamp {
    pub size: u64,
    pub modified_at_ms: i64,
    pub content_hash: Option<String>,
}

/// Cached lyrics record stored in SQLite for offline playback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackLyrics {
    pub track_id: String,
    pub synced_lrc: Option<String>,
    pub plain_lyrics: Option<String>,
    pub source: String,
    pub fetched_at_ms: i64,
}

impl LibraryDb {
    /// Inserts or updates a track and synchronizes its normalized `track_artists` rows.
    pub fn upsert_track(&self, track: &Track) -> Result<(), LibraryError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        upsert_track_tx(&tx, track)?;
        tx.commit()?;
        Ok(())
    }

    /// Returns a paginated list of tracks ordered by title ascending.
    pub fn list_tracks(&self, offset: usize, limit: usize) -> Result<Vec<Track>, LibraryError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, title, artist, album, file_path, duration_ms,
                    file_size_bytes, modified_at_ms, format, content_hash, added_at_ms, genre
             FROM tracks
             ORDER BY LOWER(title) ASC, id ASC
             LIMIT ?1 OFFSET ?2",
        )?;

        let sql_limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let sql_offset = i64::try_from(offset).unwrap_or(i64::MAX);
        let rows = stmt.query_map(params![sql_limit, sql_offset], row_to_track)?;
        let mut tracks = Vec::new();
        for row in rows {
            let mut track = row?;
            track.artists = load_track_artists(&conn, &track.id)?;
            tracks.push(track);
        }
        Ok(tracks)
    }

    /// Performs an instant FTS5 prefix search across track title, artist, and album.
    pub fn search_tracks(&self, prefix: &str, limit: usize) -> Result<Vec<Track>, LibraryError> {
        let fts_query = build_fts_prefix_query(prefix);
        if fts_query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare_cached(
            "SELECT t.id, t.title, t.artist, t.album, t.file_path, t.duration_ms,
                    t.file_size_bytes, t.modified_at_ms, t.format, t.content_hash, t.added_at_ms, t.genre
             FROM tracks_fts f
             INNER JOIN tracks t ON t.id = f.track_id
             WHERE tracks_fts MATCH ?1
             ORDER BY bm25(tracks_fts), LOWER(t.title) ASC
             LIMIT ?2",
        )?;

        let sql_limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt.query_map(params![fts_query, sql_limit], row_to_track)?;
        let mut tracks = Vec::new();
        for row in rows {
            let mut track = row?;
            track.artists = load_track_artists(&conn, &track.id)?;
            tracks.push(track);
        }
        Ok(tracks)
    }

    /// Creates a new playlist (or updates metadata if the playlist ID already exists).
    pub fn create_playlist(&self, playlist: &Playlist) -> Result<(), LibraryError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        let source_json = serde_json::to_string(&playlist.source)
            .map_err(|e| LibraryError::Core(CoreError::Serialization(e)))?;

        tx.execute(
            "INSERT INTO playlists (id, name, description, source_json, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 description = excluded.description,
                 source_json = excluded.source_json,
                 updated_at_ms = excluded.updated_at_ms",
            params![
                playlist.id,
                playlist.name,
                playlist.description,
                source_json,
                playlist.created_at_ms,
                playlist.updated_at_ms
            ],
        )?;

        for (idx, track_id) in playlist.track_ids.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position, added_at_ms)
                 VALUES (?1, ?2, ?3, ?4)",
                params![playlist.id, track_id, idx as i64, playlist.created_at_ms],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Appends a track to a playlist if not already present.
    pub fn add_track_to_playlist(
        &self,
        playlist_id: &str,
        track_id: &str,
    ) -> Result<(), LibraryError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        let next_pos: i64 = tx.query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
            |r| r.get(0),
        )?;
        let now_ms = now_epoch_ms();
        tx.execute(
            "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position, added_at_ms)
             VALUES (?1, ?2, ?3, ?4)",
            params![playlist_id, track_id, next_pos, now_ms],
        )?;
        tx.execute(
            "UPDATE playlists SET updated_at_ms = ?2 WHERE id = ?1",
            params![playlist_id, now_ms],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Renames a playlist. The trimmed name must be non-empty.
    pub fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<(), LibraryError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(LibraryError::Core(CoreError::StorageError(
                "playlist name must not be empty".to_string(),
            )));
        }
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE playlists SET name = ?2, updated_at_ms = ?3 WHERE id = ?1",
            params![playlist_id, trimmed, now_epoch_ms()],
        )?;
        Ok(())
    }

    /// Deletes a playlist and its membership rows (tracks stay in the library).
    pub fn delete_playlist(&self, playlist_id: &str) -> Result<(), LibraryError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        tx.execute("DELETE FROM playlists WHERE id = ?1", params![playlist_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Removes one track from a playlist without deleting it from the library.
    pub fn remove_track_from_playlist(
        &self,
        playlist_id: &str,
        track_id: &str,
    ) -> Result<(), LibraryError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
            params![playlist_id, track_id],
        )?;
        tx.execute(
            "UPDATE playlists SET updated_at_ms = ?2 WHERE id = ?1",
            params![playlist_id, now_epoch_ms()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes a track from the library index and every playlist, history, and
    /// artist row that references it. The audio file on disk is never touched.
    pub fn delete_track(&self, track_id: &str) -> Result<(), LibraryError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM playlist_tracks WHERE track_id = ?1",
            params![track_id],
        )?;
        tx.execute(
            "DELETE FROM play_history WHERE track_id = ?1",
            params![track_id],
        )?;
        tx.execute(
            "DELETE FROM track_artists WHERE track_id = ?1",
            params![track_id],
        )?;
        tx.execute("DELETE FROM tracks WHERE id = ?1", params![track_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Lists all playlists with their ordered `track_ids`.
    pub fn list_playlists(&self) -> Result<Vec<Playlist>, LibraryError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, description, source_json, created_at_ms, updated_at_ms
             FROM playlists
             ORDER BY LOWER(name) ASC, id ASC",
        )?;

        let rows = stmt.query_map([], |row| {
            let source_json: String = row.get(3)?;
            let source: PlaylistSource = serde_json::from_str(&source_json).unwrap_or_default();
            Ok(Playlist {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get(2)?,
                source,
                track_ids: Vec::new(),
                created_at_ms: row.get(4)?,
                updated_at_ms: row.get(5)?,
            })
        })?;

        let mut playlists = Vec::new();
        for row in rows {
            playlists.push(row?);
        }
        drop(stmt);

        let mut t_stmt = conn.prepare_cached(
            "SELECT track_id FROM playlist_tracks
             WHERE playlist_id = ?1
             ORDER BY position ASC",
        )?;
        for pl in &mut playlists {
            let t_rows = t_stmt.query_map(params![pl.id], |r| r.get::<_, String>(0))?;
            for tid in t_rows {
                pl.track_ids.push(tid?);
            }
        }
        Ok(playlists)
    }

    /// Records a playback/scrobble event in `play_history`.
    pub fn record_play_event(&self, event: &PlayEvent) -> Result<(), LibraryError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO play_history
                (id, track_id, artist, started_at_ms, listened_ms, duration_ms, completed, skipped)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                 listened_ms = excluded.listened_ms,
                 completed = excluded.completed,
                 skipped = excluded.skipped",
            params![
                event.id,
                event.track_id,
                event.artist,
                event.started_at_ms,
                i64::try_from(event.listened_ms).unwrap_or(i64::MAX),
                i64::try_from(event.duration_ms).unwrap_or(i64::MAX),
                i64::from(event.completed),
                i64::from(event.skipped)
            ],
        )?;
        Ok(())
    }

    /// Returns up to `limit` most recent playback events ordered newest first.
    pub fn list_play_events(&self, limit: usize) -> Result<Vec<PlayEvent>, LibraryError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, track_id, artist, started_at_ms, listened_ms, duration_ms, completed, skipped
             FROM play_history
             ORDER BY started_at_ms DESC, id DESC
             LIMIT ?1",
        )?;

        let sql_limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt.query_map(params![sql_limit], |row| {
            let listened_ms: i64 = row.get(4)?;
            let duration_ms: i64 = row.get(5)?;
            let completed: i64 = row.get(6)?;
            let skipped: i64 = row.get(7)?;
            Ok(PlayEvent {
                id: row.get(0)?,
                track_id: row.get(1)?,
                artist: row.get(2)?,
                started_at_ms: row.get(3)?,
                listened_ms: listened_ms.max(0) as u64,
                duration_ms: duration_ms.max(0) as u64,
                completed: completed != 0,
                skipped: skipped != 0,
            })
        })?;

        let mut events = Vec::new();
        for row in rows {
            events.push(row?);
        }
        Ok(events)
    }

    /// Returns `true` if either `tracks` or `play_history` contains at least one row.
    pub fn has_any_tracks_or_history(&self) -> Result<bool, LibraryError> {
        let conn = self.lock_conn()?;
        let has_track: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM tracks)", [], |r| r.get(0))?;
        if has_track {
            return Ok(true);
        }
        let has_event: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM play_history)", [], |r| {
                r.get(0)
            })?;
        Ok(has_event)
    }

    /// Merges missing `play_history` stats from an older `legacy_db_path` into
    /// this database, matching tracks by ID first and falling back to
    /// `file_path` or `(title, artist)` if tracks were rescanned with new IDs.
    pub fn merge_play_history_from(&self, legacy_db_path: &Path) -> Result<usize, LibraryError> {
        if !legacy_db_path.is_file() {
            return Ok(0);
        }
        let legacy = LibraryDb::open(legacy_db_path)?;
        let legacy_events = legacy.list_play_events(50_000)?;
        if legacy_events.is_empty() {
            return Ok(0);
        }
        let legacy_tracks = legacy.list_tracks(0, 50_000)?;
        let legacy_by_id: HashMap<&str, &Track> =
            legacy_tracks.iter().map(|t| (t.id.as_str(), t)).collect();

        let local_tracks = self.list_tracks(0, 50_000)?;
        let local_ids: std::collections::HashSet<&str> =
            local_tracks.iter().map(|t| t.id.as_str()).collect();
        let local_by_path: HashMap<&str, &str> = local_tracks
            .iter()
            .map(|t| (t.file_path.as_str(), t.id.as_str()))
            .collect();
        let local_by_meta: HashMap<(String, String), &str> = local_tracks
            .iter()
            .map(|t| {
                (
                    (t.title.to_lowercase(), t.artist.to_lowercase()),
                    t.id.as_str(),
                )
            })
            .collect();

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        let mut inserted = 0usize;
        for ev in &legacy_events {
            let target_track_id = if local_ids.contains(ev.track_id.as_str()) {
                Some(ev.track_id.as_str())
            } else if let Some(leg_track) = legacy_by_id.get(ev.track_id.as_str()) {
                local_by_path
                    .get(leg_track.file_path.as_str())
                    .copied()
                    .or_else(|| {
                        local_by_meta
                            .get(&(
                                leg_track.title.to_lowercase(),
                                leg_track.artist.to_lowercase(),
                            ))
                            .copied()
                    })
            } else {
                None
            };

            let Some(resolved_track_id) = target_track_id else {
                continue;
            };

            let changed = tx.execute(
                "INSERT OR IGNORE INTO play_history
                    (id, track_id, artist, started_at_ms, listened_ms, duration_ms, completed, skipped)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    ev.id,
                    resolved_track_id,
                    ev.artist,
                    ev.started_at_ms,
                    i64::try_from(ev.listened_ms).unwrap_or(i64::MAX),
                    i64::try_from(ev.duration_ms).unwrap_or(i64::MAX),
                    i64::from(ev.completed),
                    i64::from(ev.skipped),
                ],
            )?;
            inserted += changed;
        }
        tx.commit()?;
        Ok(inserted)
    }

    /// Adds or updates a download item in `download_queue`.
    pub fn enqueue_download(&self, item: &DownloadItem) -> Result<(), LibraryError> {
        let conn = self.lock_conn()?;
        let status_json = serde_json::to_string(&item.status)
            .map_err(|e| LibraryError::Core(CoreError::Serialization(e)))?;
        let progress = if item.progress.is_finite() {
            f64::from(item.progress.clamp(0.0, 1.0))
        } else {
            0.0
        };
        conn.execute(
            "INSERT INTO download_queue
                (id, url, target_filename, status_json, attempts, progress, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                 url = excluded.url,
                 target_filename = excluded.target_filename,
                 status_json = excluded.status_json,
                 attempts = excluded.attempts,
                 progress = excluded.progress,
                 updated_at_ms = excluded.updated_at_ms",
            params![
                item.id,
                item.url,
                item.target_filename,
                status_json,
                i64::from(item.attempts),
                progress,
                item.created_at_ms,
                item.updated_at_ms
            ],
        )?;
        Ok(())
    }

    /// Lists persisted download queue items ordered newest-first (`F-13`).
    pub fn list_download_queue(&self) -> Result<Vec<DownloadItem>, LibraryError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, url, target_filename, status_json, attempts, progress, created_at_ms, updated_at_ms
             FROM download_queue
             ORDER BY created_at_ms DESC, id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            let status_json: String = row.get(3)?;
            let attempts: i64 = row.get(4)?;
            let progress: f64 = row.get(5)?;
            let status =
                serde_json::from_str(&status_json).unwrap_or(rustune_core::DownloadStatus::Queued);
            Ok(DownloadItem {
                id: row.get(0)?,
                url: row.get(1)?,
                target_filename: row.get(2)?,
                status,
                attempts: u32::try_from(attempts.max(0)).unwrap_or(u32::MAX),
                progress: if progress.is_finite() {
                    (progress as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                },
                created_at_ms: row.get(6)?,
                updated_at_ms: row.get(7)?,
            })
        })?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    /// Removes completed entries from `download_queue`.
    pub fn clear_completed_downloads(&self) -> Result<(), LibraryError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM download_queue WHERE json_extract(status_json, '$.state') = 'completed'",
            [],
        )?;
        Ok(())
    }

    /// Loads indexed file metadata keyed by relative `file_path`
    /// for incremental scanning.
    pub(crate) fn load_indexed_file_stamps(
        &self,
    ) -> Result<HashMap<String, IndexedFileStamp>, LibraryError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT file_path, file_size_bytes, modified_at_ms, content_hash FROM tracks",
        )?;
        let rows = stmt.query_map([], |row| {
            let path: String = row.get(0)?;
            let size: i64 = row.get(1)?;
            let mtime: i64 = row.get(2)?;
            let content_hash: Option<String> = row.get(3)?;
            Ok((
                path,
                IndexedFileStamp {
                    size: size.max(0) as u64,
                    modified_at_ms: mtime,
                    content_hash,
                },
            ))
        })?;
        let mut map = HashMap::new();
        for row in rows {
            let (k, v) = row?;
            map.insert(k, v);
        }
        Ok(map)
    }

    /// Upserts a batch of tracks inside a single transaction.
    pub(crate) fn upsert_tracks_batch(&self, tracks: &[Track]) -> Result<(), LibraryError> {
        if tracks.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        for track in tracks {
            upsert_track_tx(&tx, track)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Reads cached lyrics for `track_id`, if present.
    pub fn get_track_lyrics(&self, track_id: &str) -> Result<Option<TrackLyrics>, LibraryError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT track_id, synced_lrc, plain_lyrics, source, fetched_at_ms
             FROM track_lyrics
             WHERE track_id = ?1",
            params![track_id],
            |row| {
                Ok(TrackLyrics {
                    track_id: row.get(0)?,
                    synced_lrc: row.get(1)?,
                    plain_lyrics: row.get(2)?,
                    source: row.get(3)?,
                    fetched_at_ms: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Caches synced and/or plain lyrics for `track_id` for offline use.
    pub fn upsert_track_lyrics(
        &self,
        track_id: &str,
        synced_lrc: Option<&str>,
        plain_lyrics: Option<&str>,
        source: &str,
        fetched_at_ms: i64,
    ) -> Result<(), LibraryError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO track_lyrics (track_id, synced_lrc, plain_lyrics, source, fetched_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(track_id) DO UPDATE SET
                 synced_lrc = excluded.synced_lrc,
                 plain_lyrics = excluded.plain_lyrics,
                 source = excluded.source,
                 fetched_at_ms = excluded.fetched_at_ms",
            params![track_id, synced_lrc, plain_lyrics, source, fetched_at_ms],
        )?;
        Ok(())
    }

    /// Returns the set of `track_id`s that currently have cached synced or plain lyrics.
    pub fn list_cached_lyrics_track_ids(&self) -> Result<HashSet<String>, LibraryError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT track_id
             FROM track_lyrics
             WHERE synced_lrc IS NOT NULL OR plain_lyrics IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut ids = HashSet::new();
        for id in rows {
            ids.insert(id?);
        }
        Ok(ids)
    }

    /// Looks up an existing track by its YouTube video ID (`F-14` deduplication).
    pub fn find_track_by_yt_video_id(
        &self,
        yt_video_id: &str,
    ) -> Result<Option<Track>, LibraryError> {
        let trimmed = yt_video_id.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let conn = self.lock_conn()?;
        let track = conn
            .query_row(
                "SELECT id, title, artist, album, file_path, duration_ms,
                        file_size_bytes, modified_at_ms, format, content_hash, added_at_ms, genre
                 FROM tracks
                 WHERE yt_video_id = ?1",
                params![trimmed],
                row_to_track,
            )
            .optional()?;
        match track {
            Some(mut t) => {
                t.artists = load_track_artists(&conn, &t.id)?;
                Ok(Some(t))
            }
            None => Ok(None),
        }
    }

    /// Associates a YouTube video ID with an indexed track for future deduplication.
    pub fn set_track_yt_video_id(
        &self,
        track_id: &str,
        yt_video_id: &str,
    ) -> Result<(), LibraryError> {
        let trimmed = yt_video_id.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE tracks SET yt_video_id = ?2 WHERE id = ?1",
            params![track_id, trimmed],
        )?;
        Ok(())
    }
}

impl LibraryStore for LibraryDb {
    fn upsert_track(&self, track: &Track) -> CoreResult<()> {
        self.upsert_track(track).map_err(map_err)
    }

    fn list_tracks(&self, offset: usize, limit: usize) -> CoreResult<Vec<Track>> {
        self.list_tracks(offset, limit).map_err(map_err)
    }

    fn search_tracks(&self, prefix: &str, limit: usize) -> CoreResult<Vec<Track>> {
        self.search_tracks(prefix, limit).map_err(map_err)
    }

    fn create_playlist(&self, playlist: &Playlist) -> CoreResult<()> {
        self.create_playlist(playlist).map_err(map_err)
    }

    fn add_track_to_playlist(&self, playlist_id: &str, track_id: &str) -> CoreResult<()> {
        self.add_track_to_playlist(playlist_id, track_id)
            .map_err(map_err)
    }

    fn list_playlists(&self) -> CoreResult<Vec<Playlist>> {
        self.list_playlists().map_err(map_err)
    }

    fn record_play_event(&self, event: &PlayEvent) -> CoreResult<()> {
        self.record_play_event(event).map_err(map_err)
    }

    fn list_play_events(&self, limit: usize) -> CoreResult<Vec<PlayEvent>> {
        self.list_play_events(limit).map_err(map_err)
    }

    fn enqueue_download(&self, item: &DownloadItem) -> CoreResult<()> {
        self.enqueue_download(item).map_err(map_err)
    }
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn map_err(err: LibraryError) -> CoreError {
    match err {
        LibraryError::Core(c) => c,
        other => CoreError::StorageError(other.to_string()),
    }
}

fn upsert_track_tx(tx: &Connection, track: &Track) -> Result<(), rusqlite::Error> {
    let mut upsert_stmt = tx.prepare_cached(
        "INSERT INTO tracks
            (id, title, artist, album, file_path, duration_ms,
             file_size_bytes, modified_at_ms, format, content_hash, added_at_ms, genre)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(file_path) DO UPDATE SET
             title = excluded.title,
             artist = excluded.artist,
             album = excluded.album,
             duration_ms = excluded.duration_ms,
             file_size_bytes = excluded.file_size_bytes,
             modified_at_ms = excluded.modified_at_ms,
             format = excluded.format,
             content_hash = excluded.content_hash,
             genre = excluded.genre",
    )?;
    upsert_stmt.execute(params![
        track.id,
        track.title,
        track.artist,
        track.album,
        track.file_path,
        i64::try_from(track.duration_ms).unwrap_or(i64::MAX),
        i64::try_from(track.file_size_bytes).unwrap_or(i64::MAX),
        track.modified_at_ms,
        track.format,
        track.content_hash,
        track.added_at_ms,
        track.genre
    ])?;

    let mut id_stmt = tx.prepare_cached("SELECT id FROM tracks WHERE file_path = ?1")?;
    let effective_id: String = id_stmt.query_row(params![track.file_path], |r| r.get(0))?;

    let mut del_stmt = tx.prepare_cached("DELETE FROM track_artists WHERE track_id = ?1")?;
    del_stmt.execute(params![effective_id])?;

    let artists = if track.artists.is_empty() {
        split_artists(&track.artist)
    } else {
        track.artists.clone()
    };

    let mut ins_artist = tx.prepare_cached(
        "INSERT OR IGNORE INTO track_artists (track_id, artist_name, position)
         VALUES (?1, ?2, ?3)",
    )?;
    for (idx, artist_name) in artists.iter().enumerate() {
        ins_artist.execute(params![effective_id, artist_name, idx as i64])?;
    }

    Ok(())
}

pub(crate) fn row_to_track(row: &rusqlite::Row<'_>) -> Result<Track, rusqlite::Error> {
    let duration_ms: i64 = row.get(5)?;
    let file_size_bytes: i64 = row.get(6)?;
    Ok(Track {
        id: row.get(0)?,
        title: row.get(1)?,
        artist: row.get(2)?,
        artists: Vec::new(),
        album: row.get(3)?,
        genre: row.get(11)?,
        file_path: row.get(4)?,
        duration_ms: duration_ms.max(0) as u64,
        file_size_bytes: file_size_bytes.max(0) as u64,
        modified_at_ms: row.get(7)?,
        format: row.get(8)?,
        content_hash: row.get(9)?,
        added_at_ms: row.get(10)?,
    })
}

fn load_track_artists(conn: &Connection, track_id: &str) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare_cached(
        "SELECT artist_name FROM track_artists
         WHERE track_id = ?1
         ORDER BY position ASC",
    )?;
    let rows = stmt.query_map(params![track_id], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

/// Converts raw user input into a safe FTS5 prefix query (`"tok1"* "tok2"*`).
fn build_fts_prefix_query(raw: &str) -> String {
    raw.split_whitespace()
        .filter_map(|tok| {
            let cleaned: String = tok
                .chars()
                .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if cleaned.is_empty() {
                None
            } else {
                Some(format!("\"{cleaned}\"*"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
