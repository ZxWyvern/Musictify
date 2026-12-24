//! Global application update checker for Rustune.
//!
//! Queries GitHub's latest release endpoint over HTTPS (`curl` via argv, never a
//! shell) and compares semantic versions (`vX.Y.Z`) against the running binary's
//! [`CURRENT_APP_VERSION`]. Respects Offline Strict mode: when `offline_strict`
//! is `true`, no outbound network request is ever made.

use std::env;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::net::{
    base_https_curl_args, download_https_to_file_bounded, is_symlink_or_reparse, quiet_command,
    run_curl_bounded,
};

/// Version compiled into this Rustune binary.
pub const CURRENT_APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Official GitHub Releases API endpoint for Rustune.
pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/ZxWyvern/Rustune/releases/latest";

/// Official GitHub Releases web page fallback URL.
pub const GITHUB_RELEASES_PAGE: &str = "https://github.com/ZxWyvern/Rustune/releases/latest";

/// Required HTTPS prefix for validated release page URLs.
const GITHUB_RELEASES_PREFIX: &str = "https://github.com/ZxWyvern/Rustune/releases/";

/// Maximum bytes accepted for the GitHub `/releases/latest` JSON response.
const MAX_RELEASE_JSON_BYTES: usize = 2 * 1024 * 1024;

/// Maximum bytes accepted for `SHA256SUMS.txt`.
const MAX_SUMS_BYTES: usize = 1024 * 1024;

/// Maximum bytes accepted for a release archive download.
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;

/// Metadata describing an available newer Rustune release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppUpdateInfo {
    /// Version currently running (without leading `v`).
    pub current_version: String,
    /// Latest available stable version (without leading `v`).
    pub latest_version: String,
    /// Validated HTTPS URL to the GitHub Release page.
    pub release_url: String,
}

/// Parsed semantic version (`major.minor.patch[-prerelease]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// Stable releases (`true`) sort higher than pre-releases (`false`) of the same `X.Y.Z`.
    pub is_stable: bool,
}

/// Parses a version string such as `"v0.1.2"`, `"0.1.3"`, or `"v1.0.0-rc.1"`.
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }

    let core_no_build = trimmed.split('+').next()?;
    let (core, is_stable) = match core_no_build.split_once('-') {
        Some((base, pre)) if !pre.is_empty() => (base, false),
        _ => (core_no_build, true),
    };

    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }

    Some(SemVer {
        major,
        minor,
        patch,
        is_stable,
    })
}

/// Returns `true` when `candidate` is strictly newer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let (Some(curr), Some(cand)) = (parse_semver(current), parse_semver(candidate)) else {
        return false;
    };
    cand.is_stable && cand > curr
}

#[derive(Debug, Deserialize)]
struct GitHubLatestRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Validates and canonicalizes a strict stable `major.minor.patch` version string
/// without any path traversal, build metadata, or pre-release suffixes.
fn canonical_stable_semver(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Err("Invalid release version format.".to_string());
    }
    let parsed = parse_semver(trimmed)
        .filter(|v| v.is_stable)
        .ok_or_else(|| "Release version must be a stable X.Y.Z semver.".to_string())?;
    Ok(format!(
        "{}.{}.{}",
        parsed.major, parsed.minor, parsed.patch
    ))
}

/// Parses a GitHub `/releases/latest` JSON payload and returns `Some(`[`AppUpdateInfo`]`)`
/// when a newer stable release is available for `current_version`.
///
/// # Errors
/// Returns an error if `json_bytes` is invalid JSON or the release tag fails
/// strict stable version validation.
pub fn parse_github_release_json(
    json_bytes: &[u8],
    current_version: &str,
) -> Result<Option<AppUpdateInfo>, String> {
    let release: GitHubLatestRelease = serde_json::from_slice(json_bytes)
        .map_err(|err| format!("Invalid GitHub release response: {err}"))?;

    if release.draft || release.prerelease {
        return Ok(None);
    }

    if !is_newer_version(current_version, &release.tag_name) {
        return Ok(None);
    }

    let latest_clean = canonical_stable_semver(&release.tag_name)?;
    let current_clean = current_version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    let release_url = validate_release_url(&release.html_url);

    Ok(Some(AppUpdateInfo {
        current_version: current_clean,
        latest_version: latest_clean,
        release_url,
    }))
}

fn validate_release_url(candidate: &str) -> String {
    let trimmed = candidate.trim();
    if is_safe_release_url(trimmed) {
        trimmed.to_string()
    } else {
        GITHUB_RELEASES_PAGE.to_string()
    }
}

