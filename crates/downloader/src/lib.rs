//! Safe downloader utilities and `yt-dlp` sidecar runner for Musictify.
//!
//! Enforces strict HTTPS YouTube URL validation, cross-platform filename sanitization,
//! SHA-256 verification, exponential backoff, and direct argv-only subprocess execution.

pub mod backoff;
pub mod checksum;
pub mod error;
pub mod sanitize;
pub mod sidecar;
pub mod validator;

pub use backoff::retry_delay_ms;
pub use checksum::verify_sha256;
pub use error::DownloadError;
pub use sanitize::sanitize_filename;
pub use sidecar::{run_yt_dlp, YtDlpArgs, YtDlpOutput};
pub use validator::validate_youtube_url;
