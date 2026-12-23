//! Persistent GUI preferences for `rustune-gui`.
//!
//! Settings live in a small JSON file next to the library database. Invalid or
//! missing files fall back to safe defaults (Offline Strict enabled, consent
//! not accepted) so a corrupt file can never silently open network access.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::net::is_symlink_or_reparse;

/// Maximum settings file size accepted when loading `rustune_settings.json`.
const MAX_SETTINGS_FILE_BYTES: u64 = 1024 * 1024;

/// Default settings file created by the GUI.
pub const DEFAULT_SETTINGS_FILE: &str = "rustune_settings.json";

/// Default local directory where imported YouTube audio files are saved.
pub const DEFAULT_DOWNLOAD_DIR: &str = "downloads";

/// Serializable user preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// Folders scanned into the library, stored as absolute paths when possible.
    pub library_roots: Vec<String>,
    /// Folder where imported audio is saved.
    pub download_dir: String,
    /// Blocks all outbound network actions when enabled.
    pub offline_strict: bool,
    /// Whether the personal archiving notice was accepted.
    pub consent_accepted: bool,
    /// Whether the first-run install wizard has been completed or skipped.
    pub setup_completed: bool,
    /// Preferred user-scoped installation directory.
    pub install_dir: String,
    /// Enables ReplayGain loudness normalization when track tags are available.
    #[serde(default)]
    pub replay_gain_enabled: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            library_roots: Vec::new(),
            download_dir: DEFAULT_DOWNLOAD_DIR.to_string(),
            offline_strict: true,
            consent_accepted: false,
            setup_completed: false,
            install_dir: String::new(),
            replay_gain_enabled: false,
        }
    }
}

/// Loads settings from `path`, falling back to safe defaults on any read or
/// parse error. Missing files are not treated as an error.
pub fn load(path: &Path) -> AppSettings {
    if is_symlink_or_reparse(path) {
        tracing::warn!(path = %path.display(), "refusing symlink settings file; using defaults");
        return AppSettings::default();
    }
    match fs::metadata(path) {
        Ok(meta) if meta.len() > MAX_SETTINGS_FILE_BYTES => {
            tracing::warn!(path = %path.display(), "settings file exceeds size cap; using defaults");
            return AppSettings::default();
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return AppSettings::default(),
        _ => {}
    }

    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return AppSettings::default(),
        Err(err) => {
            tracing::warn!(error = %err, path = %path.display(), "could not read settings; using defaults");
            return AppSettings::default();
        }
    };

    let mut settings: AppSettings = match serde_json::from_str(&raw) {
        Ok(settings) => settings,
        Err(err) => {
            tracing::warn!(error = %err, path = %path.display(), "invalid settings JSON; using defaults");
            return AppSettings::default();
        }
    };

    settings.library_roots = settings
        .library_roots
        .into_iter()
        .map(|root| root.trim().to_string())
        .filter(|root| !root.is_empty())
        .collect();
    if settings.download_dir.trim().is_empty() {
        settings.download_dir = DEFAULT_DOWNLOAD_DIR.to_string();
    } else {
        settings.download_dir = settings.download_dir.trim().to_string();
    }
    settings
}

/// Persists settings as pretty-printed JSON using atomic temp-file replacement.
///
/// # Errors
/// Returns an error if `path` is a symlink/reparse point, serialization fails,
/// or writing/renaming the settings file fails.
pub fn save(path: &Path, settings: &AppSettings) -> Result<(), String> {
    if is_symlink_or_reparse(path) {
        return Err(format!(
            "refusing to overwrite symlink settings file {}",
            path.display()
        ));
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|err| format!("could not serialize settings: {err}"))?;
    let tmp_path = path.with_extension(format!("json.tmp.{}", std::process::id()));
    if is_symlink_or_reparse(&tmp_path) {
        let _ = fs::remove_file(&tmp_path);
    }
    fs::write(&tmp_path, json)
        .map_err(|err| format!("could not write {}: {err}", tmp_path.display()))?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("could not replace {}: {err}", path.display()));
    }
    Ok(())
}

/// Converts a possibly relative root into an absolute path without requiring
/// the directory to exist yet.
pub fn normalize_root(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    match env::current_dir() {
        Ok(cwd) => cwd.join(path),
        Err(_) => path.to_path_buf(),
    }
}

