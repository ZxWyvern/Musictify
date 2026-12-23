use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::error::DownloadError;
use crate::sanitize::sanitize_filename;
use crate::validator::validate_youtube_url;

/// Safe argument builder for invoking the user-supplied `yt-dlp` sidecar binary.
///
/// Arguments are ALWAYS passed directly as an argv slice to `tokio::process::Command`
/// without involving any shell interpreter.
#[derive(Debug, Clone)]
pub struct YtDlpArgs {
    url: String,
    output_dir: PathBuf,
    filename_stem: Option<String>,
    audio_format: String,
    embed_metadata: bool,
}

impl YtDlpArgs {
    /// Creates a validated argument builder for the given YouTube URL and output directory.
    pub fn new(raw_url: &str, output_dir: impl Into<PathBuf>) -> Result<Self, DownloadError> {
        let validated = validate_youtube_url(raw_url)?;
        Ok(Self {
            url: validated.to_string(),
            output_dir: output_dir.into(),
            filename_stem: None,
            audio_format: "opus".to_string(),
            embed_metadata: true,
        })
    }

    /// Sets a sanitized filename stem (extension is appended by yt-dlp).
    pub fn with_filename_stem(mut self, stem: &str) -> Self {
        self.filename_stem = Some(sanitize_filename(stem));
        self
    }

    /// Sets the target audio format (e.g. `opus`, `mp3`, `flac`, `m4a`).
    pub fn with_audio_format(mut self, format: &str) -> Self {
        let clean: String = format
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(16)
            .collect::<String>()
            .to_ascii_lowercase();
        if !clean.is_empty() {
            self.audio_format = clean;
        }
        self
    }

    /// Enables or disables embedding tags/metadata.
    pub fn with_embed_metadata(mut self, embed: bool) -> Self {
        self.embed_metadata = embed;
        self
    }

    /// Builds the argv list to pass directly to `Command::args`.
    pub fn build(&self) -> Vec<String> {
        let output_template = match &self.filename_stem {
            Some(stem) => {
                // Escape `%` so untrusted stems cannot expand yt-dlp output templates.
                let escaped_stem = stem.replace('%', "%%");
                self.output_dir
                    .join(format!("{escaped_stem}.%(ext)s"))
                    .to_string_lossy()
                    .into_owned()
            }
            None => self
                .output_dir
                .join("%(title).100s.%(ext)s")
                .to_string_lossy()
                .into_owned(),
        };

        let mut args = vec![
            "--no-playlist".to_string(),
            "--no-warnings".to_string(),
            "--extract-audio".to_string(),
            "--audio-format".to_string(),
            self.audio_format.clone(),
            "--audio-quality".to_string(),
            "0".to_string(),
            "--output".to_string(),
            output_template,
        ];

        if self.embed_metadata {
            args.push("--embed-metadata".to_string());
        }

        // End of options sentinel prevents a URL from ever being parsed as a flag.
        args.push("--".to_string());
        args.push(self.url.clone());
        args
    }
}

/// Output captured from a `yt-dlp` sidecar execution.
#[derive(Debug, Clone)]
pub struct YtDlpOutput {
    pub stdout: String,
    pub stderr: String,
}

/// Windows process creation flag that suppresses console windows for child
/// processes spawned by the GUI binary.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
fn quiet_command(binary: &Path) -> Command {
    let mut cmd = Command::new(binary);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(not(windows))]
fn quiet_command(binary: &Path) -> Command {
    Command::new(binary)
}

/// Default per-invocation timeout for `yt-dlp` subprocesses (5 minutes).
pub const DEFAULT_YTDLP_TIMEOUT: Duration = Duration::from_secs(300);

/// Maximum bytes retained per subprocess output stream (`stdout` and `stderr`
/// independently) before remaining bytes are drained and discarded.
pub const MAX_SUBPROCESS_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

const STREAM_READ_CHUNK_BYTES: usize = 8 * 1024;

/// Runs the `yt-dlp` binary directly with argv execution (no shell) and a
/// bounded timeout, killing the child process if it stalls.
pub async fn run_yt_dlp(binary: &Path, args: &YtDlpArgs) -> Result<YtDlpOutput, DownloadError> {
    run_yt_dlp_with_timeout(binary, args, DEFAULT_YTDLP_TIMEOUT).await
}

