//! Safe `yt-dlp` sidecar lifecycle manager (PRD §2.2, §7.2, F-11).
//!
//! - Never bundles `yt-dlp` in the repository or installer.
//! - Verifies downloaded binaries against the official `SHA2-256SUMS` manifest
//!   before replacing the installed binary.
//! - Retains the previous binary at `<binary>.bak` for instant rollback.
//! - Blocks network-triggered actions when Offline Strict mode is enabled or
//!   first-use user consent has not been accepted.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::checksum::verify_sha256;
use crate::error::DownloadError;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Official GitHub Releases endpoint for `yt-dlp` SHA-256 manifests.
pub const OFFICIAL_RELEASES_BASE: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download";

/// Returns the platform-appropriate official `yt-dlp` release asset name.
pub fn platform_asset_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "yt-dlp.exe"
    } else if cfg!(target_os = "macos") {
        "yt-dlp_macos"
    } else {
        "yt-dlp_linux"
    }
}

/// Parses an official `SHA2-256SUMS` text file and returns the hex digest for `asset_name`.
pub fn parse_sha256_sum_for_asset(
    sums_text: &str,
    asset_name: &str,
) -> Result<String, DownloadError> {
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
            let normalized = hash.to_ascii_lowercase();
            if normalized.len() != 64 || !normalized.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(DownloadError::InvalidChecksumFormat(normalized));
            }
            return Ok(normalized);
        }
    }
    Err(DownloadError::ChecksumEntryNotFound(asset_name.to_string()))
}

/// Manages installation, SHA-256 verification, and rollback of the external `yt-dlp` binary.
#[derive(Debug, Clone)]
pub struct SidecarManager {
    install_dir: PathBuf,
    asset_name: String,
    offline_strict: bool,
    consent_accepted: bool,
}

impl SidecarManager {
    /// Creates a new manager storing the sidecar inside `install_dir`.
    pub fn new(
        install_dir: impl Into<PathBuf>,
        offline_strict: bool,
        consent_accepted: bool,
    ) -> Self {
        Self {
            install_dir: install_dir.into(),
            asset_name: platform_asset_name().to_string(),
            offline_strict,
            consent_accepted,
        }
    }

    /// Overrides the expected release asset filename (useful in tests).
    pub fn with_asset_name(mut self, asset_name: impl Into<String>) -> Self {
        self.asset_name = asset_name.into();
        self
    }

    /// Path to the active `yt-dlp` binary.
    pub fn binary_path(&self) -> PathBuf {
        self.install_dir.join(&self.asset_name)
    }

    /// Path to the retained previous binary backup used for rollback.
    pub fn backup_path(&self) -> PathBuf {
        self.install_dir.join(format!("{}.bak", self.asset_name))
    }

    /// Official HTTPS URL for downloading the sidecar binary (after consent).
    pub fn download_url(&self) -> Result<String, DownloadError> {
        self.ensure_allowed()?;
        self.ensure_valid_asset_name()?;
        Ok(format!("{OFFICIAL_RELEASES_BASE}/{}", self.asset_name))
    }

    /// Official HTTPS URL for fetching the corresponding `SHA2-256SUMS` manifest.
    pub fn checksums_url(&self) -> Result<String, DownloadError> {
        self.ensure_allowed()?;
        Ok(format!("{OFFICIAL_RELEASES_BASE}/SHA2-256SUMS"))
    }

    /// Ensures neither Offline Strict mode nor missing user consent blocks sidecar updates.
    pub fn ensure_allowed(&self) -> Result<(), DownloadError> {
        if self.offline_strict {
            return Err(DownloadError::OfflineStrict);
        }
        if !self.consent_accepted {
            return Err(DownloadError::ConsentRequired);
        }
        Ok(())
    }

    fn ensure_valid_asset_name(&self) -> Result<(), DownloadError> {
        if self.asset_name.is_empty()
            || self.asset_name == "."
            || self.asset_name.contains("..")
            || self.asset_name.contains('/')
            || self.asset_name.contains('\\')
            || self.asset_name.chars().any(char::is_control)
        {
            return Err(DownloadError::ProcessIo(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid sidecar asset name: {:?}", self.asset_name),
            )));
        }
        Ok(())
    }

    /// Verifies `binary_bytes` against `expected_sha256` and installs the binary
    /// atomically via a temporary file, backing up any existing binary to `.bak`.
    pub fn install_verified_binary(
        &self,
        binary_bytes: &[u8],
        expected_sha256: &str,
    ) -> Result<PathBuf, DownloadError> {
        self.ensure_allowed()?;
        self.ensure_valid_asset_name()?;
        if binary_bytes.is_empty() {
            return Err(DownloadError::ProcessIo(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to install empty sidecar binary",
            )));
        }
        verify_sha256(binary_bytes, expected_sha256)?;

        reject_if_symlink(&self.install_dir)?;
        fs::create_dir_all(&self.install_dir)?;
        let target = self.binary_path();
        let backup = self.backup_path();
        reject_if_symlink(&target)?;
        reject_if_symlink(&backup)?;

        let tmp = write_unique_temp_file(&self.install_dir, &self.asset_name, binary_bytes)?;
        if let Err(err) = set_executable_if_unix(&tmp) {
            let _ = fs::remove_file(&tmp);
            return Err(DownloadError::ProcessIo(err));
        }

        if target.exists() {
            if let Err(err) = copy_atomically_via_temp(&target, &backup, &self.install_dir, "bak") {
                let _ = fs::remove_file(&tmp);
                return Err(DownloadError::ProcessIo(err));
            }
        }

        if let Err(err) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(DownloadError::ProcessIo(err));
        }

        Ok(target)
    }

    /// Restores the previously installed `yt-dlp` binary from `.bak`.
    pub fn rollback(&self) -> Result<PathBuf, DownloadError> {
        self.ensure_valid_asset_name()?;
        let backup = self.backup_path();
        reject_if_symlink(&backup)?;
        if !backup.exists() {
            return Err(DownloadError::NoBackupAvailable);
        }
        let target = self.binary_path();
        reject_if_symlink(&target)?;
        copy_atomically_via_temp(&backup, &target, &self.install_dir, "rollback")?;
        set_executable_if_unix(&target)?;
        Ok(target)
    }
}

