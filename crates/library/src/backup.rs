//! Portable `.musicbak` backup bundle export and restore (PRD §4.5, §6.4, §7.3).
//!
//! Security & portability invariants:
//! - Contains `library.db` and `config.json` (plus `manifest.json`) ONLY.
//! - **Never** includes audio files or credentials/tokens/cookies.
//! - On restore, validates the manifest and opens the restored database via
//!   [`LibraryDb::open`] so any pending schema migrations run safely.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rustune_core::AppConfig;
use serde::{Deserialize, Serialize};

use crate::db::LibraryDb;
use crate::error::LibraryError;

/// Current `.musicbak` bundle format version.
pub const MUSICBAK_FORMAT_VERSION: u32 = 1;
const MANIFEST_FILE: &str = "manifest.json";
const DB_FILE: &str = "library.db";
const CONFIG_FILE: &str = "config.json";

/// Metadata stored alongside a `.musicbak` backup bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format_version: u32,
    pub schema_version: u32,
    pub created_at_ms: i64,
    pub contains_credentials: bool,
    pub db_filename: String,
    pub config_filename: String,
}

/// Exports `db` and non-secret `config` into a portable `.musicbak` bundle directory.
///
/// Refuses to export in-memory databases because there is no backing SQLite file.
pub fn export_musicbak(
    db: &LibraryDb,
    bundle_dir: impl AsRef<Path>,
    config: &AppConfig,
) -> Result<BackupManifest, LibraryError> {
    let source_db = db.path().ok_or_else(|| {
        LibraryError::InvalidPath("cannot export backup from an in-memory database".to_string())
    })?;
    if !source_db.exists() {
        return Err(LibraryError::InvalidPath(format!(
            "source database does not exist: {}",
            source_db.display()
        )));
    }

    let bundle_dir = bundle_dir.as_ref();
    fs::create_dir_all(bundle_dir)?;

    let schema_version = db.schema_version()?;
    let created_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    // Flush WAL pages cleanly by copying the main file after checkpointing via a lock.
    {
        let conn = db.lock_conn()?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }

    let dest_db = bundle_dir.join(DB_FILE);
    fs::copy(source_db, &dest_db)?;

    let config_json = serde_json::to_string_pretty(config)?;
    fs::write(bundle_dir.join(CONFIG_FILE), config_json)?;

    let manifest = BackupManifest {
        format_version: MUSICBAK_FORMAT_VERSION,
        schema_version,
        created_at_ms,
        contains_credentials: false,
        db_filename: DB_FILE.to_string(),
        config_filename: CONFIG_FILE.to_string(),
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)?;
    fs::write(bundle_dir.join(MANIFEST_FILE), manifest_json)?;

    Ok(manifest)
}

/// Validates and restores a `.musicbak` bundle into `target_db_path`, returning the
/// restored [`AppConfig`] and [`BackupManifest`] after verifying migrations succeed.
pub fn import_musicbak(
    bundle_dir: impl AsRef<Path>,
    target_db_path: impl AsRef<Path>,
) -> Result<(BackupManifest, AppConfig, PathBuf), LibraryError> {
    let bundle_dir = bundle_dir.as_ref();
    let manifest_path = bundle_dir.join(MANIFEST_FILE);
    if !manifest_path.exists() {
        return Err(LibraryError::InvalidPath(format!(
            "missing backup manifest: {}",
            manifest_path.display()
        )));
    }

    let manifest_raw = fs::read_to_string(&manifest_path)?;
    let manifest: BackupManifest = serde_json::from_str(&manifest_raw)?;

    if manifest.format_version != MUSICBAK_FORMAT_VERSION {
        return Err(LibraryError::InvalidPath(format!(
            "unsupported .musicbak format version: {}",
            manifest.format_version
        )));
    }
    if manifest.contains_credentials {
        return Err(LibraryError::InvalidPath(
            "refusing to import backup marked as containing credentials".to_string(),
        ));
    }
    if manifest.db_filename.contains("..")
        || manifest.db_filename.contains('/')
        || manifest.db_filename.contains('\\')
    {
        return Err(LibraryError::InvalidPath(
            "invalid database filename in backup manifest".to_string(),
        ));
    }

    let src_db = bundle_dir.join(&manifest.db_filename);
    if !src_db.exists() {
        return Err(LibraryError::InvalidPath(format!(
            "backup database file missing: {}",
            src_db.display()
        )));
    }

    let target_db_path = target_db_path.as_ref().to_path_buf();
    if let Some(parent) = target_db_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::copy(&src_db, &target_db_path)?;

    // Opening via LibraryDb validates integrity and applies any pending migrations.
    let _restored = LibraryDb::open(&target_db_path)?;

    let config_path = bundle_dir.join(&manifest.config_filename);
    let config: AppConfig = if config_path.exists() {
        let raw = fs::read_to_string(&config_path)?;
        serde_json::from_str(&raw)?
    } else {
        AppConfig::default()
    };

    Ok((manifest, config, target_db_path))
}

