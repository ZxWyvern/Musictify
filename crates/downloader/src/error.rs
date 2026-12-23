use thiserror::Error;

/// Errors produced by URL validation, filename sanitization, integrity verification,
/// sidecar management, download queue execution, or yt-dlp invocation.
#[derive(Debug, Error)]
pub enum DownloadError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),

    #[error("disallowed URL scheme `{0}`; only https is permitted")]
    DisallowedScheme(String),

    #[error("disallowed host `{0}`; only YouTube and YouTube Music hosts are permitted")]
    DisallowedHost(String),

    #[error("URL contains forbidden shell or control characters")]
    ForbiddenCharacters,

    #[error("invalid SHA-256 hex digest: {0}")]
    InvalidChecksumFormat(String),

    #[error("SHA-256 mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },

    #[error("checksum entry for asset `{0}` not found in SHA2-256SUMS")]
    ChecksumEntryNotFound(String),

    #[error("network action blocked because Offline Strict mode is enabled")]
    OfflineStrict,

    #[error("downloader consent disclaimer must be accepted before use")]
    ConsentRequired,

    #[error("no previous yt-dlp sidecar backup available for rollback")]
    NoBackupAvailable,

    #[error("download was cancelled")]
    Cancelled,

    #[error("yt-dlp execution failed: {0}")]
    ProcessIo(#[from] std::io::Error),

    #[error("yt-dlp exited with non-zero status ({code:?}): {stderr}")]
    ProcessFailed { code: Option<i32>, stderr: String },
}
