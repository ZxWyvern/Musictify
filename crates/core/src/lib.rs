//! Core domain models, error types, traits, and metadata normalizers for Musictify.
//!
//! This crate is intentionally free of UI, async runtime, database, audio, and
//! platform/network dependencies.

pub mod error;
pub mod model;
pub mod normalizer;
pub mod traits;

pub use error::{CoreError, CoreResult};
pub use model::{
    AppConfig, DownloadItem, DownloadStatus, PlayEvent, Playlist, PlaylistSource, RepeatMode,
    Track, UiThemeConfig,
};
pub use normalizer::{normalize_artist_name, split_artists};
pub use traits::{AudioPlayer, LibraryStore, MediaController, SecretStore};
