//! Global application update checker for Rustune.
//!
//! Queries GitHub's latest release endpoint over HTTPS (`curl` via argv, never a
//! shell) and compares semantic versions (`vX.Y.Z`) against the running binary's
//! [`CURRENT_APP_VERSION`]. Respects Offline Strict mode: when `offline_strict`
//! is `true`, no outbound network request is ever made.

use std::cmp::Ordering;
use std::process::Command;

use serde::Deserialize;

/// Version compiled into this Rustune binary.
pub const CURRENT_APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Official GitHub Releases API endpoint for Rustune.
pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/ZxWyvern/Rustune/releases/latest";

/// Official GitHub Releases web page fallback URL.
pub const GITHUB_RELEASES_PAGE: &str = "https://github.com/ZxWyvern/Rustune/releases/latest";

/// Required HTTPS prefix for validated release page URLs.
const GITHUB_RELEASES_PREFIX: &str = "https://github.com/ZxWyvern/Rustune/releases/";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub is_prerelease: bool,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            // A stable release is newer than a pre-release of the same X.Y.Z.
            .then_with(|| (!self.is_prerelease).cmp(&!other.is_prerelease))
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Parses a version string such as `"v0.1.2"`, `"0.1.3"`, or `"v1.0.0-rc.1"`.
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }

    let core_no_build = trimmed.split('+').next()?;
    let (core, is_prerelease) = match core_no_build.split_once('-') {
        Some((base, pre)) if !pre.is_empty() => (base, true),
        _ => (core_no_build, false),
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
        is_prerelease,
    })
}

/// Returns `true` when `candidate` is strictly newer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let (Some(curr), Some(cand)) = (parse_semver(current), parse_semver(candidate)) else {
        return false;
    };
    if cand.is_prerelease {
        return false;
    }
    cand > curr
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

/// Parses a GitHub `/releases/latest` JSON payload and returns [`Some(AppUpdateInfo)`]
/// when a newer stable release is available for `current_version`.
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

    let latest_clean = release
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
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
    if trimmed.starts_with(GITHUB_RELEASES_PREFIX) && !trimmed.chars().any(char::is_whitespace) {
        trimmed.to_string()
    } else {
        GITHUB_RELEASES_PAGE.to_string()
    }
}

fn quiet_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Checks GitHub Releases for a newer version of Rustune.
///
/// Immediately returns an error without performing any network I/O when
/// `offline_strict` is `true`.
pub fn check_for_app_update(offline_strict: bool) -> Result<Option<AppUpdateInfo>, String> {
    if offline_strict {
        return Err("Offline strict mode is enabled; update check skipped.".to_string());
    }

    let curl_bin = if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    };
    let user_agent = format!("Rustune/{CURRENT_APP_VERSION}");

    let output = quiet_command(curl_bin)
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--max-time",
            "12",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &format!("User-Agent: {user_agent}"),
            "--",
            GITHUB_LATEST_RELEASE_API,
        ])
        .output()
        .map_err(|err| format!("Could not run {curl_bin}: {err}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr.lines().last().unwrap_or("request failed").trim();
        return Err(format!("Update check failed: {msg}"));
    }

    parse_github_release_json(&output.stdout, CURRENT_APP_VERSION)
}

/// Opens a validated Rustune GitHub Releases URL in the user's default browser
/// without invoking a shell.
pub fn open_release_page(url: &str) -> Result<(), String> {
    if !url.starts_with(GITHUB_RELEASES_PREFIX) || url.chars().any(char::is_whitespace) {
        return Err("Refusing to open untrusted release URL.".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        quiet_command("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|err| format!("Could not open browser: {err}"))?;
    }

    #[cfg(target_os = "macos")]
    {
        quiet_command("open")
            .arg(url)
            .spawn()
            .map_err(|err| format!("Could not open browser: {err}"))?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        quiet_command("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|err| format!("Could not open browser: {err}"))?;
    }

    Ok(())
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
                is_prerelease: false,
            })
        );
        assert_eq!(
            parse_semver("V1.2.3"),
            Some(SemVer {
                major: 1,
                minor: 2,
                patch: 3,
                is_prerelease: false,
            })
        );
        assert_eq!(
            parse_semver("0.2.0-rc.1"),
            Some(SemVer {
                major: 0,
                minor: 2,
                patch: 0,
                is_prerelease: true,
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
}
