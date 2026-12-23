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
            Some(stem) => self
                .output_dir
                .join(format!("{stem}.%(ext)s"))
                .to_string_lossy()
                .into_owned(),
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

/// Runs the `yt-dlp` binary directly with argv execution (no shell) and a
/// bounded timeout, killing the child process if it stalls.
pub async fn run_yt_dlp(binary: &Path, args: &YtDlpArgs) -> Result<YtDlpOutput, DownloadError> {
    run_yt_dlp_with_timeout(binary, args, DEFAULT_YTDLP_TIMEOUT).await
}

/// Runs `yt-dlp` with an explicit execution timeout.
pub async fn run_yt_dlp_with_timeout(
    binary: &Path,
    args: &YtDlpArgs,
    timeout: Duration,
) -> Result<YtDlpOutput, DownloadError> {
    let argv = args.build();
    let mut cmd = quiet_command(binary);
    cmd.args(&argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let child = cmd.spawn()?;
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| DownloadError::ProcessFailed {
            code: None,
            stderr: format!("yt-dlp timed out after {}s", timeout.as_secs()),
        })??;

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();

    if !output.status.success() {
        return Err(DownloadError::ProcessFailed {
            code: output.status.code(),
            stderr,
        });
    }

    Ok(YtDlpOutput { stdout, stderr })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_safe_argv_with_end_of_options_sentinel() {
        let builder = YtDlpArgs::new(
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "/tmp/music",
        )
        .unwrap()
        .with_filename_stem("../../CON.track")
        .with_audio_format("opus");

        let argv = builder.build();
        let sentinel_idx = argv.iter().position(|a| a == "--").unwrap();
        assert_eq!(
            argv[sentinel_idx + 1],
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
        );
        assert!(argv.iter().all(|a| !a.contains("..")));
    }

    #[test]
    fn rejects_injection_at_builder_construction() {
        let res = YtDlpArgs::new("https://music.youtube.com/watch?v=a;id", "/tmp/music");
        assert!(res.is_err());
    }
}
