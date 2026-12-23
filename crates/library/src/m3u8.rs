//! Playlist `.m3u8` export and import helpers (PRD F-07, §6.4, §6.5).
//!
//! Always writes relative POSIX paths (`tracks/...`) so exported playlists stay
//! portable across folders and operating systems.

use std::collections::HashMap;

use rustune_core::Track;

/// A single entry parsed from an `.m3u8` playlist file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3u8Entry {
    pub path: String,
    pub duration_secs: Option<i64>,
    pub display_title: Option<String>,
}

/// Result of matching imported `.m3u8` entries against an indexed library.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct M3u8ImportReport {
    pub matched_track_ids: Vec<String>,
    pub unmatched_entries: Vec<M3u8Entry>,
}

/// Exports a playlist and its ordered tracks to standard UTF-8 `#EXTM3U` format.
pub fn export_m3u8(playlist_name: &str, tracks: &[Track]) -> String {
    let mut out = String::new();
    out.push_str("#EXTM3U\n");
    let safe_name = playlist_name.replace(['\r', '\n'], " ");
    out.push_str(&format!("#PLAYLIST:{safe_name}\n"));

    for track in tracks {
        let secs = (track.duration_ms / 1000).min(i64::MAX as u64) as i64;
        let artist = track.artist.replace(['\r', '\n', '\0'], " ");
        let title = track.title.replace(['\r', '\n', '\0'], " ");
        let path = track
            .file_path
            .replace('\\', "/")
            .replace(['\r', '\n', '\0'], "");
        out.push_str(&format!("#EXTINF:{secs},{artist} - {title}\n"));
        out.push_str(&path);
        out.push('\n');
    }

    out
}

fn is_safe_m3u8_path(normalized_path: &str) -> bool {
    if normalized_path.is_empty()
        || normalized_path.contains('\0')
        || normalized_path.contains("://")
    {
        return false;
    }
    !normalized_path
        .split('/')
        .any(|seg| seg == ".." || seg.chars().any(char::is_control))
}

/// Parses an `.m3u8` playlist string (tolerating CRLF/LF, comments, and blank lines).
///
/// Rejects entries with URI schemes (`http://`, `file://`, etc.), NUL/control characters,
/// or `..` path traversal segments.
pub fn parse_m3u8(content: &str) -> Vec<M3u8Entry> {
    let mut entries = Vec::new();
    let mut pending_duration: Option<i64> = None;
    let mut pending_title: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line == "#EXTM3U" {
            pending_duration = None;
            pending_title = None;
            continue;
        }
        if let Some(extinf) = line.strip_prefix("#EXTINF:") {
            let (dur_str, title_opt) = match extinf.split_once(',') {
                Some((d, t)) => (d.trim(), Some(t.trim().to_string())),
                None => (extinf.trim(), None),
            };
            pending_duration = dur_str.parse::<i64>().ok();
            pending_title = title_opt.filter(|t| !t.is_empty());
            continue;
        }
        if line.starts_with('#') {
            continue;
        }

        let normalized_path = line.replace('\\', "/");
        let dur = pending_duration.take();
        let title = pending_title.take();
        if !is_safe_m3u8_path(&normalized_path) {
            continue;
        }
        entries.push(M3u8Entry {
            path: normalized_path,
            duration_secs: dur,
            display_title: title,
        });
    }

    entries
}

/// Matches parsed `.m3u8` entries against tracks indexed in the local library.
///
/// Matches by normalized relative path first, then falls back to filename match.
pub fn match_m3u8_to_library(entries: &[M3u8Entry], library_tracks: &[Track]) -> M3u8ImportReport {
    let mut by_path: HashMap<String, &str> = HashMap::new();
    let mut by_filename: HashMap<String, &str> = HashMap::new();

    for track in library_tracks {
        let norm = track.file_path.replace('\\', "/").to_ascii_lowercase();
        by_path.insert(norm.clone(), track.id.as_str());
        if let Some(name) = norm.rsplit('/').next().filter(|n| !n.is_empty()) {
            by_filename
                .entry(name.to_string())
                .or_insert(track.id.as_str());
        }
    }

    let mut report = M3u8ImportReport::default();
    for entry in entries {
        let norm = entry.path.replace('\\', "/").to_ascii_lowercase();
        if !is_safe_m3u8_path(&norm) {
            report.unmatched_entries.push(entry.clone());
            continue;
        }
        let matched = by_path.get(&norm).copied().or_else(|| {
            norm.rsplit('/')
                .next()
                .filter(|n| !n.is_empty())
                .and_then(|name| by_filename.get(name).copied())
        });

        match matched {
            Some(id) => report.matched_track_ids.push(id.to_string()),
            None => report.unmatched_entries.push(entry.clone()),
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, title: &str, artist: &str, path: &str, dur_ms: u64) -> Track {
        Track {
            id: id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            artists: vec![artist.to_string()],
            album: None,
            genre: None,
            file_path: path.to_string(),
            duration_ms: dur_ms,
            file_size_bytes: 0,
            modified_at_ms: 0,
            format: "flac".to_string(),
            content_hash: None,
            added_at_ms: 0,
        }
    }

    #[test]
    fn roundtrips_m3u8_export_and_parse() {
        let tracks = vec![
            track(
                "1",
                "Midnight Glass",
                "Aurora Vale",
                "tracks/a.flac",
                224_000,
            ),
            track("2", "Neon Rain", "Solis", "tracks/b.opus", 198_500),
        ];
        let text = export_m3u8("Favorites", &tracks);
        assert!(text.starts_with("#EXTM3U\n#PLAYLIST:Favorites\n"));

        let parsed = parse_m3u8(&text.replace('\n', "\r\n"));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].path, "tracks/a.flac");
        assert_eq!(parsed[0].duration_secs, Some(224));
        assert_eq!(
            parsed[0].display_title.as_deref(),
            Some("Aurora Vale - Midnight Glass")
        );
        assert_eq!(parsed[1].path, "tracks/b.opus");
        assert_eq!(parsed[1].duration_secs, Some(198));
    }

    #[test]
    fn matches_imported_entries_by_path_and_filename_fallback() {
        let library = vec![
            track("t1", "Song A", "Artist A", "music/sub/song_a.flac", 180_000),
            track("t2", "Song B", "Artist B", "music/song_b.opus", 200_000),
        ];
        let entries = parse_m3u8(
            "#EXTM3U\nmusic/sub/song_a.flac\nC:\\OldPc\\song_b.opus\nmissing/track.mp3\n",
        );

        let report = match_m3u8_to_library(&entries, &library);
        assert_eq!(report.matched_track_ids, vec!["t1", "t2"]);
        assert_eq!(report.unmatched_entries.len(), 1);
        assert_eq!(report.unmatched_entries[0].path, "missing/track.mp3");
    }

    #[test]
    fn rejects_traversal_and_remote_urls_and_strips_newline_injection() {
        let evil_m3u8 = "\
#EXTM3U
#EXTINF:120,Evil
../../etc/passwd
https://evil.example/stream.mp3
file:///C:/Windows/win.ini
tracks/safe.flac
";
        let parsed = parse_m3u8(evil_m3u8);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].path, "tracks/safe.flac");

        let exported = export_m3u8(
            "My\nPlaylist",
            &[track(
                "1",
                "Title\nBad",
                "Artist",
                "tracks/a\n#EXT.flac",
                1000,
            )],
        );
        assert!(!exported.contains("\n#EXT.flac"));
        assert!(exported.contains("tracks/a#EXT.flac\n"));
    }
}