/// Runs `yt-dlp` with an explicit execution timeout and bounded stream capture.
pub async fn run_yt_dlp_with_timeout(
    binary: &Path,
    args: &YtDlpArgs,
    timeout: Duration,
) -> Result<YtDlpOutput, DownloadError> {
    let argv = args.build();
    let mut cmd = quiet_command(binary);
    cmd.args(&argv);
    run_command_bounded(cmd, timeout, MAX_SUBPROCESS_OUTPUT_BYTES).await
}

async fn run_command_bounded(
    mut cmd: Command,
    timeout: Duration,
    max_output_bytes: usize,
) -> Result<YtDlpOutput, DownloadError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn()?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let run_future = async {
        tokio::try_join!(
            read_bounded_stream(stdout_pipe, max_output_bytes),
            read_bounded_stream(stderr_pipe, max_output_bytes),
            child.wait(),
        )
    };

    let ((stdout_bytes, stdout_truncated), (stderr_bytes, stderr_truncated), status) =
        match tokio::time::timeout(timeout, run_future).await {
            Ok(Ok(parts)) => parts,
            Ok(Err(err)) => {
                let _ = child.kill().await;
                return Err(DownloadError::ProcessIo(err));
            }
            Err(_) => {
                // Ensure the timed-out child is terminated and reaped before returning.
                let _ = child.kill().await;
                let timeout_label = if timeout.as_secs() > 0 {
                    format!("{}s", timeout.as_secs())
                } else {
                    format!("{}ms", timeout.as_millis())
                };
                return Err(DownloadError::ProcessFailed {
                    code: None,
                    stderr: format!("yt-dlp timed out after {timeout_label}"),
                });
            }
        };

    let stdout = bytes_to_bounded_string(&stdout_bytes, stdout_truncated);
    let stderr = bytes_to_bounded_string(&stderr_bytes, stderr_truncated);

    if !status.success() {
        return Err(DownloadError::ProcessFailed {
            code: status.code(),
            stderr,
        });
    }

    Ok(YtDlpOutput { stdout, stderr })
}

async fn read_chunk<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    buf: &mut [u8],
) -> std::io::Result<usize> {
    std::future::poll_fn(|cx| {
        let mut read_buf = tokio::io::ReadBuf::new(buf);
        match std::pin::Pin::new(&mut *reader).poll_read(cx, &mut read_buf) {
            std::task::Poll::Ready(Ok(())) => std::task::Poll::Ready(Ok(read_buf.filled().len())),
            std::task::Poll::Ready(Err(err)) => std::task::Poll::Ready(Err(err)),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    })
    .await
}

/// Reads up to `max_bytes` from `reader` and drains any remaining bytes to EOF so
/// the child process never blocks or aborts with a broken pipe.
async fn read_bounded_stream<R>(
    reader: Option<R>,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), std::io::Error>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return Ok((Vec::new(), false));
    };

    let mut captured = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; STREAM_READ_CHUNK_BYTES];

    loop {
        let n = read_chunk(&mut reader, &mut chunk).await?;
        if n == 0 {
            break;
        }
        if captured.len() < max_bytes {
            let remaining = max_bytes - captured.len();
            let to_copy = n.min(remaining);
            captured.extend_from_slice(&chunk[..to_copy]);
            if to_copy < n {
                truncated = true;
            }
        } else {
            truncated = true;
        }
    }

    Ok((captured, truncated))
}

fn bytes_to_bounded_string(bytes: &[u8], truncated: bool) -> String {
    let slice = if truncated {
        trim_incomplete_utf8_tail(bytes)
    } else {
        bytes
    };
    String::from_utf8_lossy(slice).into_owned()
}

