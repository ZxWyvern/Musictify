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
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread;

use rustune_downloader::{
    parse_sha256_sum_for_asset, platform_asset_name, validate_youtube_url, SidecarManager,
};

use crate::import_progress::{ImportProgressHandle, PROGRESS_PREFIX, PROGRESS_TEMPLATE};
use crate::net::{base_https_curl_args, is_symlink_or_reparse, quiet_command, run_curl_bounded};

pub use crate::settings::DEFAULT_DOWNLOAD_DIR;

/// Maximum bytes downloaded in memory for `yt-dlp` checksums or sidecar binary.
const MAX_SIDECAR_FETCH_BYTES: usize = 128 * 1024 * 1024;

/// Maximum line length buffered from `yt-dlp` stdout/stderr.
const MAX_IMPORT_LINE_BYTES: usize = 1024 * 1024;

/// Local sidecar directory checked before `PATH`.
pub const LOCAL_BIN_DIR: &str = "rustune_bin";

/// Format selector restricted to native AAC-in-MP4 audio so `symphonia` can
/// decode every imported file without `ffmpeg` or Opus support. Never falls
/// back to undecodable `.webm`/Opus streams.
pub const IMPORT_FORMAT_SELECTOR: &str =
    "bestaudio[ext=m4a][acodec^=mp4a]/bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]";

/// Result of running a `yt-dlp` import job.
#[derive(Debug, Clone)]
pub struct ImportReport {
    pub output_dir: PathBuf,
    pub playlist_name: Option<String>,
    pub is_playlist: bool,
    pub output_tail: String,
    pub succeeded: usize,
    pub failed: usize,
}

/// Result of installing or updating the verified `yt-dlp` sidecar.
#[derive(Debug, Clone)]
pub struct SidecarReport {
    pub binary_path: PathBuf,
    pub version: Option<String>,
    pub was_update: bool,
}

/// Returns `true` when the URL targets a YouTube playlist.
///
/// A normal `watch?v=...&list=...` share URL is treated as a single track, not
/// a playlist, because the explicit video ID means the user wants that song.
pub fn is_playlist_url(raw_url: &str) -> bool {
    validate_youtube_url(raw_url)
        .map(|u| {
            let path = u.path();
            if path.contains("/playlist") {
                return true;
            }
            let has_list = u.query_pairs().any(|(k, v)| k == "list" && !v.is_empty());
            if !has_list {
                return false;
            }
            let has_video_query = u.query_pairs().any(|(k, v)| k == "v" && !v.is_empty());
            let is_short_link = u
                .host_str()
                .map(|host| host.eq_ignore_ascii_case("youtu.be"))
                .unwrap_or(false);
            let has_short_id = is_short_link
                && path
                    .trim_matches('/')
                    .split('/')
                    .next()
                    .map(|segment| !segment.is_empty())
                    .unwrap_or(false);
            !(has_video_query || has_short_id)
        })
        .unwrap_or(false)
}

