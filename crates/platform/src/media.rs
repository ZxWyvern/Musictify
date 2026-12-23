//! OS media transport controller hooks (SMTC on Windows, MPRIS on Linux)
//! and system tray state representation.

use rustune_core::error::CoreResult;
use rustune_core::model::Track;
use rustune_core::traits::MediaController;
use serde::{Deserialize, Serialize};

/// Current presentation state for the system tray icon/menu.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TrayState {
    pub visible: bool,
    pub is_playing: bool,
    pub current_title: Option<String>,
    pub current_artist: Option<String>,
}

impl TrayState {
    /// Updates the displayed track metadata.
    pub fn set_track(&mut self, track: Option<&Track>) {
        self.current_title = track.map(|t| t.title.clone());
        self.current_artist = track.map(|t| t.artist.clone());
    }

    /// Updates playback indicator state.
    pub fn set_playing(&mut self, playing: bool) {
        self.is_playing = playing;
    }
}

/// No-op [`MediaController`] for headless environments and CI.
///
/// Platform-specific backends (Windows SMTC / Linux MPRIS) plug into this
/// same trait boundary without leaking OS types into core or audio crates.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopMediaController;

impl NoopMediaController {
    /// Creates a new no-op media controller.
    pub fn new() -> Self {
        Self
    }
}

impl MediaController for NoopMediaController {
    fn set_metadata(&self, track: Option<&Track>) -> CoreResult<()> {
        tracing::trace!(
            has_track = track.is_some(),
            "NoopMediaController::set_metadata"
        );
        Ok(())
    }

    fn set_playing(&self, playing: bool) -> CoreResult<()> {
        tracing::trace!(playing, "NoopMediaController::set_playing");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_media_controller_succeeds() {
        let controller = NoopMediaController::new();
        assert!(controller.set_metadata(None).is_ok());
        assert!(controller.set_playing(true).is_ok());
        assert!(controller.set_playing(false).is_ok());
    }

    #[test]
    fn tray_state_updates_from_track() {
        let track = Track {
            id: "t1".to_string(),
            title: "Dawn Chorus".to_string(),
            artist: "Boards of Canada".to_string(),
            artists: vec!["Boards of Canada".to_string()],
            album: None,
            genre: None,
            file_path: "boc/dawn.flac".to_string(),
            duration_ms: 235_000,
            file_size_bytes: 0,
            modified_at_ms: 0,
            format: "flac".to_string(),
            content_hash: None,
            added_at_ms: 0,
        };
        let mut tray = TrayState::default();
        tray.set_track(Some(&track));
        tray.set_playing(true);
        assert_eq!(tray.current_title.as_deref(), Some("Dawn Chorus"));
        assert_eq!(tray.current_artist.as_deref(), Some("Boards of Canada"));
        assert!(tray.is_playing);

        tray.set_track(None);
        tray.set_playing(false);
        assert_eq!(tray.current_title, None);
        assert!(!tray.is_playing);
    }
}
