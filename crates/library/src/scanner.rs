use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rayon::prelude::*;
use rustune_core::normalizer::{normalize_artist_name, split_artists};
use rustune_core::Track;
use uuid::Uuid;
use walkdir::WalkDir;

use crate::db::LibraryDb;
use crate::error::LibraryError;
use crate::metadata::compute_file_content_hash;
use crate::repo::IndexedFileStamp;

/// Audio extensions indexed by the parallel folder scanner.
///
/// Legacy `.webm` downloads are excluded because the bundled `symphonia`
/// build has no Opus decoder and imports now target decodable AAC/`m4a`.
pub const SUPPORTED_EXTENSIONS: &[&str] = &["mp3", "flac", "opus", "m4a", "ogg"];

/// Maximum number of discovered tracks parsed and flushed to SQLite per batch.
pub const SCANNER_BATCH_SIZE: usize = 250;

/// Summary returned by [`scan_directory`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanSummary {
    pub discovered: usize,
    pub indexed: usize,
    pub skipped: usize,
}

/// Scans `root_dir` in parallel (`walkdir` + `rayon`) without copying audio files.
///
/// - Supports `.mp3`, `.flac`, `.opus`, `.m4a`, `.ogg` (case-insensitive).
/// - Stores `file_path` relative to `root_dir` using `/` separators for portability.
/// - Parses simple `Artist - Title` filename fallback when metadata tags are absent.
/// - Skips files whose relative path, size, and modification time are already indexed
///   with a computed content hash.
/// - Flushes parsed tracks in bounded batches of [`SCANNER_BATCH_SIZE`].
pub fn scan_directory(db: &LibraryDb, root_dir: &Path) -> Result<ScanSummary, LibraryError> {
    scan_directory_with_batch_size(db, root_dir, SCANNER_BATCH_SIZE)
}

/// Scans `root_dir` using an explicit SQLite batch size (clamped to at least 1).
pub fn scan_directory_with_batch_size(
    db: &LibraryDb,
    root_dir: &Path,
    batch_size: usize,
) -> Result<ScanSummary, LibraryError> {
    let root_meta = fs::metadata(root_dir).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            LibraryError::InvalidPath(format!(
                "library root does not exist: {}",
                root_dir.display()
            ))
        } else {
            LibraryError::Io(err)
        }
    })?;
    if !root_meta.is_dir() {
        return Err(LibraryError::InvalidPath(format!(
            "library root is not a directory: {}",
            root_dir.display()
        )));
    }

    let batch_size = batch_size.max(1);

    // Merge legacy absolute/relative duplicates, canonicalize paths, and prune
    // tracks for formats that can no longer be decoded (e.g. old `.webm`).
    db.reconcile_library_paths(&[root_dir.to_path_buf()])?;

    let existing = db.load_indexed_file_stamps()?;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);

    let mut discovered = 0usize;
    let mut indexed = 0usize;
    let mut batch_paths: Vec<PathBuf> = Vec::with_capacity(batch_size);

    for entry in WalkDir::new(root_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .filter(|entry| has_supported_extension(entry.path()))
    {
        batch_paths.push(entry.into_path());
        if batch_paths.len() >= batch_size {
            let (batch_discovered, batch_indexed) =
                process_and_flush_batch(db, root_dir, &batch_paths, &existing, now_ms)?;
            discovered += batch_discovered;
            indexed += batch_indexed;
            batch_paths.clear();
        }
    }

    if !batch_paths.is_empty() {
        let (batch_discovered, batch_indexed) =
            process_and_flush_batch(db, root_dir, &batch_paths, &existing, now_ms)?;
        discovered += batch_discovered;
        indexed += batch_indexed;
    }

    let skipped = discovered.saturating_sub(indexed);

    Ok(ScanSummary {
        discovered,
        indexed,
        skipped,
    })
}

fn process_and_flush_batch(
    db: &LibraryDb,
    root_dir: &Path,
    batch_paths: &[PathBuf],
    existing: &HashMap<String, IndexedFileStamp>,
    now_ms: i64,
) -> Result<(usize, usize), LibraryError> {
    let batch_discovered = batch_paths.len();
    let tracks: Vec<Track> = batch_paths
        .par_iter()
        .filter_map(|abs_path| parse_track_if_changed(abs_path, root_dir, existing, now_ms))
        .collect();
    let batch_indexed = tracks.len();
    db.upsert_tracks_batch(&tracks)?;
    Ok((batch_discovered, batch_indexed))
}

