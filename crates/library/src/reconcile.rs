//! Library path reconciliation and duplicate cleanup.
//!
//! Older Rustune builds could index the same physical audio file twice: once
//! with an absolute `file_path` (carrying real metadata) and once with a
//! relative `file_path` from a folder rescan (falling back to the video ID as
//! the title). This module merges those rows, canonicalizes paths to relative
//! `/` form, preserves playlist/history references, and prunes tracks for
//! formats that can no longer be decoded.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use rusqlite::{params, OptionalExtension, Transaction};
use rustune_core::normalizer::split_artists;
use rustune_core::Track;

use crate::db::LibraryDb;
use crate::error::LibraryError;
use crate::repo::row_to_track;
use crate::scanner::SUPPORTED_EXTENSIONS;

struct GroupEntry {
    track: Track,
    original_path: String,
}

impl LibraryDb {
    /// Reconciles stored track paths against known library `roots`.
    ///
    /// Merges duplicate absolute/relative rows for the same physical file
    /// (keeping the richest metadata and all playlist/history references),
    /// rewrites absolute paths under a root to portable relative paths, and
    /// removes tracks whose format is no longer supported.
    ///
    /// Returns the number of rows or groups changed.
    pub fn reconcile_library_paths(&self, roots: &[PathBuf]) -> Result<usize, LibraryError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        let changed = reconcile_tx(&tx, roots)?;
        tx.commit()?;
        Ok(changed)
    }
}

fn reconcile_tx(tx: &Transaction<'_>, roots: &[PathBuf]) -> Result<usize, rusqlite::Error> {
    let mut stmt = tx.prepare(
        "SELECT id, title, artist, album, file_path, duration_ms,
                file_size_bytes, modified_at_ms, format, content_hash, added_at_ms, genre
         FROM tracks",
    )?;
    let tracks: Vec<Track> = stmt
        .query_map([], row_to_track)?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    let mut changed = 0usize;

    // Prune tracks for unsupported formats (legacy `.webm`/Opus downloads).
    let mut kept = Vec::with_capacity(tracks.len());
    for track in tracks {
        let unsupported = !has_supported_extension(&track.file_path);
        let is_relative = !Path::new(&track.file_path).is_absolute();
        let under_root = is_relative || relative_under_any_root(&track.file_path, roots).is_some();
        if unsupported && under_root {
            delete_track_row_tx(tx, &track.id)?;
            changed += 1;
        } else {
            kept.push(track);
        }
    }

    // Group tracks by their canonical relative path. Absolute paths and
    // relative paths that resolve to the same physical file under a known root
    // are folded into one group.
    let mut groups: HashMap<String, Vec<GroupEntry>> = HashMap::new();
    for mut track in kept {
        let original_path = track.file_path.clone();
        if Path::new(&track.file_path).is_absolute() {
            let Some(rel) = relative_under_any_root(&track.file_path, roots) else {
                continue;
            };
            track.file_path = rel;
        } else if let Some(physical) = resolve_relative_path(&track.file_path, roots) {
            if let Some(rel) = relative_under_any_root(&physical, roots) {
                track.file_path = rel;
            }
        }
        let key = compare_key(&normalize_slashes(&track.file_path));
        groups.entry(key).or_default().push(GroupEntry {
            track,
            original_path,
        });
    }

    for (_, group) in groups {
        let path_changed = group
            .iter()
            .any(|entry| entry.original_path != entry.track.file_path);
        if group.len() == 1 && !path_changed {
            continue;
        }

        let merged = merge_group(&group);
        let keeper_id = merged.id.clone();
        let mut donor_yt_video_id = read_track_yt_video_id_tx(tx, &keeper_id)?;

        for entry in &group {
            if entry.track.id == keeper_id {
                continue;
            }
            if donor_yt_video_id.is_none() {
                donor_yt_video_id = read_track_yt_video_id_tx(tx, &entry.track.id)?;
            }
            repoint_track_references_tx(tx, &entry.track.id, &keeper_id)?;
            delete_track_row_tx(tx, &entry.track.id)?;
        }

        update_track_row_tx(tx, &merged)?;
        if let Some(yt_id) = donor_yt_video_id {
            tx.execute(
                "UPDATE tracks SET yt_video_id = ?2
                 WHERE id = ?1
                   AND yt_video_id IS NULL
                   AND NOT EXISTS (SELECT 1 FROM tracks WHERE yt_video_id = ?2)",
                params![keeper_id, yt_id],
            )?;
        }
        replace_track_artists_tx(tx, &keeper_id, &merged.artist)?;
        changed += group.len().max(1);
    }

    Ok(changed)
}