fn is_safe_release_url(url: &str) -> bool {
    url.starts_with(GITHUB_RELEASES_PREFIX)
        && !url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\'')
        && !url.contains("..")
}

/// Checks GitHub Releases for a newer version of Rustune.
///
/// Immediately returns an error without performing any network I/O when
/// `offline_strict` is `true`.
///
/// # Errors
/// Returns an error when `offline_strict` is enabled, `curl` fails, the
/// response exceeds `MAX_RELEASE_JSON_BYTES`, or the JSON payload is invalid.
pub fn check_for_app_update(offline_strict: bool) -> Result<Option<AppUpdateInfo>, String> {
    if offline_strict {
        return Err("Offline strict mode is enabled; update check skipped.".to_string());
    }

    let user_agent = format!("Rustune/{CURRENT_APP_VERSION}");
    let mut args = base_https_curl_args(12, MAX_RELEASE_JSON_BYTES);
    args.extend([
        "-H".to_string(),
        "Accept: application/vnd.github+json".to_string(),
        "-H".to_string(),
        format!("User-Agent: {user_agent}"),
        "--".to_string(),
        GITHUB_LATEST_RELEASE_API.to_string(),
    ]);

    let stdout = run_curl_bounded(&args, MAX_RELEASE_JSON_BYTES)?;
    parse_github_release_json(&stdout, CURRENT_APP_VERSION)
}

/// Opens a validated Rustune GitHub Releases URL in the user's default browser
/// without invoking a shell.
///
/// # Errors
/// Returns an error if `url` is not a safe Rustune GitHub Releases URL or if
/// spawning the OS URL handler fails.
pub fn open_release_page(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !is_safe_release_url(trimmed) {
        return Err("Refusing to open untrusted release URL.".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        quiet_command("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", trimmed])
            .spawn()
            .map_err(|err| format!("Could not open browser: {err}"))?;
    }

    #[cfg(target_os = "macos")]
    {
        quiet_command("open")
            .arg(trimmed)
            .spawn()
            .map_err(|err| format!("Could not open browser: {err}"))?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        quiet_command("xdg-open")
            .arg(trimmed)
            .spawn()
            .map_err(|err| format!("Could not open browser: {err}"))?;
    }

    Ok(())
}

/// Returns the expected release archive filename for `version` (without leading `v`).
pub fn release_archive_name(version: &str) -> String {
    let clean = canonical_stable_semver(version)
        .unwrap_or_else(|_| version.trim().trim_start_matches(['v', 'V']).to_string());
    if cfg!(target_os = "windows") {
        format!("rustune-v{clean}-windows-x64-portable.zip")
    } else {
        format!("rustune-v{clean}-linux-x64.tar.gz")
    }
}

/// Builds the official GitHub Releases download URL for an asset of `version`.
pub fn release_asset_url(version: &str, asset_name: &str) -> String {
    let clean = canonical_stable_semver(version)
        .unwrap_or_else(|_| version.trim().trim_start_matches(['v', 'V']).to_string());
    format!("https://github.com/ZxWyvern/Rustune/releases/download/v{clean}/{asset_name}")
}

/// Extracts the expected lowercase SHA-256 hex digest for `asset_name` from `SHA256SUMS.txt`.
///
/// # Errors
/// Returns an error if no valid 64-character hex checksum entry exists for `asset_name`.
pub fn parse_sha256_sums(sums_text: &str, asset_name: &str) -> Result<String, String> {
    for line in sums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(name_raw) = parts.next() else {
            continue;
        };
        let name = name_raw.trim_start_matches('*');
        if name == asset_name {
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!("Malformed SHA-256 digest for {asset_name}."));
            }
            return Ok(hash.to_ascii_lowercase());
        }
    }
    Err(format!("Checksum entry not found for {asset_name}."))
}

/// Verifies that the SHA-256 digest of `path` matches `expected_hex`.
///
/// # Errors
/// Returns an error if `path` is a symlink/reparse point, cannot be read, or
/// its SHA-256 digest does not match `expected_hex`.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), String> {
    if is_symlink_or_reparse(path) {
        return Err(format!(
            "Refusing to hash symlink/reparse file {}.",
            path.display()
        ));
    }
    let file =
        File::open(path).map_err(|err| format!("Could not read {}: {err}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|err| format!("Could not read {}: {err}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual_hex = hex::encode(hasher.finalize());
    if actual_hex != expected_hex.trim().to_ascii_lowercase() {
        return Err(format!(
            "SHA-256 mismatch for {} (expected {}, got {}).",
            path.display(),
            expected_hex.trim(),
            actual_hex
        ));
    }
    Ok(())
}

struct StagingDirGuard(PathBuf);

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create_unique_staging_dir(version: &str) -> Result<StagingDirGuard, String> {
    let base = env::temp_dir();
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..16u32 {
        let candidate = base.join(format!("rustune-update-v{version}-{pid}-{nanos}-{attempt}"));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(StagingDirGuard(candidate)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(format!("Could not create update staging directory: {err}"));
            }
        }
    }
    Err("Could not allocate unique update staging directory.".to_string())
}

