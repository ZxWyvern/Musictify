use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rayon::prelude::*;
use rustune_core::normalizer::{normalize_artist_name, split_artists};
use rustune_core::Track;
use uuid::Uuid;
use walkdir::WalkDir;

use crate::db::LibraryDb;
use crate::error::LibraryError;

/// Audio extensions indexed by the parallel folder scanner.
///
/// Legacy `.webm` downloads are excluded because the bundled `symphonia`
/// build has no Opus decoder and imports now target decodable AAC/`m4a`.
pub const SUPPORTED_EXTENSIONS: &[&str] = &["mp3", "flac", "opus", "m4a", "ogg"];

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
/// - Skips files whose relative path, size, and modification time are already indexed.
pub fn scan_directory(db: &LibraryDb, root_dir: &Path) -> Result<ScanSummary, LibraryError> {
    if !root_dir.exists() {
        return Err(LibraryError::InvalidPath(format!(
            "library root does not exist: {}",
            root_dir.display()
        )));
    }

    // Merge legacy absolute/relative duplicates, canonicalize paths, and prune
    // tracks for formats that can no longer be decoded (e.g. old `.webm`).
    db.reconcile_library_paths(&[root_dir.to_path_buf()])?;

    let existing = db.load_indexed_file_stamps()?;
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let candidate_paths: Vec<_> = WalkDir::new(root_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .filter(|entry| has_supported_extension(entry.path()))
        .map(|entry| entry.into_path())
        .collect();

    let discovered = candidate_paths.len();

    let parsed: Vec<Option<Track>> = candidate_paths
        .par_iter()
        .map(|abs_path| {
            let rel = abs_path.strip_prefix(root_dir).ok()?;
            let rel_posix = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");

            let meta = abs_path.metadata().ok()?;
            let file_size_bytes = meta.len();
            let modified_at_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);

            if let Some(&(prev_size, prev_mtime)) = existing.get(&rel_posix) {
                if prev_size == file_size_bytes && prev_mtime == modified_at_ms {
                    return None;
                }
            }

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
                content_hash: None,
                added_at_ms: now_ms,
            })
        })
        .collect();

    let to_upsert: Vec<Track> = parsed.into_iter().flatten().collect();
    let indexed = to_upsert.len();
    let skipped = discovered.saturating_sub(indexed);

    db.upsert_tracks_batch(&to_upsert)?;

    Ok(ScanSummary {
        discovered,
        indexed,
        skipped,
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
    use std::fs;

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
    }
}
