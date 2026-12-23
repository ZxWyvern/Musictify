//! Portable `.musicbak` backup bundle export and restore (PRD §4.5, §6.4, §7.3).
//!
//! Security & portability invariants:
//! - Contains `library.db` and `config.json` (plus `manifest.json`) ONLY.
//! - **Never** includes audio files or credentials/tokens/cookies.
//! - On restore, validates the manifest and opens the restored database via
//!   [`LibraryDb::open`] so any pending schema migrations run safely.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rustune_core::AppConfig;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::{append_path_suffix, LibraryDb};
use crate::error::LibraryError;

/// Current `.musicbak` bundle format version.
pub const MUSICBAK_FORMAT_VERSION: u32 = 1;
const MANIFEST_FILE: &str = "manifest.json";
const DB_FILE: &str = "library.db";
const CONFIG_FILE: &str = "config.json";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
const SQLITE_MAGIC_HEADER: &[u8; 16] = b"SQLite format 3\0";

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
    reject_if_symlink(bundle_dir)?;
    fs::create_dir_all(bundle_dir)?;

    let schema_version = db.schema_version()?;
    let created_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0);

    // Snapshot via VACUUM INTO so all WAL transactions are flushed consistently.
    let dest_db = bundle_dir.join(DB_FILE);
    reject_if_symlink(&dest_db)?;
    if dest_db.exists() {
        fs::remove_file(&dest_db)?;
    }
    let dest_db_str = dest_db.to_str().ok_or_else(|| {
        LibraryError::InvalidPath(format!(
            "non-UTF8 backup destination path is unsupported: {}",
            dest_db.display()
        ))
    })?;
    {
        let conn = db.lock_conn()?;
        if let Err(err) = conn.execute("VACUUM INTO ?1", rusqlite::params![dest_db_str]) {
            let _ = fs::remove_file(&dest_db);
            return Err(LibraryError::Sqlite(err));
        }
    }

    let dest_config = bundle_dir.join(CONFIG_FILE);
    reject_if_symlink(&dest_config)?;
    let config_json = serde_json::to_string_pretty(config)?;
    write_atomically(bundle_dir, &dest_config, config_json.as_bytes())?;

    let manifest = BackupManifest {
        format_version: MUSICBAK_FORMAT_VERSION,
        schema_version,
        created_at_ms,
        contains_credentials: false,
        db_filename: DB_FILE.to_string(),
        config_filename: CONFIG_FILE.to_string(),
    };
    let dest_manifest = bundle_dir.join(MANIFEST_FILE);
    reject_if_symlink(&dest_manifest)?;
    let manifest_json = serde_json::to_string_pretty(&manifest)?;
    write_atomically(bundle_dir, &dest_manifest, manifest_json.as_bytes())?;

    Ok(manifest)
}

/// Validates and restores a `.musicbak` bundle into `target_db_path`, returning the
/// restored [`AppConfig`] and [`BackupManifest`] after verifying migrations succeed.
pub fn import_musicbak(
    bundle_dir: impl AsRef<Path>,
    target_db_path: impl AsRef<Path>,
) -> Result<(BackupManifest, AppConfig, PathBuf), LibraryError> {
    let bundle_dir = bundle_dir.as_ref();
    reject_if_symlink(bundle_dir)?;
    let manifest_path = bundle_dir.join(MANIFEST_FILE);
    reject_if_symlink(&manifest_path)?;
    if !manifest_path.is_file() {
        return Err(LibraryError::InvalidPath(format!(
            "missing backup manifest: {}",
            manifest_path.display()
        )));
    }

    let manifest_raw = read_to_string_limited(&manifest_path, MAX_MANIFEST_BYTES)?;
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

    let canonical_bundle = fs::canonicalize(bundle_dir)?;
    let src_db = resolve_safe_bundle_file(&canonical_bundle, &manifest.db_filename, DB_FILE)?;
    let config_path =
        resolve_safe_bundle_file(&canonical_bundle, &manifest.config_filename, CONFIG_FILE)?;

    validate_sqlite_backup_file(&src_db)?;

    let target_db_path = target_db_path.as_ref().to_path_buf();
    reject_if_symlink(&target_db_path)?;
    if target_db_path.is_dir() {
        return Err(LibraryError::InvalidPath(format!(
            "target database path is a directory: {}",
            target_db_path.display()
        )));
    }
    let target_parent = target_db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(target_parent)?;

    let staging_db = target_parent.join(format!(".rustune-restore-{}.tmp", Uuid::new_v4()));
    let _cleanup = StagingCleanup {
        path: staging_db.clone(),
    };
    copy_into_exclusive_temp(&src_db, &staging_db)?;

    // Validate integrity and run any pending migrations on the staging DB before
    // touching the live destination database.
    {
        let validation = LibraryDb::open(&staging_db)?;
        if validation.schema_version()? == 0 {
            return Err(LibraryError::InvalidPath(
                "backup database has schema_version 0 (empty or uninitialized)".to_string(),
            ));
        }
        let conn = validation.lock_conn()?;
        let integrity: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Err(LibraryError::InvalidPath(format!(
                "backup database failed integrity check: {integrity}"
            )));
        }
    }
    remove_wal_sidecars(&staging_db);

    let config: AppConfig = if config_path.exists() {
        let raw = read_to_string_limited(&config_path, MAX_CONFIG_BYTES)?;
        serde_json::from_str(&raw)?
    } else {
        AppConfig::default()
    };

    remove_wal_sidecars(&target_db_path);
    fs::rename(&staging_db, &target_db_path)?;

    Ok((manifest, config, target_db_path))
}

struct StagingCleanup {
    path: PathBuf,
}