/// Builds the ordered, de-duplicated list of folders searched when resolving
/// relative track paths stored in the library database.
pub fn collect_roots(settings: &AppSettings) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut push = |path: PathBuf| {
        if !path.as_os_str().is_empty() && !roots.contains(&path) {
            roots.push(path);
        }
    };

    for root in &settings.library_roots {
        push(normalize_root(Path::new(root)));
    }
    push(normalize_root(Path::new(&settings.download_dir)));
    push(normalize_root(Path::new(DEFAULT_DOWNLOAD_DIR)));
    if let Ok(cwd) = env::current_dir() {
        push(cwd);
    }
    roots
}

/// Resolves a track's stored `file_path` (usually relative to a scanned root)
/// to an existing file on disk.
pub fn resolve_track_path(file_path: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let trimmed = file_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw = PathBuf::from(trimmed);
    if raw.is_absolute() {
        if raw.is_file() {
            return Some(raw);
        }
        if let Some(file_name) = raw.file_name() {
            for root in roots {
                let candidate = root.join(file_name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        return None;
    }
    for root in roots {
        let candidate = root.join(&raw);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    raw.is_file().then_some(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn defaults_enable_offline_strict_and_require_consent() {
        let defaults = AppSettings::default();
        assert!(defaults.offline_strict);
        assert!(!defaults.consent_accepted);
        assert_eq!(defaults.download_dir, DEFAULT_DOWNLOAD_DIR);
        assert!(defaults.library_roots.is_empty());
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(DEFAULT_SETTINGS_FILE);
        let settings = AppSettings {
            library_roots: vec!["C:/Music".to_string()],
            download_dir: "C:/Music/Imports".to_string(),
            offline_strict: false,
            consent_accepted: true,
            setup_completed: true,
            install_dir: "C:/Users/Test/AppData/Local/Programs/Rustune".to_string(),
            replay_gain_enabled: true,
        };
        save(&path, &settings).expect("save settings");
        assert_eq!(load(&path), settings);
    }

    #[test]
    fn legacy_json_without_replay_gain_defaults_to_disabled() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(DEFAULT_SETTINGS_FILE);
        fs::write(
            &path,
            r#"{"library_roots":["D:/Music"],"download_dir":"downloads","offline_strict":false,"consent_accepted":true}"#,
        )
        .expect("write legacy settings");
        let loaded = load(&path);
        assert!(!loaded.replay_gain_enabled);
        assert!(loaded.consent_accepted);
    }

    #[test]
    fn invalid_json_falls_back_to_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(DEFAULT_SETTINGS_FILE);
        let mut file = fs::File::create(&path).expect("create settings");
        file.write_all(b"{ not valid json")
            .expect("write invalid json");
        let loaded = load(&path);
        assert!(loaded.offline_strict);
        assert!(!loaded.consent_accepted);
    }

    #[test]
    fn missing_settings_file_uses_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let loaded = load(&dir.path().join("missing.json"));
        assert_eq!(loaded, AppSettings::default());
    }

    #[test]
    fn resolve_track_path_searches_known_roots() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("music");
        fs::create_dir_all(root.join("album")).expect("create folder");
        let song = root.join("album").join("song.m4a");
        fs::write(&song, b"test").expect("write song");

        let roots = vec![dir.path().join("other"), root];
        let resolved = resolve_track_path("album/song.m4a", &roots);
        assert_eq!(resolved.as_deref(), Some(song.as_path()));
        assert!(resolve_track_path("album/missing.m4a", &roots).is_none());

        let absolute = song.to_string_lossy().into_owned();
        assert_eq!(
            resolve_track_path(&absolute, &[]).as_deref(),
            Some(song.as_path())
        );

        let moved_abs = dir
            .path()
            .join("old-version")
            .join("rustune-v0.1.1")
            .join("downloads")
            .join("song.m4a");
        let moved_abs_str = moved_abs.to_string_lossy();
        assert_eq!(
            resolve_track_path(
                &moved_abs_str,
                std::slice::from_ref(&roots[1].join("album"))
            )
            .as_deref(),
            Some(song.as_path())
        );
    }
}
