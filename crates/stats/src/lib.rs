//! Listening analytics, scrobble validation, and Smart Shuffle for Musictify.

pub mod scrobble;
pub mod shuffle;
pub mod summary;

pub use scrobble::is_valid_scrobble;
pub use shuffle::{smart_shuffle, SmartShuffleConfig};
pub use summary::{compute_summary, top_tracks, ListeningSummary, PeriodStats, TrackPlayCount};