impl Drop for StagingCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        remove_wal_sidecars(&self.path);
        for version in 1..=16u32 {
            let _ = fs::remove_file(append_path_suffix(&self.path, &format!(".bak.{version}")));
        }
    }
}

fn remove_wal_sidecars(db_path: &Path) {
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(append_path_suffix(db_path, suffix));
    }
}

fn reject_if_symlink(path: &Path) -> Result<(), LibraryError> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(LibraryError::InvalidPath(format!(
                "refusing symlink path: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn read_to_string_limited(path: &Path, max_bytes: u64) -> Result<String, LibraryError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(LibraryError::InvalidPath(format!(
            "expected regular file: {}",
            path.display()
        )));
    }
    if meta.len() > max_bytes {
        return Err(LibraryError::InvalidPath(format!(
            "file exceeds maximum size ({} > {max_bytes} bytes): {}",
            meta.len(),
            path.display()
        )));
    }
    let file = fs::File::open(path)?;
    let mut out = String::new();
    file.take(max_bytes + 1).read_to_string(&mut out)?;
    if out.len() as u64 > max_bytes {
        return Err(LibraryError::InvalidPath(format!(
            "file exceeds maximum size ({max_bytes} bytes): {}",
            path.display()
        )));
    }
    Ok(out)
}

fn validate_sqlite_backup_file(path: &Path) -> Result<(), LibraryError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(LibraryError::InvalidPath(format!(
            "backup database is not a regular file: {}",
            path.display()
        )));
    }
    if meta.len() < SQLITE_MAGIC_HEADER.len() as u64 {
        return Err(LibraryError::InvalidPath(format!(
            "backup database is empty or truncated: {}",
            path.display()
        )));
    }
    let mut file = fs::File::open(path)?;
    let mut header = [0u8; 16];
    file.read_exact(&mut header)?;
    if &header != SQLITE_MAGIC_HEADER {
        return Err(LibraryError::InvalidPath(format!(
            "backup database is not a valid SQLite 3 file: {}",
            path.display()
        )));
    }
    Ok(())
}

fn copy_into_exclusive_temp(src: &Path, dst: &Path) -> Result<(), LibraryError> {
    let mut src_file = fs::File::open(src)?;
    let mut dst_file = OpenOptions::new().write(true).create_new(true).open(dst)?;
    io::copy(&mut src_file, &mut dst_file)?;
    dst_file.sync_all()?;
    Ok(())
}

fn write_atomically(dir: &Path, dest: &Path, bytes: &[u8]) -> Result<(), LibraryError> {
    let tmp = dir.join(format!(".rustune-export-{}.tmp", Uuid::new_v4()));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(LibraryError::Io(err));
    }
    drop(file);
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(LibraryError::Io(err));
    }
    Ok(())
}

fn resolve_safe_bundle_file(
    canonical_bundle: &Path,
    manifest_name: &str,
    expected_name: &str,
) -> Result<PathBuf, LibraryError> {
    if manifest_name != expected_name
        || manifest_name.contains("..")
        || manifest_name.contains('/')
        || manifest_name.contains('\\')
    {
        return Err(LibraryError::InvalidPath(format!(
            "invalid filename '{manifest_name}' in backup manifest (expected '{expected_name}')"
        )));
    }

    let candidate = canonical_bundle.join(manifest_name);
    if let Ok(meta) = fs::symlink_metadata(&candidate) {
        if meta.file_type().is_symlink() {
            return Err(LibraryError::InvalidPath(format!(
                "refusing symlink in backup bundle: {}",
                candidate.display()
            )));
        }
        let canonical_file = fs::canonicalize(&candidate)?;
        if !canonical_file.starts_with(canonical_bundle) {
            return Err(LibraryError::InvalidPath(format!(
                "backup file escapes bundle directory: {}",
                candidate.display()
            )));
        }
    }
    Ok(candidate)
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

        // Reject config_filename path traversal too and keep existing target intact.
        fs::write(&target, b"existing-valid-db").unwrap();
        let config_traversal = BackupManifest {
            format_version: MUSICBAK_FORMAT_VERSION,
            schema_version: 4,
            created_at_ms: 0,
            contains_credentials: false,
            db_filename: DB_FILE.to_string(),
            config_filename: "../secrets.json".to_string(),
        };
        fs::write(bundle.join(DB_FILE), b"corrupt-db").unwrap();
        fs::write(
            bundle.join(MANIFEST_FILE),
            serde_json::to_string(&config_traversal).unwrap(),
        )
        .unwrap();
        assert!(import_musicbak(&bundle, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"existing-valid-db");
    }

    #[test]
    fn rejects_empty_or_corrupt_backup_db_without_clobbering_target() {
        let dir = tempdir().unwrap();
        let bundle = dir.path().join("empty.musicbak");
        fs::create_dir_all(&bundle).unwrap();
        let manifest = BackupManifest {
            format_version: MUSICBAK_FORMAT_VERSION,
            schema_version: 4,
            created_at_ms: 0,
            contains_credentials: false,
            db_filename: DB_FILE.to_string(),
            config_filename: CONFIG_FILE.to_string(),
        };
        fs::write(
            bundle.join(MANIFEST_FILE),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();
        fs::write(bundle.join(DB_FILE), b"").unwrap();

        let target = dir.path().join("live.db");
        fs::write(&target, b"keep-live-db").unwrap();
        assert!(import_musicbak(&bundle, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep-live-db");

        fs::write(bundle.join(DB_FILE), b"corrupt-non-sqlite-bytes").unwrap();
        assert!(import_musicbak(&bundle, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep-live-db");
    }
}
