//! Safe background YouTube track/playlist importer and verified `yt-dlp`
//! sidecar installer/updater for `rustune-gui`.
//!
//! - Invokes `curl` and `yt-dlp` directly via argv (never through a shell).
//! - Downloads only from official `yt-dlp` GitHub Releases over HTTPS after
//!   explicit user consent and when Offline Strict mode is off.
//! - Verifies every downloaded binary against `SHA2-256SUMS` via
//!   [`SidecarManager`] with atomic replacement and `.bak` rollback.
//! - Saves imported audio files by video ID (`%(id)s.%(ext)s`) inside the
//!   chosen local folder per `CONTEXT.md` §3.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rustune_downloader::{
    parse_sha256_sum_for_asset, platform_asset_name, validate_youtube_url, SidecarManager,
};

/// Default local directory where imported YouTube audio files are saved.
pub const DEFAULT_DOWNLOAD_DIR: &str = "downloads";

/// Local sidecar directory checked before `PATH`.
pub const LOCAL_BIN_DIR: &str = "rustune_bin";

/// Result of running a `yt-dlp` import job.
#[derive(Debug, Clone)]
pub struct ImportReport {
    pub output_dir: PathBuf,
    pub playlist_name: Option<String>,
    pub is_playlist: bool,
    pub output_tail: String,
}

/// Result of installing or updating the verified `yt-dlp` sidecar.
#[derive(Debug, Clone)]
pub struct SidecarReport {
    pub binary_path: PathBuf,
    pub version: Option<String>,
    pub was_update: bool,
}

/// Returns `true` when the URL targets a YouTube playlist (`list=...`).
pub fn is_playlist_url(raw_url: &str) -> bool {
    validate_youtube_url(raw_url)
        .map(|u| {
            u.query_pairs().any(|(k, v)| k == "list" && !v.is_empty())
                || u.path().contains("/playlist")
        })
        .unwrap_or(false)
}

/// Locates a user-installed or auto-downloaded `yt-dlp` executable without a shell.
pub fn find_yt_dlp() -> Option<PathBuf> {
    let exe_name = platform_asset_name();

    let local_candidate = Path::new(LOCAL_BIN_DIR).join(exe_name);
    if local_candidate.is_file() {
        return Some(local_candidate);
    }

    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Reads the installed `yt-dlp` version string (`yt-dlp --version`).
pub fn get_yt_dlp_version(binary: &Path) -> Option<String> {
    let output = Command::new(binary).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if ver.is_empty() {
        None
    } else {
        Some(ver)
    }
}

/// Fetches a URL's raw bytes using the OS `curl` executable via argv (no shell).
fn fetch_https_bytes(url: &str) -> Result<Vec<u8>, String> {
    let curl_bin = if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    };
    let output = Command::new(curl_bin)
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--max-time",
            "120",
            "--",
            url,
        ])
        .output()
        .map_err(|e| format!("Could not run {curl_bin}: {e}"))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let msg = err.lines().last().unwrap_or("download failed").trim();
        return Err(format!("HTTPS fetch failed: {msg}"));
    }
    Ok(output.stdout)
}

/// Downloads, verifies against `SHA2-256SUMS`, and installs (or updates)
/// `yt-dlp` inside [`LOCAL_BIN_DIR`] using [`SidecarManager`].
pub fn install_or_update_yt_dlp(
    offline_strict: bool,
    consent_accepted: bool,
) -> Result<SidecarReport, String> {
    let manager = SidecarManager::new(LOCAL_BIN_DIR, offline_strict, consent_accepted);
    let was_update = manager.binary_path().is_file();

    let sums_url = manager
        .checksums_url()
        .map_err(|e| format!("Sidecar update blocked: {e}"))?;
    let bin_url = manager
        .download_url()
        .map_err(|e| format!("Sidecar download blocked: {e}"))?;

    let sums_bytes = fetch_https_bytes(&sums_url)?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|_| "Official SHA2-256SUMS was not valid UTF-8.".to_string())?;
    let asset = platform_asset_name();
    let expected_sha256 = parse_sha256_sum_for_asset(&sums_text, asset)
        .map_err(|e| format!("Could not read checksum for {asset}: {e}"))?;

    let binary_bytes = fetch_https_bytes(&bin_url)?;
    let installed_path = manager
        .install_verified_binary(&binary_bytes, &expected_sha256)
        .map_err(|e| format!("Verification or install failed: {e}"))?;

    let version = get_yt_dlp_version(&installed_path);

    Ok(SidecarReport {
        binary_path: installed_path,
        version,
        was_update,
    })
}

