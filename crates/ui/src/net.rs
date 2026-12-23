//! Shared subprocess execution and bounded HTTPS `curl` helpers.
//!
//! Centralizes console-window suppression on Windows (`CREATE_NO_WINDOW`),
//! strict HTTPS-only `curl` arguments (including redirects), bounded stdout/stderr
//! pipe reading to prevent OOM on oversized responses, and symlink/reparse-point
//! checks.

use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Maximum stderr bytes buffered from a `curl` child process.
const MAX_CURL_STDERR_BYTES: usize = 64 * 1024;

/// Maximum characters kept from a sanitized subprocess error line.
const MAX_ERROR_LINE_CHARS: usize = 240;

/// Creates a child [`Command`] without flashing a console window on Windows.
#[cfg(windows)]
pub(crate) fn quiet_command(program: impl AsRef<OsStr>) -> Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Creates a child [`Command`].
#[cfg(not(windows))]
pub(crate) fn quiet_command(program: impl AsRef<OsStr>) -> Command {
    Command::new(program)
}

/// Returns `true` if `path` exists as a symlink or Windows reparse point/junction.
pub(crate) fn is_symlink_or_reparse(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// Returns the platform `curl` binary name.
pub(crate) fn curl_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    }
}

/// Builds strict HTTPS-only `curl` base arguments with timeout and size limit.
pub(crate) fn base_https_curl_args(timeout_secs: u64, max_filesize_bytes: usize) -> Vec<String> {
    vec![
        "--fail".to_string(),
        "--silent".to_string(),
        "--show-error".to_string(),
        "--location".to_string(),
        "--proto".to_string(),
        "=https".to_string(),
        "--proto-redir".to_string(),
        "=https".to_string(),
        "--max-time".to_string(),
        timeout_secs.to_string(),
        "--max-filesize".to_string(),
        max_filesize_bytes.to_string(),
    ]
}

/// Reads from `reader` up to `max_bytes` bytes, returning `Err(())` if more than
/// `max_bytes` are available (to prevent unbounded memory buffering).
fn read_bounded<R: Read>(reader: R, max_bytes: usize) -> Result<Vec<u8>, std::io::Error> {
    let cap = max_bytes.saturating_add(1);
    let mut buf = Vec::new();
    let mut limited = reader.take(cap as u64);
    limited.read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("response exceeded {max_bytes} byte limit"),
        ));
    }
    Ok(buf)
}

/// Sanitizes the last non-empty stderr line into a bounded single-line string.
pub(crate) fn sanitize_error_line(raw: &[u8], fallback: &str) -> String {
    let lossy = String::from_utf8_lossy(raw);
    let line = lossy
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(fallback);
    let cleaned: String = line
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_ERROR_LINE_CHARS)
        .collect();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

/// Runs `curl` with `args` and returns bounded stdout bytes (up to `max_stdout_bytes`).
///
/// # Errors
/// Returns an error if spawning `curl` fails, the response exceeds
/// `max_stdout_bytes`, or `curl` exits with a non-zero status.
pub(crate) fn run_curl_bounded(
    args: &[String],
    max_stdout_bytes: usize,
) -> Result<Vec<u8>, String> {
    let curl_bin = curl_binary_name();
    let mut child = quiet_command(curl_bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("Could not run {curl_bin}: {err}"))?;

    let stderr_handle = child
        .stderr
        .take()
        .map(|stderr| thread::spawn(move || read_bounded(stderr, MAX_CURL_STDERR_BYTES)));

    let stdout_res = match child.stdout.take() {
        Some(stdout) => read_bounded(stdout, max_stdout_bytes),
        None => Ok(Vec::new()),
    };

    if stdout_res.is_err() {
        let _ = child.kill();
    }

    let status = child
        .wait()
        .map_err(|err| format!("Could not wait for {curl_bin}: {err}"))?;
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .and_then(Result::ok)
        .unwrap_or_default();

    let stdout_bytes = stdout_res.map_err(|err| format!("HTTPS fetch failed: {err}"))?;
    if !status.success() {
        let msg = sanitize_error_line(&stderr_bytes, "request failed");
        return Err(format!("HTTPS request failed: {msg}"));
    }

    Ok(stdout_bytes)
}

/// Downloads an HTTPS `url` directly into `dest` using `curl`, enforcing
/// HTTPS-only redirects, `timeout_secs`, and `max_bytes`.
///
/// # Errors
/// Returns an error if `dest` is a symlink/reparse point, `curl` fails to run,
/// or the download fails / exceeds `max_bytes`.
pub(crate) fn download_https_to_file_bounded(
    url: &str,
    dest: &Path,
    timeout_secs: u64,
    max_bytes: usize,
) -> Result<(), String> {
    if is_symlink_or_reparse(dest) {
        return Err(format!(
            "Refusing to write download to symlink/reparse path {}",
            dest.display()
        ));
    }

    let curl_bin = curl_binary_name();
    let mut args = base_https_curl_args(timeout_secs, max_bytes);
    args.extend([
        "--output".to_string(),
        dest.to_string_lossy().into_owned(),
        "--".to_string(),
        url.to_string(),
    ]);

    let mut child = quiet_command(curl_bin)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("Could not run {curl_bin}: {err}"))?;

    let stderr_bytes = child
        .stderr
        .take()
        .and_then(|stderr| read_bounded(stderr, MAX_CURL_STDERR_BYTES).ok())
        .unwrap_or_default();

    let status = child
        .wait()
        .map_err(|err| format!("Could not wait for {curl_bin}: {err}"))?;

    if !status.success() {
        let msg = sanitize_error_line(&stderr_bytes, "download failed");
        return Err(format!("Download failed for {url}: {msg}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn read_bounded_accepts_exact_limit_and_rejects_oversize() {
        let ok = read_bounded(Cursor::new(vec![b'a'; 16]), 16).expect("exact limit should fit");
        assert_eq!(ok.len(), 16);

        let err = read_bounded(Cursor::new(vec![b'a'; 17]), 16)
            .expect_err("payload over limit must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn sanitize_error_line_strips_controls_and_truncates() {
        let raw = format!("first\n\x1b[31mERROR: {}\x00\r\n", "x".repeat(400));
        let clean = sanitize_error_line(raw.as_bytes(), "fallback");
        assert!(!clean.contains('\x1b'));
        assert!(!clean.contains('\0'));
        assert!(clean.chars().count() <= MAX_ERROR_LINE_CHARS);
        assert_eq!(sanitize_error_line(b"   \n\t ", "fallback"), "fallback");
    }

    #[test]
    fn base_https_curl_args_enforces_https_redirects_and_size_limit() {
        let args = base_https_curl_args(12, 2_097_152);
        assert!(args.windows(2).any(|w| w == ["--proto", "=https"]));
        assert!(args.windows(2).any(|w| w == ["--proto-redir", "=https"]));
        assert!(args.windows(2).any(|w| w == ["--max-filesize", "2097152"]));
    }
}
