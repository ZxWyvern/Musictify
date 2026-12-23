//! Local SQLite (WAL + FTS5) library storage, migrations, and parallel folder scanner.
//!
//! This crate never depends on `rustune-ui`.

pub mod backup;
pub mod db;
pub mod error;
pub mod m3u8;
pub mod metadata;
mod reconcile;
pub mod repo;
pub mod scanner;

pub use backup::{export_musicbak, import_musicbak, BackupManifest, MUSICBAK_FORMAT_VERSION};
pub use db::{LibraryDb, Migration, MIGRATIONS};
pub use error::LibraryError;
pub use m3u8::{export_m3u8, match_m3u8_to_library, parse_m3u8, M3u8Entry, M3u8ImportReport};
pub use metadata::{
    compute_file_content_hash, read_audio_metadata, read_replaygain_tags,
    read_yt_dlp_sidecar_metadata, write_audio_metadata, AudioMetadata, ReplayGainTags,
};
pub use repo::TrackLyrics;
pub use scanner::{
    scan_directory, scan_directory_with_batch_size, ScanSummary, SCANNER_BATCH_SIZE,
    SUPPORTED_EXTENSIONS,
};

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use rustune_core::{DownloadItem, DownloadStatus, PlayEvent, Playlist, PlaylistSource, Track};
    use tempfile::tempdir;

    use super::*;

    fn sample_track(id: &str, title: &str, artist: &str, path: &str) -> Track {
        Track {
            id: id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            artists: Vec::new(),
            album: Some("Discovery".to_string()),
            genre: None,
            file_path: path.to_string(),
            duration_ms: 210_000,
            file_size_bytes: 1_024,
            modified_at_ms: 1_700_000_000_000,
            format: "flac".to_string(),
            content_hash: None,
            added_at_ms: 1_700_000_000_000,
        }
    }

    #[test]
    fn migration_creates_backup_and_restores_on_failure() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("library.db");
        let db = LibraryDb::open(&db_path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 4);

        let mut track = sample_track("t1", "One More Time", "Daft Punk", "daft.flac");
        track.genre = Some("Electronic".to_string());
        db.upsert_track(&track).unwrap();
        let loaded = db.list_tracks(0, 10).unwrap();
        assert_eq!(loaded[0].genre.as_deref(), Some("Electronic"));

        db.set_track_yt_video_id("t1", "FGBhQbmPwH8").unwrap();
        let deduped = db
            .find_track_by_yt_video_id("FGBhQbmPwH8")
            .unwrap()
            .expect("track by yt_video_id");
        assert_eq!(deduped.id, "t1");

        db.upsert_track_lyrics(
            "t1",
            Some("[00:12.00]One more time"),
            Some("One more time"),
            "lrclib",
            1_700_000_000_000,
        )
        .unwrap();
        let cached = db.get_track_lyrics("t1").unwrap().expect("cached lyrics");
        assert_eq!(
            cached.synced_lrc.as_deref(),
            Some("[00:12.00]One more time")
        );
        assert_eq!(cached.source, "lrclib");

        let bad_migration = [Migration {
            version: 5,
            sql: "INVALID SQL SYNTAX THAT MUST FAIL;",
        }];
        let err = db.run_migrations(&bad_migration);
        assert!(err.is_err());

        let backup_path = Path::new(&format!("{}.bak.5", db_path.display())).to_path_buf();
        assert!(
            backup_path.exists(),
            "expected migration backup at {}",
            backup_path.display()
        );
        assert_eq!(db.schema_version().unwrap(), 4);
    }

    #[test]
    fn merge_play_history_from_legacy_db_matches_rescanned_tracks() {
        let dir = tempdir().unwrap();
        let legacy_path = dir.path().join("legacy.db");
        let current_path = dir.path().join("current.db");

        let legacy_db = LibraryDb::open(&legacy_path).unwrap();
        let old_track = sample_track("old-id", "One More Time", "Daft Punk", "daft.flac");
        legacy_db.upsert_track(&old_track).unwrap();
        legacy_db
            .record_play_event(&PlayEvent {
                id: "ev-1".to_string(),
                track_id: "old-id".to_string(),
                artist: "Daft Punk".to_string(),
                started_at_ms: 1_700_000_000_000,
                listened_ms: 120_000,
                duration_ms: 210_000,
                completed: true,
                skipped: false,
            })
            .unwrap();

        let current_db = LibraryDb::open(&current_path).unwrap();
        assert!(!current_db.has_any_tracks_or_history().unwrap());
        let new_track = sample_track("new-id", "One More Time", "Daft Punk", "daft.flac");
        current_db.upsert_track(&new_track).unwrap();

        let merged = current_db.merge_play_history_from(&legacy_path).unwrap();
        assert_eq!(merged, 1);
        let events = current_db.list_play_events(10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].track_id, "new-id");
    }

    #[test]
    fn fts5_prefix_search_and_artist_normalization() {
        let db = LibraryDb::open_in_memory().unwrap();
        db.upsert_track(&sample_track(
            "t1",
            "Midnight City",
            "M83 feat. Zola Jesus - Topic",
            "m83/midnight.flac",
        ))
        .unwrap();
        db.upsert_track(&sample_track(
            "t2",
            "Harder Better Faster",
            "Daft Punk",
            "daft/hbf.mp3",
        ))
        .unwrap();

        let results = db.search_tracks("Midn", 10).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Midnight City");
        assert_eq!(results[0].artists, vec!["M83", "Zola Jesus"]);

        let page = db.list_tracks(0, 1).unwrap();
        assert_eq!(page.len(), 1);
    }

    #[test]
    fn playlist_play_history_and_download_queue_crud() {
        let db = LibraryDb::open_in_memory().unwrap();
        db.upsert_track(&sample_track("t1", "Song A", "Artist A", "a.mp3"))
            .unwrap();

        let pl = Playlist {
            id: "p1".into(),
            name: "Favorites".into(),
            description: Some("Top picks".into()),
            source: PlaylistSource::Local,
            track_ids: vec![],
            created_at_ms: 100,
            updated_at_ms: 100,
        };
        db.create_playlist(&pl).unwrap();
        db.add_track_to_playlist("p1", "t1").unwrap();

        let playlists = db.list_playlists().unwrap();
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].track_ids, vec!["t1"]);

        db.record_play_event(&PlayEvent {
            id: "e1".into(),
            track_id: "t1".into(),
            artist: "Artist A".into(),
            started_at_ms: 5_000,
            listened_ms: 60_000,
            duration_ms: 180_000,
            completed: false,
            skipped: false,
        })
        .unwrap();
        let events = db.list_play_events(10).unwrap();
        assert_eq!(events.len(), 1);

        db.enqueue_download(&DownloadItem {
            id: "d1".into(),
            url: "https://music.youtube.com/watch?v=abc".into(),
            target_filename: "Artist A - Song A.opus".into(),
            status: DownloadStatus::Queued,
            attempts: 0,
            progress: 0.0,
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .unwrap();
    }

    #[test]
    fn playlist_rename_delete_and_track_removal() {
        let db = LibraryDb::open_in_memory().unwrap();
        db.upsert_track(&sample_track("t1", "Song A", "Artist A", "a.mp3"))
            .unwrap();
        db.upsert_track(&sample_track("t2", "Song B", "Artist B", "b.mp3"))
            .unwrap();
        db.create_playlist(&Playlist {
            id: "p1".into(),
            name: "Old".into(),
            description: None,
            source: PlaylistSource::Local,
            track_ids: vec![],
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .unwrap();
        db.add_track_to_playlist("p1", "t1").unwrap();
        db.add_track_to_playlist("p1", "t2").unwrap();

        db.rename_playlist("p1", "  New Name  ").unwrap();
        assert_eq!(db.list_playlists().unwrap()[0].name, "New Name");
        assert!(db.rename_playlist("p1", "   ").is_err());

        db.remove_track_from_playlist("p1", "t1").unwrap();
        assert_eq!(db.list_playlists().unwrap()[0].track_ids, vec!["t2"]);
        assert_eq!(db.list_tracks(0, 10).unwrap().len(), 2);

        db.delete_track("t2").unwrap();
        assert_eq!(db.list_tracks(0, 10).unwrap().len(), 1);
        assert!(db.list_playlists().unwrap()[0].track_ids.is_empty());
        assert!(db
            .search_tracks("Song", 10)
            .unwrap()
            .iter()
            .all(|t| t.id != "t2"));

        db.delete_playlist("p1").unwrap();
        assert!(db.list_playlists().unwrap().is_empty());
        assert_eq!(db.list_tracks(0, 10).unwrap().len(), 1);
    }

    #[test]
    fn incremental_scanner_indexes_supported_formats_and_skips_unchanged() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("Daft Punk - Voyager.flac"), b"fake-flac").unwrap();
        fs::write(root.join("Nujabes - Feather.opus"), b"fake-opus").unwrap();
        fs::write(root.join("notes.txt"), b"ignore me").unwrap();

        let db = LibraryDb::open_in_memory().unwrap();
        let first = scan_directory(&db, root).unwrap();
        assert_eq!(first.discovered, 2);
        assert_eq!(first.indexed, 2);
        assert_eq!(first.skipped, 0);

        let second = scan_directory(&db, root).unwrap();
        assert_eq!(second.discovered, 2);
        assert_eq!(second.indexed, 0);
        assert_eq!(second.skipped, 2);

        let found = db.search_tracks("Voy", 10).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].artist, "Daft Punk");
        assert_eq!(found[0].title, "Voyager");
        assert_eq!(found[0].file_path, "Daft Punk - Voyager.flac");
    }

    #[test]
    fn list_cached_lyrics_track_ids_tracks_populated_lyrics() {
        let db = LibraryDb::open_in_memory().unwrap();
        db.upsert_track(&sample_track("t1", "Song 1", "Artist 1", "s1.mp3"))
            .unwrap();
        db.upsert_track(&sample_track("t2", "Song 2", "Artist 2", "s2.mp3"))
            .unwrap();
        db.upsert_track(&sample_track("t3", "Song 3", "Artist 3", "s3.mp3"))
            .unwrap();

        db.upsert_track_lyrics("t1", Some("[00:01.00]Hello"), None, "lrclib", 100)
            .unwrap();
        db.upsert_track_lyrics("t2", None, None, "lrclib", 100)
            .unwrap();

        let ids = db.list_cached_lyrics_track_ids().unwrap();
        assert!(ids.contains("t1"));
        assert!(!ids.contains("t2"));
        assert!(!ids.contains("t3"));
    }

    #[test]
    fn clear_completed_downloads_preserves_failed_items_and_sanitizes_progress() {
        let db = LibraryDb::open_in_memory().unwrap();
        db.enqueue_download(&DownloadItem {
            id: "done-1".into(),
            url: "https://music.youtube.com/watch?v=done1".into(),
            target_filename: "done.m4a".into(),
            status: DownloadStatus::Completed,
            attempts: 1,
            progress: 1.0,
            created_at_ms: 1,
            updated_at_ms: 2,
        })
        .unwrap();
        db.enqueue_download(&DownloadItem {
            id: "fail-1".into(),
            url: "https://music.youtube.com/watch?v=fail1".into(),
            target_filename: "fail.m4a".into(),
            status: DownloadStatus::Failed {
                reason: "postprocess not \"completed\" cleanly".into(),
            },
            attempts: 1,
            progress: f32::NAN,
            created_at_ms: 3,
            updated_at_ms: 4,
        })
        .unwrap();

        db.clear_completed_downloads().unwrap();
        let remaining = db.list_download_queue().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "fail-1");
        assert!((remaining[0].progress - 0.0).abs() < f32::EPSILON);

        // Large limits must saturate safely instead of wrapping to SQLite LIMIT -1.
        assert!(db.list_tracks(0, usize::MAX).unwrap().is_empty());
        assert!(db.list_play_events(usize::MAX).unwrap().is_empty());
    }
}