/// Builds the safe argv list for `yt-dlp` (always includes `--` before URL).
///
/// Prefers `m4a` (AAC-LC) so `symphonia` decodes audio natively with zero
/// `ffmpeg` dependency, and writes `.info.json` sidecar files so real titles,
/// artists, albums, and durations are stored in SQLite without needing `ffmpeg`.
pub fn build_import_args(validated_url: &str, output_dir: &Path, playlist: bool) -> Vec<String> {
    let output_template = output_dir
        .join("%(id)s.%(ext)s")
        .to_string_lossy()
        .into_owned();

    vec![
        if playlist {
            "--yes-playlist".to_string()
        } else {
            "--no-playlist".to_string()
        },
        "--no-warnings".to_string(),
        "--ignore-errors".to_string(),
        "--write-info-json".to_string(),
        "-f".to_string(),
        "bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]/bestaudio".to_string(),
        "--output".to_string(),
        output_template,
        "--".to_string(),
        validated_url.to_string(),
    ]
}

/// Extracted track metadata from a `yt-dlp` `.info.json` sidecar file.
#[derive(Debug, Clone, Default)]
pub struct SidecarTrackMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
}

/// Reads metadata from `<audio_stem>.info.json` if present, then removes the
/// temporary `.info.json` file so the downloads folder stays clean.
pub fn take_info_json_for_audio(audio_path: &Path) -> Option<SidecarTrackMeta> {
    let stem = audio_path.file_stem()?;
    let info_path = audio_path
        .parent()?
        .join(format!("{}.info.json", stem.to_string_lossy()));
    let raw = fs::read_to_string(&info_path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let _ = fs::remove_file(&info_path);

    let title = v
        .get("track")
        .or_else(|| v.get("title"))
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let artist_raw = v
        .get("artist")
        .or_else(|| v.get("creator"))
        .or_else(|| v.get("uploader"))
        .or_else(|| v.get("channel"))
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.strip_suffix(" - Topic").unwrap_or(s).trim().to_string());

    let album = v
        .get("album")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let duration_ms = v
        .get("duration")
        .and_then(|x| x.as_f64())
        .filter(|d| d.is_finite() && *d >= 0.0)
        .map(|d| (d * 1000.0) as u64);

    Some(SidecarTrackMeta {
        title,
        artist: artist_raw,
        album,
        duration_ms,
    })
}

/// Runs `yt-dlp` synchronously on a background worker thread.
pub fn run_import(
    binary: PathBuf,
    raw_url: String,
    output_dir: PathBuf,
    playlist_name: Option<String>,
) -> Result<ImportReport, String> {
    let validated =
        validate_youtube_url(raw_url.trim()).map_err(|e| format!("Invalid YouTube URL: {e}"))?;
    let is_playlist = is_playlist_url(validated.as_str());

    fs::create_dir_all(&output_dir)
        .map_err(|e| format!("Could not create download folder: {e}"))?;

    let args = build_import_args(validated.as_str(), &output_dir, is_playlist);
    let output = Command::new(&binary)
        .args(&args)
        .output()
        .map_err(|e| format!("Could not launch yt-dlp: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !output.status.success() {
        let msg = stderr
            .lines()
            .last()
            .or_else(|| stdout.lines().last())
            .unwrap_or("yt-dlp exited with an error");
        return Err(format!("Import failed: {msg}"));
    }

    let tail = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Download complete.")
        .to_string();

    Ok(ImportReport {
        output_dir,
        playlist_name,
        is_playlist,
        output_tail: tail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_playlist_and_single_urls() {
        assert!(is_playlist_url(
            "https://music.youtube.com/playlist?list=PL123456"
        ));
        assert!(is_playlist_url(
            "https://www.youtube.com/playlist?list=PL123"
        ));
        assert!(!is_playlist_url(
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
        ));
        assert!(!is_playlist_url("https://evil.example/playlist?list=PL1"));
    }

    #[test]
    fn build_import_args_uses_video_id_template_and_sentinel() {
        let args = build_import_args(
            "https://music.youtube.com/playlist?list=PL123",
            Path::new("downloads"),
            true,
        );
        assert!(args.contains(&"--yes-playlist".to_string()));
        assert!(args.iter().any(|a| a.contains("%(id)s.%(ext)s")));
        let sentinel = args.iter().position(|a| a == "--").unwrap();
        assert_eq!(
            args.get(sentinel + 1).map(String::as_str),
            Some("https://music.youtube.com/playlist?list=PL123")
        );
    }

    #[test]
    fn sidecar_install_blocked_by_offline_or_missing_consent() {
        assert!(install_or_update_yt_dlp(true, true).is_err());
        assert!(install_or_update_yt_dlp(false, false).is_err());
    }
}