fn merge_group(group: &[GroupEntry]) -> Track {
    let keeper = group
        .iter()
        .max_by_key(|entry| {
            (
                metadata_score(&entry.track),
                entry.original_path == entry.track.file_path,
            )
        })
        .map(|entry| &entry.track)
        .cloned()
        .unwrap_or_else(|| group[0].track.clone());

    let mut merged = keeper;

    if !is_real_title(&merged.title, &merged.file_path) {
        if let Some(title) = group
            .iter()
            .map(|entry| &entry.track)
            .find(|track| is_real_title(&track.title, &track.file_path))
            .map(|track| track.title.clone())
        {
            merged.title = title;
        }
    }
    if !is_real_artist(&merged.artist) {
        if let Some(artist) = group
            .iter()
            .map(|entry| &entry.track)
            .find(|track| is_real_artist(&track.artist))
            .map(|track| track.artist.clone())
        {
            merged.artist = artist;
        }
    }
    if !merged
        .album
        .as_deref()
        .is_some_and(|album| !album.trim().is_empty())
    {
        merged.album = group.iter().find_map(|entry| {
            entry
                .track
                .album
                .clone()
                .filter(|album| !album.trim().is_empty())
        });
    }
    if !merged
        .genre
        .as_deref()
        .is_some_and(|genre| !genre.trim().is_empty())
    {
        merged.genre = group.iter().find_map(|entry| {
            entry
                .track
                .genre
                .clone()
                .filter(|genre| !genre.trim().is_empty())
        });
    }
    merged.duration_ms = group
        .iter()
        .map(|entry| entry.track.duration_ms)
        .max()
        .unwrap_or(merged.duration_ms);
    if merged.file_size_bytes == 0 {
        merged.file_size_bytes = group
            .iter()
            .map(|entry| entry.track.file_size_bytes)
            .find(|size| *size > 0)
            .unwrap_or(0);
    }
    if merged.modified_at_ms == 0 {
        merged.modified_at_ms = group
            .iter()
            .map(|entry| entry.track.modified_at_ms)
            .find(|mtime| *mtime != 0)
            .unwrap_or(0);
    }
    merged.added_at_ms = group
        .iter()
        .map(|entry| entry.track.added_at_ms)
        .min()
        .unwrap_or(merged.added_at_ms);
    if merged.content_hash.is_none() {
        merged.content_hash = group
            .iter()
            .find_map(|entry| entry.track.content_hash.clone());
    }
    merged.artists = split_artists(&merged.artist);
    merged
}

fn metadata_score(track: &Track) -> i32 {
    let mut score = 0;
    if is_real_title(&track.title, &track.file_path) {
        score += 4;
    }
    if is_real_artist(&track.artist) {
        score += 2;
    }
    if track
        .album
        .as_deref()
        .is_some_and(|album| !album.trim().is_empty())
    {
        score += 1;
    }
    if track.duration_ms > 0 {
        score += 1;
    }
    score
}

fn is_real_title(title: &str, file_path: &str) -> bool {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return false;
    }
    let stem = Path::new(file_path)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    !trimmed.eq_ignore_ascii_case(stem)
}

fn is_real_artist(artist: &str) -> bool {
    let trimmed = artist.trim();
    !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("Unknown Artist")
}

fn update_track_row_tx(tx: &Transaction<'_>, track: &Track) -> Result<(), rusqlite::Error> {
    tx.execute(
        "UPDATE tracks
         SET title = ?1, artist = ?2, album = ?3, file_path = ?4,
             duration_ms = ?5, file_size_bytes = ?6, modified_at_ms = ?7,
             format = ?8, content_hash = ?9, added_at_ms = ?10, genre = ?11
         WHERE id = ?12",
        params![
            track.title,
            track.artist,
            track.album,
            track.file_path,
            track.duration_ms.min(i64::MAX as u64) as i64,
            track.file_size_bytes.min(i64::MAX as u64) as i64,
            track.modified_at_ms,
            track.format,
            track.content_hash,
            track.added_at_ms,
            track.genre,
            track.id
        ],
    )?;
    Ok(())
}

fn replace_track_artists_tx(
    tx: &Transaction<'_>,
    track_id: &str,
    artist: &str,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "DELETE FROM track_artists WHERE track_id = ?1",
        params![track_id],
    )?;
    for (idx, name) in split_artists(artist).iter().enumerate() {
        tx.execute(
            "INSERT OR IGNORE INTO track_artists (track_id, artist_name, position)
             VALUES (?1, ?2, ?3)",
            params![track_id, name, idx as i64],
        )?;
    }
    Ok(())
}