fn parse_track_if_changed(
    abs_path: &Path,
    root_dir: &Path,
    existing: &HashMap<String, IndexedFileStamp>,
    now_ms: i64,
) -> Option<Track> {
    let rel = abs_path.strip_prefix(root_dir).ok()?;
    let mut rel_parts = Vec::new();
    for comp in rel.components() {
        if let Component::Normal(part) = comp {
            let s = part.to_str()?;
            rel_parts.push(s);
        }
    }
    if rel_parts.is_empty() {
        return None;
    }
    let rel_posix = rel_parts.join("/");

    let meta = fs::symlink_metadata(abs_path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let file_size_bytes = meta.len();
    let modified_at_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);

    if let Some(prev) = existing.get(&rel_posix) {
        if prev.size == file_size_bytes
            && prev.modified_at_ms == modified_at_ms
            && prev.content_hash.is_some()
        {
            return None;
        }
    }

    let content_hash = compute_file_content_hash(abs_path).ok();

    let format = abs_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let stem = abs_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown Title");

    let mut tags = crate::metadata::read_audio_metadata(abs_path);
    if tags.title.is_none() || tags.artist.is_none() {
        if let Some(sidecar) = crate::metadata::read_yt_dlp_sidecar_metadata(abs_path) {
            if tags.title.is_none() {
                tags.title = sidecar.title;
            }
            if tags.artist.is_none() {
                tags.artist = sidecar.artist;
            }
            if tags.album.is_none() {
                tags.album = sidecar.album;
            }
            if tags.duration_ms.is_none() {
                tags.duration_ms = sidecar.duration_ms;
            }
        }
    }
    let (fallback_artist, fallback_title) = parse_artist_title_from_stem(stem);
    let artist = tags
        .artist
        .map(|a| normalize_artist_name(&a))
        .filter(|a| !a.is_empty())
        .unwrap_or(fallback_artist);
    let title = tags.title.unwrap_or(fallback_title);
    let artists = split_artists(&artist);

    Some(Track {
        id: Uuid::new_v4().to_string(),
        title,
        artist,
        artists,
        album: tags.album,
        genre: tags.genre,
        file_path: rel_posix,
        duration_ms: tags.duration_ms.unwrap_or(0),
        file_size_bytes,
        modified_at_ms,
        format,
        content_hash,
        added_at_ms: now_ms,
    })
}