/// Downloads the release archive and `SHA256SUMS.txt` for `info`, verifies the
/// checksum, replaces the running executable(s) with `.bak` rollback backup,
/// and returns the path to the updated GUI executable.
///
/// # Errors
/// Returns an error if `offline_strict` is enabled, `info.latest_version` is
/// invalid, download or SHA-256 verification fails, archive entries contain
/// traversal paths, or binary replacement fails.
pub fn download_and_apply_update(
    info: &AppUpdateInfo,
    offline_strict: bool,
) -> Result<PathBuf, String> {
    if offline_strict {
        return Err("Offline strict mode is enabled; self-update blocked.".to_string());
    }

    let clean_version = canonical_stable_semver(&info.latest_version)?;
    let current_exe =
        env::current_exe().map_err(|err| format!("Could not locate current executable: {err}"))?;
    let target_dir = current_exe
        .parent()
        .ok_or_else(|| "Current executable has no parent directory.".to_string())?;

    let archive_name = release_archive_name(&clean_version);
    let archive_url = release_asset_url(&clean_version, &archive_name);
    let sums_url = release_asset_url(&clean_version, "SHA256SUMS.txt");

    let staging_guard = create_unique_staging_dir(&clean_version)?;
    let staging_dir = &staging_guard.0;

    let sums_path = staging_dir.join("SHA256SUMS.txt");
    let archive_path = staging_dir.join(&archive_name);
    let extract_dir = staging_dir.join("extracted");
    fs::create_dir(&extract_dir)
        .map_err(|err| format!("Could not create extract directory: {err}"))?;

    download_https_to_file_bounded(&sums_url, &sums_path, 30, MAX_SUMS_BYTES)?;
    download_https_to_file_bounded(&archive_url, &archive_path, 120, MAX_ARCHIVE_BYTES)?;

    let sums_meta = fs::symlink_metadata(&sums_path)
        .map_err(|err| format!("Could not stat SHA256SUMS.txt: {err}"))?;
    if sums_meta.len() > MAX_SUMS_BYTES as u64 {
        return Err("SHA256SUMS.txt exceeded size limit.".to_string());
    }
    let sums_text = fs::read_to_string(&sums_path)
        .map_err(|err| format!("Could not read SHA256SUMS.txt: {err}"))?;
    let expected_hash = parse_sha256_sums(&sums_text, &archive_name)?;
    verify_file_sha256(&archive_path, &expected_hash)?;

    extract_archive(&archive_path, &extract_dir)?;

    let source_bin_dir = find_extracted_bin_dir(&extract_dir)?;
    let canon_extract = fs::canonicalize(&extract_dir)
        .map_err(|err| format!("Could not resolve extract directory: {err}"))?;
    let gui_name = if cfg!(target_os = "windows") {
        "rustune-gui.exe"
    } else {
        "rustune-gui"
    };
    let cli_name = if cfg!(target_os = "windows") {
        "rustune.exe"
    } else {
        "rustune"
    };

    for bin_name in [gui_name, cli_name] {
        let src_bin = source_bin_dir.join(bin_name);
        if !src_bin.exists() || is_symlink_or_reparse(&src_bin) || !src_bin.is_file() {
            continue;
        }
        let canon_src = fs::canonicalize(&src_bin)
            .map_err(|err| format!("Could not resolve extracted binary: {err}"))?;
        if !canon_src.starts_with(&canon_extract) {
            return Err("Extracted binary escaped staging directory.".to_string());
        }

        let dst_bin = target_dir.join(bin_name);
        if is_symlink_or_reparse(&dst_bin) {
            return Err(format!(
                "Refusing to overwrite symlink {}",
                dst_bin.display()
            ));
        }
        let bak_bin = target_dir.join(format!("{bin_name}.bak"));
        if dst_bin.exists() {
            let _ = fs::remove_file(&bak_bin);
            fs::rename(&dst_bin, &bak_bin)
                .map_err(|err| format!("Could not back up {}: {err}", dst_bin.display()))?;
        }
        if let Err(err) = fs::copy(&canon_src, &dst_bin) {
            if bak_bin.exists() {
                let _ = fs::rename(&bak_bin, &dst_bin);
            }
            return Err(format!(
                "Could not install updated {}: {err}",
                dst_bin.display()
            ));
        }
    }

    let updated_gui = target_dir.join(gui_name);
    if updated_gui.is_file() {
        Ok(updated_gui)
    } else {
        Ok(current_exe)
    }
}