fn read_track_yt_video_id_tx(
    tx: &Transaction<'_>,
    track_id: &str,
) -> Result<Option<String>, rusqlite::Error> {
    tx.query_row(
        "SELECT yt_video_id FROM tracks WHERE id = ?1",
        params![track_id],
        |r| r.get(0),
    )
    .optional()
    .map(Option::flatten)
}

fn repoint_track_references_tx(
    tx: &Transaction<'_>,
    from_id: &str,
    to_id: &str,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position, added_at_ms)
         SELECT playlist_id, ?2, position, added_at_ms
         FROM playlist_tracks
         WHERE track_id = ?1",
        params![from_id, to_id],
    )?;
    tx.execute(
        "DELETE FROM playlist_tracks WHERE track_id = ?1",
        params![from_id],
    )?;
    tx.execute(
        "UPDATE play_history SET track_id = ?2 WHERE track_id = ?1",
        params![from_id, to_id],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO track_lyrics (track_id, synced_lrc, plain_lyrics, source, fetched_at_ms)
         SELECT ?2, synced_lrc, plain_lyrics, source, fetched_at_ms
         FROM track_lyrics
         WHERE track_id = ?1",
        params![from_id, to_id],
    )?;
    tx.execute(
        "DELETE FROM track_lyrics WHERE track_id = ?1",
        params![from_id],
    )?;
    Ok(())
}

fn delete_track_row_tx(tx: &Transaction<'_>, track_id: &str) -> Result<(), rusqlite::Error> {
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
    Ok(())
}

