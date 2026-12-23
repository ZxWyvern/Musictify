//! Persistent OS user data paths and automatic legacy migration.
//!
//! Previously, `rustune-gui` stored `rustune_library.db`, `rustune_settings.json`,
//! `rustune_theme.json`, `downloads/`, and `rustune_bin/` in the current working
//! directory. Extracting a new portable release into a fresh folder left user
//! data behind in the previous version's folder.
//!
//! [`AppPaths::resolve_and_migrate`] anchors all persistent data in the OS user
//! data directory (`%APPDATA%\Rustune` on Windows, `$XDG_DATA_HOME/rustune` on
//! Linux, `~/Library/Application Support/Rustune` on macOS) and automatically
//! migrates any legacy data found in the working directory, executable folder,
//! or sibling `rustune-*` portable folders.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use rustune_library::LibraryDb;

use crate::net::is_symlink_or_reparse;
use crate::settings::{self, DEFAULT_DOWNLOAD_DIR, DEFAULT_SETTINGS_FILE};

/// Default theme hot-reload filename.
const DEFAULT_THEME_FILE: &str = "rustune_theme.json";
/// Default local sidecar binary folder.
const LOCAL_BIN_DIR: &str = "rustune_bin";

/// Default SQLite database filename.
pub const DEFAULT_DB_FILE: &str = "rustune_library.db";

/// Resolved persistent directories and file paths for `rustune-gui`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub settings_path: PathBuf,
    pub theme_path: PathBuf,
    pub downloads_dir: PathBuf,
    pub bin_dir: PathBuf,
}

impl AppPaths {
    /// Builds an [`AppPaths`] rooted at `data_dir`.
    pub fn from_data_dir(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        Self {
            db_path: data_dir.join(DEFAULT_DB_FILE),
            settings_path: data_dir.join(DEFAULT_SETTINGS_FILE),
            theme_path: data_dir.join(DEFAULT_THEME_FILE),
            downloads_dir: data_dir.join(DEFAULT_DOWNLOAD_DIR),
            bin_dir: data_dir.join(LOCAL_BIN_DIR),
            data_dir,
        }
    }

    /// Resolves the persistent user data directory, creates required folders,
    /// and migrates legacy data from older portable installs on first run.
    pub fn resolve_and_migrate() -> Self {
        let paths = Self::from_data_dir(default_data_dir());
        let _ = fs::create_dir_all(&paths.data_dir);
        let _ = fs::create_dir_all(&paths.downloads_dir);
        let _ = fs::create_dir_all(&paths.bin_dir);

        let candidates = legacy_candidate_dirs(&paths.data_dir);
        migrate_from_candidates(&paths, &candidates);
        paths
    }
}

/// Returns the platform-appropriate persistent Rustune data directory.
pub fn default_data_dir() -> PathBuf {
    if let Some(override_dir) = env::var_os("RUSTUNE_DATA_DIR") {
        let p = PathBuf::from(override_dir);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = env::var_os("APPDATA") {
            if !appdata.is_empty() {
                return PathBuf::from(appdata).join("Rustune");
            }
        }
        if let Some(local_appdata) = env::var_os("LOCALAPPDATA") {
            if !local_appdata.is_empty() {
                return PathBuf::from(local_appdata).join("Rustune");
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("Rustune");
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = env::var_os("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("rustune");
            }
        }
        if let Some(home) = env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("rustune");
            }
        }
    }

    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Returns candidate legacy directories (working dir, exe dir, and sibling
/// `rustune-*` portable folders sorted newest-modified first).
pub fn legacy_candidate_dirs(data_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if p != data_dir && !dirs.contains(&p) {
            dirs.push(p);
        }
    };

    if let Ok(cwd) = env::current_dir() {
        push_unique(cwd);
    }

    if let Ok(exe) = env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            push_unique(exe_dir.to_path_buf());
            if let Some(parent) = exe_dir.parent() {
                let mut siblings: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(parent)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter_map(|entry| {
                        let path = entry.path();
                        if !path.is_dir() || is_symlink_or_reparse(&path) || path == exe_dir {
                            return None;
                        }
                        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
                        if !name.starts_with("rustune") {
                            return None;
                        }
                        let mtime = entry
                            .metadata()
                            .ok()
                            .and_then(|m| m.modified().ok())
                            .unwrap_or(std::time::UNIX_EPOCH);
                        Some((mtime, path))
                    })
                    .collect();
                siblings.sort_by_key(|a| std::cmp::Reverse(a.0));
                for (_, sibling) in siblings {
                    push_unique(sibling);
                }
            }
        }
    }

    dirs
}

