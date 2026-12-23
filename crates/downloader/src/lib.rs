//! Safe downloader utilities, `yt-dlp` sidecar manager, and bounded queue worker for Rustune.
//!
//! Enforces strict HTTPS YouTube URL validation, cross-platform filename sanitization,
//! SHA-256 verification with rollback, exponential backoff, 3-parallel deduplicated
//! queue execution, and direct argv-only subprocess execution.

pub mod backoff;
pub mod checksum;
pub mod error;
pub mod manager;
pub mod queue;
pub mod sanitize;
pub mod sidecar;
pub mod validator;

pub use backoff::retry_delay_ms;
pub use checksum::verify_sha256;
pub use error::DownloadError;
pub use manager::{
    parse_sha256_sum_for_asset, platform_asset_name, SidecarManager, OFFICIAL_RELEASES_BASE,
};
pub use queue::{
    extract_yt_video_id, jitter_delay_ms, DownloadExecutor, DownloadJobResult, DownloadQueueWorker,
    QueueConfig, QueuedDownload, JITTER_PLAYLIST_THRESHOLD, MAX_CONCURRENT_DOWNLOADS,
};
pub use sanitize::sanitize_filename;
pub use sidecar::{
    run_yt_dlp, run_yt_dlp_with_timeout, YtDlpArgs, YtDlpOutput, DEFAULT_YTDLP_TIMEOUT,
    MAX_SUBPROCESS_OUTPUT_BYTES,
};
pub use validator::validate_youtube_url;