/// Locates a user-installed or auto-downloaded `yt-dlp` executable without a shell,
/// checking `bin_dir` before `PATH`.
pub fn find_yt_dlp_in(bin_dir: &Path) -> Option<PathBuf> {
    let exe_name = platform_asset_name();

    let local_candidate = bin_dir.join(exe_name);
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

/// Locates a user-installed or auto-downloaded `yt-dlp` executable without a shell.
pub fn find_yt_dlp() -> Option<PathBuf> {
    find_yt_dlp_in(Path::new(LOCAL_BIN_DIR))
}

/// Reads the installed `yt-dlp` version string (`yt-dlp --version`).
pub fn get_yt_dlp_version(binary: &Path) -> Option<String> {
    let output = quiet_command(binary).arg("--version").output().ok()?;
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
fn fetch_https_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut args = base_https_curl_args(120, max_bytes);
    args.extend(["--".to_string(), url.to_string()]);
    run_curl_bounded(&args, max_bytes)
}

/// Downloads, verifies against `SHA2-256SUMS`, and installs (or updates)
/// `yt-dlp` inside `bin_dir` using [`SidecarManager`].
///
/// # Errors
/// Returns an error if Offline Strict mode is enabled, consent has not been
/// accepted, downloading or SHA-256 verification fails, or installing fails.
pub fn install_or_update_yt_dlp_in(
    bin_dir: &Path,
    offline_strict: bool,
    consent_accepted: bool,
) -> Result<SidecarReport, String> {
    let manager = SidecarManager::new(bin_dir, offline_strict, consent_accepted);
    let was_update = manager.binary_path().is_file();

    let sums_url = manager
        .checksums_url()
        .map_err(|e| format!("Sidecar update blocked: {e}"))?;
    let bin_url = manager
        .download_url()
        .map_err(|e| format!("Sidecar download blocked: {e}"))?;

    let sums_bytes = fetch_https_bytes(&sums_url, 1024 * 1024)?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|_| "Official SHA2-256SUMS was not valid UTF-8.".to_string())?;
    let asset = platform_asset_name();
    let expected_sha256 = parse_sha256_sum_for_asset(&sums_text, asset)
        .map_err(|e| format!("Could not read checksum for {asset}: {e}"))?;

    let binary_bytes = fetch_https_bytes(&bin_url, MAX_SIDECAR_FETCH_BYTES)?;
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

/// Downloads, verifies against `SHA2-256SUMS`, and installs (or updates)
/// `yt-dlp` inside [`LOCAL_BIN_DIR`] using [`SidecarManager`].
///
/// # Errors
/// Returns an error if Offline Strict mode is enabled, consent has not been
/// accepted, or downloading/verifying `yt-dlp` fails.
pub fn install_or_update_yt_dlp(
    offline_strict: bool,
    consent_accepted: bool,
) -> Result<SidecarReport, String> {
    install_or_update_yt_dlp_in(Path::new(LOCAL_BIN_DIR), offline_strict, consent_accepted)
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

    let mut args = vec![
        if playlist {
            "--yes-playlist".to_string()
        } else {
            "--no-playlist".to_string()
        },
        "--no-warnings".to_string(),
        "--ignore-errors".to_string(),
        "--newline".to_string(),
        "--progress-template".to_string(),
        PROGRESS_TEMPLATE.to_string(),
        "--write-info-json".to_string(),
        "--concurrent-fragments".to_string(),
        "3".to_string(),
        "-f".to_string(),
        IMPORT_FORMAT_SELECTOR.to_string(),
        "--output".to_string(),
        output_template,
    ];
    if playlist {
        // HTTP 429 mitigation for playlists (F-19).
        args.extend([
            "--sleep-requests".to_string(),
            "0.5".to_string(),
            "--sleep-interval".to_string(),
            "1".to_string(),
            "--max-sleep-interval".to_string(),
            "3".to_string(),
        ]);
    }
    args.push("--".to_string());
    args.push(validated_url.to_string());
    args
}

/// Copies a manually provided local audio file into `dest_dir` as a fallback
/// when a YouTube download fails or is blocked (`F-16`).
///
/// # Errors
/// Returns an error if `source_path` does not exist, is a symlink, has an
/// unsupported extension, or copying into `dest_dir` fails.
pub fn manual_import_audio_file(source_path: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    if is_symlink_or_reparse(source_path) || !source_path.is_file() {
        return Err(format!("File not found: {}", source_path.display()));
    }
    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !matches!(ext.as_str(), "mp3" | "flac" | "opus" | "m4a" | "ogg") {
        return Err(format!(
            "Unsupported audio format '.{ext}' (supported: mp3, flac, opus, m4a, ogg)."
        ));
    }
    if is_symlink_or_reparse(dest_dir) {
        return Err(format!(
            "Refusing to import into symlink directory: {}",
            dest_dir.display()
        ));
    }
    fs::create_dir_all(dest_dir).map_err(|err| format!("Could not create target folder: {err}"))?;
    let file_name = source_path
        .file_name()
        .ok_or_else(|| "Invalid source filename.".to_string())?;
    let dest_path = dest_dir.join(file_name);
    if is_symlink_or_reparse(&dest_path) {
        return Err(format!(
            "Refusing to overwrite symlink {}",
            dest_path.display()
        ));
    }
    let same_file = match (fs::canonicalize(source_path), fs::canonicalize(&dest_path)) {
        (Ok(a), Ok(b)) => a == b,
        _ => source_path == dest_path,
    };
    if !same_file {
        fs::copy(source_path, &dest_path)
            .map_err(|err| format!("Could not copy {}: {err}", source_path.display()))?;
    }
    Ok(dest_path)
}

/// Runs `yt-dlp` synchronously on a background worker thread, streaming
/// per-song progress into `progress`.
///
/// # Errors
/// Returns an error if `raw_url` fails YouTube allowlist validation, `yt-dlp`
/// fails to launch, or no tracks are downloaded.
pub fn run_import(
    binary: PathBuf,
    raw_url: String,
    output_dir: PathBuf,
    playlist_name: Option<String>,
    progress: ImportProgressHandle,
) -> Result<ImportReport, String> {
    run_import_with_cookies(binary, raw_url, output_dir, playlist_name, None, progress)
}

/// Runs `yt-dlp` with an optional ephemeral Netscape cookie file for
/// experimental YouTube Music playlist sync (`F-17`/`F-18`).
///
/// # Errors
/// Returns an error if `raw_url` fails validation, `output_dir` cannot be
/// created, `yt-dlp` fails to run, or zero tracks succeed.
pub fn run_import_with_cookies(
    binary: PathBuf,
    raw_url: String,
    output_dir: PathBuf,
    playlist_name: Option<String>,
    cookies_file: Option<&Path>,
    progress: ImportProgressHandle,
) -> Result<ImportReport, String> {
    let validated = validate_youtube_url(raw_url.trim()).map_err(|e| {
        let message = format!("Invalid YouTube URL: {e}");
        progress.record_error(None, &message);
        message
    })?;
    let is_playlist = is_playlist_url(validated.as_str());

    if let Err(err) = fs::create_dir_all(&output_dir) {
        let message = format!("Could not create download folder: {err}");
        progress.record_error(None, &message);
        return Err(message);
    }

    let mut args = build_import_args(validated.as_str(), &output_dir, is_playlist);
    if let Some(cookie_path) = cookies_file {
        if let Some(sentinel_pos) = args.iter().position(|a| a == "--") {
            args.splice(
                sentinel_pos..sentinel_pos,
                [
                    "--cookies".to_string(),
                    cookie_path.to_string_lossy().into_owned(),
                ],
            );
        }
    }
    let mut child = match quiet_command(&binary)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            let message = format!("Could not launch yt-dlp: {err}");
            progress.record_error(None, &message);
            return Err(message);
        }
    };

    let stderr_progress = progress.clone();
    let stderr_thread = child
        .stderr
        .take()
        .map(|stderr| thread::spawn(move || read_stderr_loop(stderr, &stderr_progress)));

    let mut output_tail: Option<String> = None;
    let mut stdout_error: Option<String> = None;
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match (&mut reader)
                .take(MAX_IMPORT_LINE_BYTES as u64)
                .read_until(b'\n', &mut buf)
            {
                Ok(0) => break,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&buf);
                    for segment in text.split(['\r', '\n']) {
                        let trimmed = segment.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        progress.record_line(trimmed);
                        if !trimmed.starts_with(PROGRESS_PREFIX) {
                            output_tail = Some(trimmed.to_string());
                        }
                    }
                }
                Err(err) => {
                    stdout_error = Some(format!("Could not read yt-dlp output: {err}"));
                    break;
                }
            }
        }
    }

    if stdout_error.is_some() {
        let _ = child.kill();
    }
    let status = child.wait();
    let (stderr_last_error, stderr_last_line) = stderr_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or((None, None));

    let exit_success =
        status.as_ref().map(|s| s.success()).unwrap_or(false) && stdout_error.is_none();
    let fallback_error = if exit_success {
        None
    } else {
        stdout_error
            .or(stderr_last_error)
            .or(stderr_last_line)
            .or_else(|| output_tail.clone())
            .or_else(|| status.as_ref().err().map(|e| e.to_string()))
    };

    if let Err(err) = status {
        let message = format!("Could not wait for yt-dlp: {err}");
        progress.finalize(false, Some(&message));
        return Err(format!("Import failed: {message}"));
    }

    let outcome = progress.finalize(exit_success, fallback_error.as_deref());

    if outcome.succeeded == 0 {
        let message = fallback_error
            .or(outcome.first_error)
            .unwrap_or_else(|| "yt-dlp finished without downloading any tracks.".to_string());
        return Err(format!("Import failed: {message}"));
    }

    tag_downloaded_tracks(&output_dir);

    let tail = output_tail.unwrap_or_else(|| "Download complete.".to_string());
    Ok(ImportReport {
        output_dir,
        playlist_name,
        is_playlist,
        output_tail: tail,
        succeeded: outcome.succeeded,
        failed: outcome.failed,
    })
}