fn reject_if_symlink(path: &Path) -> Result<(), io::Error> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("refusing symlink path: {}", path.display()),
            ));
        }
    }
    Ok(())
}

fn unique_temp_path(dir: &Path, prefix: &str) -> PathBuf {
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".{prefix}.{}.{seq}.tmp", std::process::id()))
}

fn write_unique_temp_file(dir: &Path, prefix: &str, bytes: &[u8]) -> Result<PathBuf, io::Error> {
    let tmp = unique_temp_path(dir, prefix);
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(tmp)
}

fn copy_atomically_via_temp(
    src: &Path,
    dest: &Path,
    dir: &Path,
    tag: &str,
) -> Result<(), io::Error> {
    let tmp = unique_temp_path(dir, tag);
    let mut src_file = fs::File::open(src)?;
    let mut dst_file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    if let Err(err) = io::copy(&mut src_file, &mut dst_file).and_then(|_| dst_file.sync_all()) {
        drop(dst_file);
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    drop(dst_file);
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(unix)]
fn set_executable_if_unix(path: &Path) -> Result<(), std::io::Error> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms)
}

#[cfg(not(unix))]
fn set_executable_if_unix(_path: &Path) -> Result<(), std::io::Error> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    fn sha256_hex(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rustune_sidecar_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_sha256_manifest_lines() {
        let manifest = "\
# official sums
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  yt-dlp.exe
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb *yt-dlp_linux
";
        assert_eq!(
            parse_sha256_sum_for_asset(manifest, "yt-dlp_linux").unwrap(),
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        );
        assert!(matches!(
            parse_sha256_sum_for_asset(manifest, "missing"),
            Err(DownloadError::ChecksumEntryNotFound(_))
        ));
    }

    #[test]
    fn blocks_when_offline_strict_or_without_consent() {
        let dir = temp_dir("guards");
        let payload = b"valid-binary";
        let digest = sha256_hex(payload);

        let offline = SidecarManager::new(&dir, true, true);
        assert!(matches!(
            offline.download_url(),
            Err(DownloadError::OfflineStrict)
        ));
        assert!(matches!(
            offline.install_verified_binary(payload, &digest),
            Err(DownloadError::OfflineStrict)
        ));

        let no_consent = SidecarManager::new(&dir, false, false);
        assert!(matches!(
            no_consent.checksums_url(),
            Err(DownloadError::ConsentRequired)
        ));
        assert!(matches!(
            no_consent.install_verified_binary(payload, &digest),
            Err(DownloadError::ConsentRequired)
        ));
        assert!(matches!(
            no_consent.rollback(),
            Err(DownloadError::NoBackupAvailable)
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn installs_verified_binary_rejects_bad_hash_and_rolls_back() {
        let dir = temp_dir("rollback");
        let mgr = SidecarManager::new(&dir, false, true).with_asset_name("yt-dlp_test");

        let v1 = b"yt-dlp-v1-binary";
        let v1_hash = sha256_hex(v1);
        let installed = mgr.install_verified_binary(v1, &v1_hash).unwrap();
        assert_eq!(fs::read(&installed).unwrap(), v1);

        // Tampered payload must fail without overwriting v1.
        let bad = mgr.install_verified_binary(b"tampered", &v1_hash);
        assert!(matches!(bad, Err(DownloadError::ChecksumMismatch { .. })));
        assert_eq!(fs::read(&installed).unwrap(), v1);

        // Upgrade to v2 creates backup of v1; rollback restores v1.
        let v2 = b"yt-dlp-v2-binary";
        let v2_hash = sha256_hex(v2);
        mgr.install_verified_binary(v2, &v2_hash).unwrap();
        assert_eq!(fs::read(&installed).unwrap(), v2);
        assert_eq!(fs::read(mgr.backup_path()).unwrap(), v1);

        mgr.rollback().unwrap();
        assert_eq!(fs::read(&installed).unwrap(), v1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_asset_traversal_empty_binary_and_malformed_checksum_manifest() {
        let dir = temp_dir("hardening");
        let traversal_mgr = SidecarManager::new(&dir, false, true).with_asset_name("../evil.exe");
        assert!(traversal_mgr.download_url().is_err());
        assert!(traversal_mgr
            .install_verified_binary(b"payload", &sha256_hex(b"payload"))
            .is_err());

        let mgr = SidecarManager::new(&dir, false, true).with_asset_name("yt-dlp_test");
        assert!(mgr.install_verified_binary(b"", &sha256_hex(b"")).is_err());

        let bad_manifest = "not-64-hex  yt-dlp.exe\n";
        assert!(matches!(
            parse_sha256_sum_for_asset(bad_manifest, "yt-dlp.exe"),
            Err(DownloadError::InvalidChecksumFormat(_))
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