fn has_supported_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| SUPPORTED_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn parse_artist_title_from_stem(stem: &str) -> (String, String) {
    if let Some((artist_raw, title_raw)) = stem.split_once(" - ") {
        let artist = normalize_artist_name(artist_raw);
        let title = title_raw.trim().to_string();
        if !artist.is_empty() && !title.is_empty() {
            return (artist, title);
        }
    }
    ("Unknown Artist".to_string(), stem.trim().to_string())
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::time::Duration;

    use rustune_core::{Playlist, PlaylistSource};
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn uses_yt_dlp_sidecar_metadata_when_audio_has_no_tags() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("vid123.m4a"), b"fake-audio").unwrap();
        fs::write(
            root.join("vid123.info.json"),
            r#"{"title":"Real Title","uploader":"Real Artist - Topic","duration":123.5}"#,
        )
        .unwrap();

        let db = LibraryDb::open_in_memory().unwrap();
        scan_directory(&db, root).unwrap();

        let tracks = db.list_tracks(0, 10).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Real Title");
        assert_eq!(tracks[0].artist, "Real Artist");
        assert_eq!(tracks[0].duration_ms, 123_500);
        assert_eq!(tracks[0].file_path, "vid123.m4a");
        assert!(tracks[0].content_hash.is_some());
    }

    #[test]
    fn multi_batch_scan_inserts_all_tracks_cleanly() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let total_tracks = SCANNER_BATCH_SIZE + 15;

        for idx in 0..total_tracks {
            let filename = format!("Artist {idx:03} - Track {idx:03}.flac");
            fs::write(root.join(filename), format!("payload-{idx:03}").as_bytes()).unwrap();
        }

        let db = LibraryDb::open_in_memory().unwrap();
        let summary = scan_directory(&db, root).unwrap();
        assert_eq!(summary.discovered, total_tracks);
        assert_eq!(summary.indexed, total_tracks);
        assert_eq!(summary.skipped, 0);

        let loaded = db.list_tracks(0, total_tracks + 10).unwrap();
        assert_eq!(loaded.len(), total_tracks);
        assert!(loaded.iter().all(|t| t.content_hash.is_some()));

        let rescan = scan_directory(&db, root).unwrap();
        assert_eq!(rescan.discovered, total_tracks);
        assert_eq!(rescan.indexed, 0);
        assert_eq!(rescan.skipped, total_tracks);
    }

    #[test]
    fn configurable_batch_helper_handles_multiple_batches_and_reconcile() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        for idx in 0..10 {
            let filename = format!("Band {idx} - Song {idx}.opus");
            fs::write(root.join(filename), format!("audio-{idx}").as_bytes()).unwrap();
        }

        let db = LibraryDb::open_in_memory().unwrap();
        // Legacy unsupported entry should still be pruned by reconcile during batched scan.
        db.upsert_track(&Track {
            id: "legacy-webm".to_string(),
            title: "Legacy".to_string(),
            artist: "Old".to_string(),
            artists: vec!["Old".to_string()],
            album: None,
            genre: None,
            file_path: "legacy.webm".to_string(),
            duration_ms: 10_000,
            file_size_bytes: 128,
            modified_at_ms: 100,
            format: "webm".to_string(),
            content_hash: None,
            added_at_ms: 100,
        })
        .unwrap();

        let summary = scan_directory_with_batch_size(&db, root, 3).unwrap();
        assert_eq!(summary.discovered, 10);
        assert_eq!(summary.indexed, 10);
        assert_eq!(summary.skipped, 0);

        let tracks = db.list_tracks(0, 50).unwrap();
        assert_eq!(tracks.len(), 10);
        assert!(tracks.iter().all(|t| t.id != "legacy-webm"));
    }

    #[test]
    fn rescan_detects_content_change_when_file_size_matches() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let audio_path = root.join("Daft Punk - Something About Us.flac");

        let v1_bytes = b"same-len-audio-1";
        let v2_bytes = b"same-len-audio-2";
        assert_eq!(v1_bytes.len(), v2_bytes.len());

        fs::write(&audio_path, v1_bytes).unwrap();
        let expected_hash_v1 = compute_file_content_hash(&audio_path).unwrap();

        let db = LibraryDb::open_in_memory().unwrap();
        let first = scan_directory(&db, root).unwrap();
        assert_eq!(first.indexed, 1);

        let initial_track = db.list_tracks(0, 10).unwrap().pop().unwrap();
        assert_eq!(
            initial_track.content_hash.as_deref(),
            Some(expected_hash_v1.as_str())
        );

        // Attach track to a playlist to verify rescan preserves track ID and references.
        db.create_playlist(&Playlist {
            id: "pl-1".to_string(),
            name: "Chill".to_string(),
            description: None,
            source: PlaylistSource::Local,
            track_ids: vec![initial_track.id.clone()],
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .unwrap();

        // Overwrite with identical length bytes and bump mtime deterministically.
        fs::write(&audio_path, v2_bytes).unwrap();
        let bumped_mtime = SystemTime::now() + Duration::from_secs(5);
        File::options()
            .write(true)
            .open(&audio_path)
            .unwrap()
            .set_modified(bumped_mtime)
            .unwrap();
        let expected_hash_v2 = compute_file_content_hash(&audio_path).unwrap();
        assert_ne!(expected_hash_v1, expected_hash_v2);

        let second = scan_directory(&db, root).unwrap();
        assert_eq!(second.discovered, 1);
        assert_eq!(second.indexed, 1);
        assert_eq!(second.skipped, 0);

        let updated_track = db.list_tracks(0, 10).unwrap().pop().unwrap();
        assert_eq!(updated_track.id, initial_track.id);
        assert_eq!(updated_track.file_size_bytes, v2_bytes.len() as u64);
        assert_eq!(
            updated_track.content_hash.as_deref(),
            Some(expected_hash_v2.as_str())
        );
        assert_eq!(
            db.list_playlists().unwrap()[0].track_ids,
            vec![initial_track.id]
        );
    }

    #[test]
    fn rejects_missing_or_non_directory_root() {
        let dir = tempdir().unwrap();
        let db = LibraryDb::open_in_memory().unwrap();

        let missing = dir.path().join("does_not_exist");
        assert!(matches!(
            scan_directory(&db, &missing),
            Err(LibraryError::InvalidPath(_))
        ));

        let file_root = dir.path().join("not_a_dir.flac");
        fs::write(&file_root, b"audio").unwrap();
        assert!(matches!(
            scan_directory(&db, &file_root),
            Err(LibraryError::InvalidPath(_))
        ));
    }
}