/// Trims an incomplete trailing multi-byte UTF-8 sequence created by cutting a
/// stream at an arbitrary byte limit.
fn trim_incomplete_utf8_tail(bytes: &[u8]) -> &[u8] {
    if bytes.is_empty() {
        return bytes;
    }

    let mut i = bytes.len();
    let min_start = bytes.len().saturating_sub(3);
    while i > min_start && (bytes[i - 1] & 0b1100_0000) == 0b1000_0000 {
        i -= 1;
    }

    if i == 0 {
        return bytes;
    }

    let lead = bytes[i - 1];
    let expected_len = if lead < 0x80 {
        1
    } else if (lead & 0b1110_0000) == 0b1100_0000 {
        2
    } else if (lead & 0b1111_0000) == 0b1110_0000 {
        3
    } else if (lead & 0b1111_1000) == 0b1111_0000 {
        4
    } else {
        return bytes;
    };

    let present_len = bytes.len() - (i - 1);
    if present_len < expected_len {
        &bytes[..i - 1]
    } else {
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rustune_sidecar_exec_{name}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(windows)]
    fn write_stub_script(dir: &Path, name: &str, body_windows: &str, _body_unix: &str) -> PathBuf {
        let path = dir.join(format!("{name}.cmd"));
        std::fs::write(&path, format!("@echo off\r\n{body_windows}\r\n")).unwrap();
        path
    }

    #[cfg(unix)]
    fn write_stub_script(dir: &Path, name: &str, _body_windows: &str, body_unix: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(format!("{name}.sh"));
        std::fs::write(&path, format!("#!/bin/sh\n{body_unix}\n")).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[test]
    fn builds_safe_argv_with_end_of_options_sentinel() {
        let builder = YtDlpArgs::new(
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "/tmp/music",
        )
        .unwrap()
        .with_filename_stem("../../CON.track%(title)s")
        .with_audio_format("opus");

        let argv = builder.build();
        let sentinel_idx = argv.iter().position(|a| a == "--").unwrap();
        assert_eq!(
            argv[sentinel_idx + 1],
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
        );
        assert!(argv.iter().all(|a| !a.contains("..")));
        let out_idx = argv.iter().position(|a| a == "--output").unwrap();
        assert!(argv[out_idx + 1].contains("%%(title)s"));
    }

    #[test]
    fn rejects_injection_at_builder_construction() {
        let res = YtDlpArgs::new("https://music.youtube.com/watch?v=a;id", "/tmp/music");
        assert!(res.is_err());
    }

    #[test]
    fn trims_incomplete_utf8_tail_on_truncation() {
        let s = "abc🦀";
        let bytes = s.as_bytes();
        assert_eq!(bytes.len(), 7);
        assert_eq!(bytes_to_bounded_string(&bytes[..4], true), "abc");
        assert_eq!(bytes_to_bounded_string(&bytes[..5], true), "abc");
        assert_eq!(bytes_to_bounded_string(&bytes[..6], true), "abc");
        assert_eq!(bytes_to_bounded_string(&bytes[..7], true), "abc🦀");
    }

    #[tokio::test]
    async fn bounded_stream_reader_caps_memory_and_drains_reader_to_eof() {
        use std::pin::Pin;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use std::task::{Context, Poll};

        struct ChunkedReader {
            remaining: usize,
            chunk_size: usize,
            total_read: Arc<AtomicUsize>,
        }

        impl tokio::io::AsyncRead for ChunkedReader {
            fn poll_read(
                mut self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
                buf: &mut tokio::io::ReadBuf<'_>,
            ) -> Poll<std::io::Result<()>> {
                if self.remaining == 0 {
                    return Poll::Ready(Ok(()));
                }
                let to_write = self.remaining.min(self.chunk_size).min(buf.remaining());
                let chunk = vec![b'x'; to_write];
                buf.put_slice(&chunk);
                self.remaining -= to_write;
                self.total_read.fetch_add(to_write, Ordering::Relaxed);
                Poll::Ready(Ok(()))
            }
        }

        let total_payload = 32 * 1024;
        let total_read = Arc::new(AtomicUsize::new(0));
        let reader = ChunkedReader {
            remaining: total_payload,
            chunk_size: 17,
            total_read: Arc::clone(&total_read),
        };

        let (captured, truncated) = read_bounded_stream(Some(reader), 256).await.unwrap();

        assert_eq!(total_read.load(Ordering::Relaxed), total_payload);
        assert!(truncated);
        assert_eq!(captured.len(), 256);
        assert!(captured.iter().all(|&b| b == b'x'));
    }

    #[tokio::test]
    async fn run_yt_dlp_with_timeout_captures_output_and_handles_exit_failure() {
        let dir = temp_dir("exit");
        let args = YtDlpArgs::new("https://music.youtube.com/watch?v=dQw4w9WgXcQ", &dir).unwrap();

        let ok_bin = write_stub_script(
            &dir,
            "ok",
            "echo ok-stdout\r\necho ok-stderr 1>&2\r\nexit /b 0",
            "echo ok-stdout\necho ok-stderr >&2\nexit 0",
        );
        let out = run_yt_dlp_with_timeout(&ok_bin, &args, Duration::from_secs(30))
            .await
            .unwrap();
        assert!(out.stdout.contains("ok-stdout"));
        assert!(out.stderr.contains("ok-stderr"));

        let err_bin = write_stub_script(
            &dir,
            "fail",
            "echo bad-stderr 1>&2\r\nexit /b 7",
            "echo bad-stderr >&2\nexit 7",
        );
        let err = run_yt_dlp_with_timeout(&err_bin, &args, Duration::from_secs(30))
            .await
            .unwrap_err();
        match err {
            DownloadError::ProcessFailed { code, stderr } => {
                assert_eq!(code, Some(7));
                assert!(stderr.contains("bad-stderr"));
            }
            other => panic!("unexpected error variant: {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_command_bounded_truncates_large_concurrent_stdout_and_stderr() {
        const TEST_OUTPUT_CAP: usize = 64 * 1024;
        const TEST_INPUT_SIZE: usize = 128 * 1024;

        let dir = temp_dir("bounded");
        std::fs::write(dir.join("stdout.txt"), vec![b'a'; TEST_INPUT_SIZE]).unwrap();
        std::fs::write(dir.join("stderr.txt"), vec![b'e'; TEST_INPUT_SIZE]).unwrap();

        #[cfg(windows)]
        let cmd = {
            let mut c = quiet_command(Path::new("cmd.exe"));
            c.current_dir(&dir)
                .args(["/C", "type stdout.txt & type stderr.txt 1>&2"]);
            c
        };
        #[cfg(unix)]
        let cmd = {
            let mut c = quiet_command(Path::new("sh"));
            c.current_dir(&dir)
                .args(["-c", "cat stdout.txt & cat stderr.txt >&2; wait"]);
            c
        };

        let out = run_command_bounded(cmd, Duration::from_secs(30), TEST_OUTPUT_CAP)
            .await
            .unwrap();

        assert_eq!(out.stdout.len(), TEST_OUTPUT_CAP);
        assert_eq!(out.stderr.len(), TEST_OUTPUT_CAP);
        assert!(out.stdout.bytes().all(|b| b == b'a'));
        assert!(out.stderr.bytes().all(|b| b == b'e'));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_yt_dlp_with_timeout_kills_stalled_subprocess_on_timeout() {
        #[cfg(windows)]
        let cmd = {
            let mut c = quiet_command(Path::new("ping.exe"));
            c.args(["-n", "20", "127.0.0.1"]);
            c
        };
        #[cfg(unix)]
        let cmd = {
            let mut c = quiet_command(Path::new("sh"));
            c.args(["-c", "exec sleep 20"]);
            c
        };

        let start = std::time::Instant::now();
        let err = run_command_bounded(cmd, Duration::from_millis(100), MAX_SUBPROCESS_OUTPUT_BYTES)
            .await
            .unwrap_err();
        let elapsed = start.elapsed();

        assert!(
            elapsed < Duration::from_secs(8),
            "timeout took too long: {elapsed:?}"
        );
        match err {
            DownloadError::ProcessFailed { code, stderr } => {
                assert_eq!(code, None);
                assert!(stderr.contains("timed out"));
            }
            other => panic!("unexpected error variant: {other:?}"),
        }

        // Also exercise run_yt_dlp_with_timeout directly against a stub script
        // without spawning an orphan grandchild process.
        let dir = temp_dir("timeout");
        let slow_bin = write_stub_script(&dir, "slow", ":loop\r\ngoto loop", "exec sleep 20");
        let args = YtDlpArgs::new("https://music.youtube.com/watch?v=dQw4w9WgXcQ", &dir).unwrap();
        let err = run_yt_dlp_with_timeout(&slow_bin, &args, Duration::from_millis(100))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            DownloadError::ProcessFailed { code: None, .. }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