#[cfg(test)]
mod tests {
    use rustune_core::{Playlist, PlaylistSource, Track};
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn exports_and_restores_musicbak_bundle_without_credentials() {
        let src_dir = tempdir().unwrap();
        let src_db_path = src_dir.path().join("library.db");
        let db = LibraryDb::open(&src_db_path).unwrap();

        let track = Track {
            id: "t-bak-1".to_string(),
            title: "Portable Track".to_string(),
            artist: "Rustune Artist".to_string(),
            artists: vec!["Rustune Artist".to_string()],
            album: Some("Backup Album".to_string()),
            genre: Some("Electronic".to_string()),
            file_path: "tracks/portable.flac".to_string(),
            duration_ms: 210_000,
            file_size_bytes: 1234,
            modified_at_ms: 100,
            format: "flac".to_string(),
            content_hash: None,
            added_at_ms: 100,
        };
        db.upsert_track(&track).unwrap();
        db.create_playlist(&Playlist {
            id: "pl-1".to_string(),
            name: "Roadtrip".to_string(),
            description: None,
            source: PlaylistSource::Local,
            track_ids: vec!["t-bak-1".to_string()],
            created_at_ms: 100,
            updated_at_ms: 100,
        })
        .unwrap();

        let bundle_dir = src_dir.path().join("export.musicbak");
        let cfg = AppConfig::default();
        let manifest = export_musicbak(&db, &bundle_dir, &cfg).unwrap();
        assert!(!manifest.contains_credentials);
        assert_eq!(manifest.schema_version, db.schema_version().unwrap());

        let dst_dir = tempdir().unwrap();
        let dst_db_path = dst_dir.path().join("restored.db");
        let (_m, restored_cfg, _) = import_musicbak(&bundle_dir, &dst_db_path).unwrap();
        assert!(restored_cfg.offline_strict);

        let restored_db = LibraryDb::open(&dst_db_path).unwrap();
        let tracks = restored_db.list_tracks(0, 10).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].genre.as_deref(), Some("Electronic"));
        let playlists = restored_db.list_playlists().unwrap();
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].name, "Roadtrip");
    }

    #[test]
    fn rejects_manifest_with_credentials_or_path_traversal() {
        let dir = tempdir().unwrap();
        let bundle = dir.path().join("bad.musicbak");
        fs::create_dir_all(&bundle).unwrap();
        let bad_manifest = BackupManifest {
            format_version: MUSICBAK_FORMAT_VERSION,
            schema_version: 2,
            created_at_ms: 0,
            contains_credentials: true,
            db_filename: "../escape.db".to_string(),
            config_filename: "config.json".to_string(),
        };
        fs::write(
            bundle.join(MANIFEST_FILE),
            serde_json::to_string(&bad_manifest).unwrap(),
        )
        .unwrap();

        let target = dir.path().join("out.db");
        assert!(import_musicbak(&bundle, &target).is_err());
    }
}