/// Migrates legacy files from the first matching candidate directory into `paths`.
/// Never overwrites existing files in `paths` and never deletes source files.
pub fn migrate_from_candidates(paths: &AppPaths, candidates: &[PathBuf]) {
    for src_dir in candidates {
        let legacy_db = src_dir.join(DEFAULT_DB_FILE);
        let legacy_settings = src_dir.join(DEFAULT_SETTINGS_FILE);
        let legacy_downloads = src_dir.join(DEFAULT_DOWNLOAD_DIR);
        let has_any_legacy =
            legacy_db.is_file() || legacy_settings.is_file() || legacy_downloads.is_dir();
        if !has_any_legacy {
            continue;
        }

        let db_needs_migration = !paths.db_path.exists()
            || LibraryDb::open(&paths.db_path)
                .map(|db| !db.has_any_tracks_or_history().unwrap_or(true))
                .unwrap_or(false);

        if db_needs_migration && legacy_db.is_file() {
            if let Err(err) = fs::copy(&legacy_db, &paths.db_path) {
                tracing::warn!(error = %err, "could not migrate legacy library database");
            } else {
                for suffix in ["-wal", "-shm"] {
                    let wal_src = src_dir.join(format!("{DEFAULT_DB_FILE}{suffix}"));
                    if wal_src.is_file() {
                        let wal_dst = paths.data_dir.join(format!("{DEFAULT_DB_FILE}{suffix}"));
                        let _ = fs::copy(&wal_src, &wal_dst);
                    }
                }
            }
        }

        if !paths.settings_path.exists() && legacy_settings.is_file() {
            let mut loaded = settings::load(&legacy_settings);
            if loaded.download_dir == DEFAULT_DOWNLOAD_DIR {
                loaded.download_dir = paths.downloads_dir.to_string_lossy().into_owned();
            }
            if let Err(err) = settings::save(&paths.settings_path, &loaded) {
                tracing::warn!(error = %err, "could not migrate legacy settings");
            }
        }

        let legacy_theme = src_dir.join(DEFAULT_THEME_FILE);
        if !paths.theme_path.exists() && legacy_theme.is_file() {
            let _ = fs::copy(&legacy_theme, &paths.theme_path);
        }

        let legacy_bin = src_dir.join(LOCAL_BIN_DIR);
        if legacy_bin.is_dir() {
            copy_dir_missing(&legacy_bin, &paths.bin_dir);
        }

        if legacy_downloads.is_dir() {
            copy_dir_missing(&legacy_downloads, &paths.downloads_dir);
        }

        // Stop after migrating from the primary matching legacy install.
        break;
    }
}

fn copy_dir_missing(src: &Path, dst: &Path) {
    const MAX_MIGRATION_DEPTH: usize = 16;
    copy_dir_missing_bounded(src, dst, 0, MAX_MIGRATION_DEPTH);
}

fn copy_dir_missing_bounded(src: &Path, dst: &Path, depth: usize, max_depth: usize) {
    if depth > max_depth || is_symlink_or_reparse(src) || is_symlink_or_reparse(dst) {
        return;
    }
    let Ok(entries) = fs::read_dir(src) else {
        return;
    };
    let _ = fs::create_dir_all(dst);
    for entry in entries.flatten() {
        let src_path = entry.path();
        if is_symlink_or_reparse(&src_path) {
            continue;
        }
        let dst_path = dst.join(entry.file_name());
        if is_symlink_or_reparse(&dst_path) {
            continue;
        }
        if src_path.is_dir() {
            copy_dir_missing_bounded(&src_path, &dst_path, depth + 1, max_depth);
        } else if src_path.is_file() && !dst_path.exists() {
            let _ = fs::copy(&src_path, &dst_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn migrates_legacy_db_settings_and_downloads_without_overwriting() {
        let root = tempdir().expect("tempdir");
        let legacy_dir = root.path().join("rustune-v0.1.2-windows-x64-portable");
        let data_dir = root.path().join("AppData").join("Rustune");

        fs::create_dir_all(legacy_dir.join("downloads")).expect("create legacy downloads");
        fs::create_dir_all(legacy_dir.join("rustune_bin")).expect("create legacy bin");
        fs::write(legacy_dir.join(DEFAULT_DB_FILE), b"sqlite-legacy").expect("write legacy db");
        fs::write(
            legacy_dir.join(DEFAULT_SETTINGS_FILE),
            r#"{"library_roots":["D:/Music"],"download_dir":"downloads","offline_strict":false,"consent_accepted":true}"#,
        )
        .expect("write legacy settings");
        fs::write(legacy_dir.join("downloads").join("song1.m4a"), b"audio1")
            .expect("write legacy song");
        fs::write(legacy_dir.join("rustune_bin").join("yt-dlp.exe"), b"bin")
            .expect("write legacy bin");

        let paths = AppPaths::from_data_dir(&data_dir);
        fs::create_dir_all(&paths.data_dir).expect("create data_dir");

        migrate_from_candidates(&paths, std::slice::from_ref(&legacy_dir));

        assert_eq!(
            fs::read(&paths.db_path).expect("read migrated db"),
            b"sqlite-legacy"
        );
        assert_eq!(
            fs::read(paths.downloads_dir.join("song1.m4a")).expect("read migrated song"),
            b"audio1"
        );
        assert_eq!(
            fs::read(paths.bin_dir.join("yt-dlp.exe")).expect("read migrated bin"),
            b"bin"
        );

        let migrated_settings = settings::load(&paths.settings_path);
        assert!(!migrated_settings.offline_strict);
        assert!(migrated_settings.consent_accepted);
        assert_eq!(
            migrated_settings.download_dir,
            paths.downloads_dir.to_string_lossy()
        );

        // Subsequent migration must not overwrite newer data_dir DB.
        fs::write(&paths.db_path, b"sqlite-newer").expect("update db");
        migrate_from_candidates(&paths, &[legacy_dir]);
        assert_eq!(
            fs::read(&paths.db_path).expect("read preserved db"),
            b"sqlite-newer"
        );
    }
}
