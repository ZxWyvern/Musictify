use thiserror::Error;

/// Errors produced by SQLite storage, migrations, or library scanning.
#[derive(Debug, Error)]
pub enum LibraryError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("migration v{version} failed: {message}")]
    Migration { version: u32, message: String },

    #[error("core error: {0}")]
    Core(#[from] rustune_core::CoreError),

    #[error("invalid path: {0}")]
    InvalidPath(String),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}