fn has_supported_extension(file_path: &str) -> bool {
    Path::new(file_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| SUPPORTED_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Resolves an existing relative track path against known roots, preferring
/// the most specific root when the file exists under more than one.
fn resolve_relative_path(file_path: &str, roots: &[PathBuf]) -> Option<String> {
    if file_path.contains('\0')
        || Path::new(file_path).components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return None;
    }

    let mut best: Option<(usize, String)> = None;
    for root in roots {
        let candidate = root.join(file_path);
        let Ok(meta) = fs::symlink_metadata(&candidate) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let candidate_norm = normalize_slashes(&candidate.to_string_lossy());
        let root_len = normalize_slashes(&root.to_string_lossy()).len();
        if best
            .as_ref()
            .is_none_or(|(best_len, _)| root_len > *best_len)
        {
            best = Some((root_len, candidate_norm));
        }
    }
    best.map(|(_, path)| path)
}

fn relative_under_any_root(file_path: &str, roots: &[PathBuf]) -> Option<String> {
    if !Path::new(file_path).is_absolute() {
        return None;
    }
    let mut best: Option<(usize, String)> = None;
    for root in roots {
        let Some(rel) = relative_under_root(file_path, root) else {
            continue;
        };
        let root_len = normalize_slashes(&root.to_string_lossy()).len();
        if best
            .as_ref()
            .is_none_or(|(best_len, _)| root_len > *best_len)
        {
            best = Some((root_len, rel));
        }
    }
    best.map(|(_, rel)| rel)
}

fn relative_under_root(file_path: &str, root: &Path) -> Option<String> {
    let file_norm = normalize_slashes(file_path);
    let root_raw = root.to_string_lossy();
    let root_norm = normalize_slashes(root_raw.trim_end_matches(['/', '\\']));
    let file_cmp = compare_key(&file_norm);
    let root_cmp = compare_key(&root_norm);

    if file_cmp.len() <= root_cmp.len() || !file_cmp.starts_with(&root_cmp) {
        return None;
    }
    if file_cmp.as_bytes().get(root_cmp.len()) != Some(&b'/') {
        return None;
    }
    let rel = file_norm.get(root_norm.len() + 1..)?;
    if rel.is_empty() {
        None
    } else {
        Some(rel.to_string())
    }
}

fn normalize_slashes(path: &str) -> String {
    path.replace('\\', "/")
}

fn compare_key(path: &str) -> String {
    #[cfg(windows)]
    {
        path.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use rustune_core::{PlayEvent, Playlist, PlaylistSource};
    use tempfile::tempdir;

    use super::*;

    fn track(id: &str, title: &str, artist: &str, file_path: &str) -> Track {
        Track {
            id: id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            artists: Vec::new(),
            album: None,
            genre: None,
            file_path: file_path.to_string(),
            duration_ms: 0,
            file_size_bytes: 128,
            modified_at_ms: 100,
            format: "m4a".to_string(),
            content_hash: None,
            added_at_ms: 10,
        }
    }

    #[test]
    fn merges_absolute_and_relative_duplicates_keeping_metadata_and_refs() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let audio = root.join("abc123.m4a");
        fs::write(&audio, b"fake-audio").unwrap();
        let abs = audio.to_string_lossy().into_owned();

        let db = LibraryDb::open_in_memory().unwrap();
        db.upsert_track(&track("rel", "abc123", "Unknown Artist", "abc123.m4a"))
            .unwrap();
        let mut rich = track("abs", "Real Song", "Real Artist", &abs);
        rich.duration_ms = 180_000;
        db.upsert_track(&rich).unwrap();

        db.create_playlist(&Playlist {
            id: "p1".into(),
            name: "Favorites".into(),
            description: None,
            source: PlaylistSource::Local,
            track_ids: vec!["abs".into()],
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .unwrap();
        db.record_play_event(&PlayEvent {
            id: "e1".into(),
            track_id: "abs".into(),
            artist: "Real Artist".into(),
            started_at_ms: 1,
            listened_ms: 1_000,
            duration_ms: 180_000,
            completed: false,
            skipped: false,
        })
        .unwrap();

        let changed = db.reconcile_library_paths(&[root.to_path_buf()]).unwrap();
        assert!(changed >= 2);

        let tracks = db.list_tracks(0, 10).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Real Song");
        assert_eq!(tracks[0].artist, "Real Artist");
        assert_eq!(tracks[0].file_path, "abc123.m4a");
        assert_eq!(tracks[0].duration_ms, 180_000);
        assert_eq!(
            db.list_playlists().unwrap()[0].track_ids,
            vec![tracks[0].id.clone()]
        );
        assert_eq!(db.list_play_events(10).unwrap()[0].track_id, tracks[0].id);

        // Idempotent on a second run.
        let second = db.reconcile_library_paths(&[root.to_path_buf()]).unwrap();
        assert_eq!(second, 0);
        assert_eq!(db.list_tracks(0, 10).unwrap().len(), 1);
    }

    #[test]
    fn canonicalizes_single_absolute_path_to_relative() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let audio = root.join("nested").join("song.flac");
        fs::create_dir_all(audio.parent().unwrap()).unwrap();
        fs::write(&audio, b"fake-audio").unwrap();

        let db = LibraryDb::open_in_memory().unwrap();
        db.upsert_track(&track("abs", "Song", "Artist", &audio.to_string_lossy()))
            .unwrap();

        db.reconcile_library_paths(&[root.to_path_buf()]).unwrap();
        let tracks = db.list_tracks(0, 10).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].file_path, "nested/song.flac");
        assert_eq!(tracks[0].id, "abs");
    }

    #[test]
    fn prefers_most_specific_nested_root() {
        let dir = tempdir().unwrap();
        let parent = dir.path();
        let child = parent.join("downloads");
        fs::create_dir_all(&child).unwrap();
        let audio = child.join("song.m4a");
        fs::write(&audio, b"fake-audio").unwrap();

        let db = LibraryDb::open_in_memory().unwrap();
        db.upsert_track(&track("rel", "song", "Unknown Artist", "song.m4a"))
            .unwrap();
        db.upsert_track(&track(
            "prefixed",
            "song",
            "Unknown Artist",
            "downloads/song.m4a",
        ))
        .unwrap();
        let mut rich = track("abs", "Real Song", "Real Artist", &audio.to_string_lossy());
        rich.duration_ms = 90_000;
        db.upsert_track(&rich).unwrap();

        db.reconcile_library_paths(&[parent.to_path_buf(), child.clone()])
            .unwrap();
        let tracks = db.list_tracks(0, 10).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Real Song");
        assert_eq!(tracks[0].file_path, "song.m4a");
    }

    #[test]
    fn prunes_legacy_webm_tracks() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let db = LibraryDb::open_in_memory().unwrap();
        db.upsert_track(&track("webm", "vid", "Unknown Artist", "vid.webm"))
            .unwrap();
        db.upsert_track(&track("m4a", "Real", "Artist", "vid.m4a"))
            .unwrap();

        db.reconcile_library_paths(&[root.to_path_buf()]).unwrap();
        let tracks = db.list_tracks(0, 10).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "m4a");
    }
}