fn validate_archive_listing(listing: &str) -> Result<(), String> {
    for raw_line in listing.lines() {
        let entry = raw_line.trim();
        if entry.is_empty() {
            continue;
        }
        let normalized = entry.replace('\\', "/");
        let bytes = normalized.as_bytes();
        let has_drive_prefix =
            bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
        if normalized.starts_with('/') || has_drive_prefix || entry.chars().any(|c| c.is_control())
        {
            return Err(format!("Unsafe archive entry path: {entry}"));
        }
        for comp in Path::new(&normalized).components() {
            match comp {
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(format!("Unsafe archive traversal entry: {entry}"));
                }
                Component::Normal(_) | Component::CurDir => {}
            }
        }
    }
    Ok(())
}

fn extract_archive(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let tar_bin = if cfg!(target_os = "windows") {
        "tar.exe"
    } else {
        "tar"
    };
    let archive_str = archive_path.to_string_lossy();
    let dest_str = dest_dir.to_string_lossy();

    let mut list_args = vec!["-t"];
    if !cfg!(target_os = "windows") {
        list_args.push("-z");
    }
    list_args.extend(["-f", archive_str.as_ref()]);
    let list_out = quiet_command(tar_bin)
        .args(&list_args)
        .output()
        .map_err(|err| format!("Could not run {tar_bin}: {err}"))?;
    if !list_out.status.success() {
        return Err("Could not inspect release archive entries.".to_string());
    }
    let listing = String::from_utf8_lossy(&list_out.stdout);
    validate_archive_listing(&listing)?;

    let mut args = vec!["-x"];
    if !cfg!(target_os = "windows") {
        args.push("-z");
    }
    args.extend(["-f", archive_str.as_ref(), "-C", dest_str.as_ref()]);

    let output = quiet_command(tar_bin)
        .args(&args)
        .output()
        .map_err(|err| format!("Could not run {tar_bin}: {err}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr.lines().last().unwrap_or("extraction failed").trim();
        return Err(format!("Archive extraction failed: {msg}"));
    }
    Ok(())
}

fn find_extracted_bin_dir(extract_dir: &Path) -> Result<PathBuf, String> {
    let target_name = if cfg!(target_os = "windows") {
        "rustune-gui.exe"
    } else {
        "rustune"
    };
    let direct = extract_dir.join(target_name);
    if direct.is_file() && !is_symlink_or_reparse(&direct) {
        return Ok(extract_dir.to_path_buf());
    }
    let entries = fs::read_dir(extract_dir)
        .map_err(|err| format!("Could not inspect extracted directory: {err}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && !is_symlink_or_reparse(&path) {
            let candidate = path.join(target_name);
            if candidate.is_file() && !is_symlink_or_reparse(&candidate) {
                return Ok(path);
            }
        }
    }
    Err(format!("Extracted archive did not contain {target_name}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_and_invalid_semver_strings() {
        assert_eq!(
            parse_semver("v0.1.2"),
            Some(SemVer {
                major: 0,
                minor: 1,
                patch: 2,
                is_stable: true,
            })
        );
        assert_eq!(
            parse_semver("V1.2.3"),
            Some(SemVer {
                major: 1,
                minor: 2,
                patch: 3,
                is_stable: true,
            })
        );
        assert_eq!(
            parse_semver("0.2.0-rc.1"),
            Some(SemVer {
                major: 0,
                minor: 2,
                patch: 0,
                is_stable: false,
            })
        );
        assert!(parse_semver("latest").is_none());
        assert!(parse_semver("0.1").is_none());
        assert!(parse_semver("").is_none());
    }

    #[test]
    fn compares_versions_accurately() {
        assert!(is_newer_version("0.1.2", "v0.1.3"));
        assert!(is_newer_version("0.1.2", "0.2.0"));
        assert!(is_newer_version("0.1.2", "1.0.0"));
        assert!(!is_newer_version("0.1.2", "v0.1.2"));
        assert!(!is_newer_version("0.1.3", "v0.1.2"));
        assert!(!is_newer_version("0.1.2", "v0.1.3-beta.1"));
    }

    #[test]
    fn parses_github_release_payload_and_sanitizes_url() {
        let json = br#"{
            "tag_name": "v0.1.3",
            "html_url": "https://github.com/ZxWyvern/Rustune/releases/tag/v0.1.3",
            "draft": false,
            "prerelease": false
        }"#;
        let info = parse_github_release_json(json, "0.1.2")
            .expect("valid json")
            .expect("newer release expected");
        assert_eq!(info.current_version, "0.1.2");
        assert_eq!(info.latest_version, "0.1.3");
        assert_eq!(
            info.release_url,
            "https://github.com/ZxWyvern/Rustune/releases/tag/v0.1.3"
        );

        let untrusted_url_json = br#"{
            "tag_name": "v0.1.3",
            "html_url": "https://evil.example/payload",
            "draft": false,
            "prerelease": false
        }"#;
        let sanitized = parse_github_release_json(untrusted_url_json, "0.1.2")
            .expect("valid json")
            .expect("newer release expected");
        assert_eq!(sanitized.release_url, GITHUB_RELEASES_PAGE);

        let same_version_json = br#"{
            "tag_name": "v0.1.2",
            "html_url": "https://github.com/ZxWyvern/Rustune/releases/tag/v0.1.2",
            "draft": false,
            "prerelease": false
        }"#;
        assert!(parse_github_release_json(same_version_json, "0.1.2")
            .expect("valid json")
            .is_none());

        let prerelease_json = br#"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/ZxWyvern/Rustune/releases/tag/v0.2.0",
            "draft": false,
            "prerelease": true
        }"#;
        assert!(parse_github_release_json(prerelease_json, "0.1.2")
            .expect("valid json")
            .is_none());
    }

    #[test]
    fn offline_strict_blocks_update_check() {
        let err = check_for_app_update(true).expect_err("offline strict must block network");
        assert!(err.contains("Offline strict"));
    }

    #[test]
    fn open_release_page_rejects_untrusted_url() {
        assert!(open_release_page("https://evil.example/releases/v0.1.3").is_err());
    }

    #[test]
    fn parses_and_verifies_sha256_sums() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file_path = dir.path().join("rustune-v0.1.5-windows-x64-portable.zip");
        fs::write(&file_path, b"rustune-release-bytes").expect("write sample file");
        let expected = hex::encode(Sha256::digest(b"rustune-release-bytes"));

        let sums =
            format!("{expected}  rustune-v0.1.5-windows-x64-portable.zip\n0000  other.tar.gz\n");
        let parsed = parse_sha256_sums(&sums, "rustune-v0.1.5-windows-x64-portable.zip")
            .expect("checksum entry");
        assert_eq!(parsed, expected);
        verify_file_sha256(&file_path, &parsed).expect("matching hash");
        assert!(verify_file_sha256(&file_path, &"0".repeat(64)).is_err());
    }

    #[test]
    fn self_update_blocked_when_offline_strict() {
        let info = AppUpdateInfo {
            current_version: "0.1.4".to_string(),
            latest_version: "0.1.5".to_string(),
            release_url: GITHUB_RELEASES_PAGE.to_string(),
        };
        let err = download_and_apply_update(&info, true).expect_err("offline strict must block");
        assert!(err.contains("Offline strict"));
    }

    #[test]
    fn rejects_tag_traversal_malformed_sha256_and_zip_slip_entries() {
        let malicious_tag = br#"{
            "tag_name": "v1.0.0+../../evil",
            "html_url": "https://github.com/ZxWyvern/Rustune/releases/tag/v1.0.0",
            "draft": false,
            "prerelease": false
        }"#;
        assert!(parse_github_release_json(malicious_tag, "0.1.0").is_err());

        let bad_sums = "not-a-valid-hash  rustune-v0.1.5-windows-x64-portable.zip\n";
        assert!(parse_sha256_sums(bad_sums, "rustune-v0.1.5-windows-x64-portable.zip").is_err());

        assert!(validate_archive_listing("rustune-gui.exe\nREADME.md\n").is_ok());
        assert!(validate_archive_listing("../escape.exe\n").is_err());
        assert!(validate_archive_listing("sub/../../escape.exe\n").is_err());
        assert!(validate_archive_listing("/etc/passwd\n").is_err());
        assert!(validate_archive_listing("C:\\Windows\\System32\\evil.dll\n").is_err());

        assert!(open_release_page("https://github.com/ZxWyvern/Rustune/releases/../evil").is_err());
    }
}
