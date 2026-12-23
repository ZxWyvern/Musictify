use thiserror::Error;

/// Core error type shared across Musictify crates.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("item not found: {0}")]
    NotFound(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("OS keyring unavailable: {0}")]
    KeyringUnavailable(String),

    #[error("audio error: {0}")]
    AudioError(String),

    #[error("storage error: {0}")]
    StorageError(String),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Convenience result alias for `musictify-core`.
pub type CoreResult<T> = Result<T, CoreError>;