fn tag_downloaded_tracks(output_dir: &Path) {
    let Ok(entries) = fs::read_dir(output_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(
            ext.to_ascii_lowercase().as_str(),
            "m4a" | "mp3" | "flac" | "ogg" | "opus"
        ) {
            continue;
        }
        if let Some(sidecar_meta) = rustune_library::read_yt_dlp_sidecar_metadata(&path) {
            let existing = rustune_library::read_audio_metadata(&path);
            let needs_tag = existing.title.is_none() || existing.artist.is_none();
            if needs_tag {
                if let Err(err) = rustune_library::write_audio_metadata(&path, &sidecar_meta) {
                    tracing::debug!(error = %err, path = %path.display(), "could not embed lofty tags");
                }
            }
        }
    }
}

fn read_stderr_loop<R: Read>(
    stderr: R,
    progress: &ImportProgressHandle,
) -> (Option<String>, Option<String>) {
    let mut reader = BufReader::new(stderr);
    let mut buf = Vec::new();
    let mut last_error = None;
    let mut last_line = None;
    loop {
        buf.clear();
        match (&mut reader)
            .take(MAX_IMPORT_LINE_BYTES as u64)
            .read_until(b'\n', &mut buf)
        {
            Ok(0) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf);
                for segment in text.split(['\r', '\n']) {
                    let trimmed = segment.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    progress.record_line(trimmed);
                    if trimmed.starts_with("ERROR:") {
                        last_error = Some(trimmed.to_string());
                    }
                    last_line = Some(trimmed.to_string());
                }
            }
            Err(_) => break,
        }
    }
    (last_error, last_line)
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
        assert!(!is_playlist_url(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=RDdQw4w9WgXcQ&index=2"
        ));
        assert!(!is_playlist_url(
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=share-token"
        ));
        assert!(!is_playlist_url("https://youtu.be/dQw4w9WgXcQ?list=RD123"));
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
        assert!(args.contains(&"--newline".to_string()));
        assert!(args.contains(&"--progress-template".to_string()));
        assert!(args.contains(&PROGRESS_TEMPLATE.to_string()));
        assert!(args.iter().any(|a| a.contains("%(id)s.%(ext)s")));
        let format_idx = args.iter().position(|a| a == "-f").unwrap();
        assert_eq!(
            args.get(format_idx + 1).map(String::as_str),
            Some(IMPORT_FORMAT_SELECTOR)
        );
        assert!(!args.iter().any(|a| a == "bestaudio"));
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
