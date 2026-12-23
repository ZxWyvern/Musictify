//! Headless-safe audio engine implementing `rustune_core::traits::AudioPlayer`.
//!
//! Designed so unit tests and CI run without ALSA or physical soundcard
//! hardware while enforcing the exact command/state contract used by the
//! dedicated audio thread (strictly zero `tokio` dependencies).

use std::path::Path;

use rustune_core::error::{CoreError, CoreResult};
use rustune_core::traits::AudioPlayer;
use serde::{Deserialize, Serialize};

use crate::dsp::replay_gain_linear;
use crate::queue::QueueManager;

/// Control commands sent from UI/controller threads to the audio engine.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioCommand {
    Play,
    Pause,
    SeekMs(u64),
    SetVolume(f32),
    SetReplayGainDb(Option<f32>),
    Stop,
}

/// High-level playback lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// Audio container/codec formats supported by Rustune.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioFormat {
    Opus,
    Mp3,
    Flac,
    M4a,
    Ogg,
}

impl AudioFormat {
    /// Detects a supported format from a file extension (case-insensitive,
    /// with or without a leading `.`).
    pub fn from_extension(ext: &str) -> Option<Self> {
        let normalized = ext.trim().trim_start_matches('.').to_ascii_lowercase();
        match normalized.as_str() {
            "opus" | "webm" => Some(Self::Opus),
            "mp3" => Some(Self::Mp3),
            "flac" => Some(Self::Flac),
            "m4a" => Some(Self::M4a),
            "ogg" => Some(Self::Ogg),
            _ => None,
        }
    }

    /// Detects a supported format from a file path's extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|ext| ext.to_str())
            .and_then(Self::from_extension)
    }

    /// Canonical lowercase extension string without leading dot.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Opus => "opus",
            Self::Mp3 => "mp3",
            Self::Flac => "flac",
            Self::M4a => "m4a",
            Self::Ogg => "ogg",
        }
    }
}

/// Headless-safe audio engine state machine implementing `AudioPlayer`.
#[derive(Debug, Clone)]
pub struct AudioEngine {
    state: PlaybackState,
    current_path: Option<String>,
    current_format: Option<AudioFormat>,
    position_ms: u64,
    volume: f32,
    replay_gain_db: Option<f32>,
    pub queue: QueueManager,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    /// Creates a new stopped audio engine at 100% volume.
    pub fn new() -> Self {
        Self {
            state: PlaybackState::Stopped,
            current_path: None,
            current_format: None,
            position_ms: 0,
            volume: 1.0,
            replay_gain_db: None,
            queue: QueueManager::new(),
        }
    }

    /// Returns the current playback state.
    pub fn state(&self) -> PlaybackState {
        self.state
    }

    /// Returns the currently loaded track path, if any.
    pub fn current_path(&self) -> Option<&str> {
        self.current_path.as_deref()
    }

    /// Returns the detected format of the currently loaded track, if any.
    pub fn current_format(&self) -> Option<AudioFormat> {
        self.current_format
    }

    /// Returns the current volume in `[0.0, 1.0]`.
    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// Returns the configured ReplayGain adjustment in dB, if enabled.
    pub fn replay_gain_db(&self) -> Option<f32> {
        self.replay_gain_db
    }

    /// Returns the active linear ReplayGain scalar (`1.0` when disabled).
    pub fn replay_gain_linear(&self) -> f32 {
        match self.replay_gain_db {
            Some(db) => replay_gain_linear(db, None, true),
            None => 1.0,
        }
    }

    /// Sets or clears the ReplayGain adjustment in dB.
    pub fn set_replay_gain_db(&mut self, gain_db: Option<f32>) -> CoreResult<()> {
        if let Some(db) = gain_db {
            if !db.is_finite() {
                return Err(CoreError::InvalidInput(
                    "replay gain dB must be finite".to_string(),
                ));
            }
        }
        self.replay_gain_db = gain_db;
        Ok(())
    }

    /// Applies an [`AudioCommand`] to the engine state machine.
    pub fn apply(&mut self, command: AudioCommand) -> CoreResult<()> {
        match command {
            AudioCommand::Play => self.resume(),
            AudioCommand::Pause => self.pause(),
            AudioCommand::SeekMs(pos) => self.seek_ms(pos),
            AudioCommand::SetVolume(vol) => self.set_volume(vol),
            AudioCommand::SetReplayGainDb(gain_db) => self.set_replay_gain_db(gain_db),
            AudioCommand::Stop => self.stop(),
        }
    }
}

impl AudioPlayer for AudioEngine {
    fn play(&mut self, track_path: &str) -> CoreResult<()> {
        if track_path.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "track path cannot be empty".to_string(),
            ));
        }
        let format = AudioFormat::from_path(Path::new(track_path)).ok_or_else(|| {
            CoreError::AudioError(format!("unsupported audio format for path: {track_path}"))
        })?;
        self.current_path = Some(track_path.to_string());
        self.current_format = Some(format);
        self.position_ms = 0;
        self.state = PlaybackState::Playing;
        tracing::debug!(path = %track_path, format = format.as_str(), "playback started");
        Ok(())
    }

    fn pause(&mut self) -> CoreResult<()> {
        if self.state == PlaybackState::Playing {
            self.state = PlaybackState::Paused;
        }
        Ok(())
    }

    fn resume(&mut self) -> CoreResult<()> {
        if self.current_path.is_none() {
            return Err(CoreError::AudioError("no track loaded".to_string()));
        }
        self.state = PlaybackState::Playing;
        Ok(())
    }

    fn stop(&mut self) -> CoreResult<()> {
        self.state = PlaybackState::Stopped;
        self.position_ms = 0;
        Ok(())
    }

    fn seek_ms(&mut self, position_ms: u64) -> CoreResult<()> {
        if self.current_path.is_none() {
            return Err(CoreError::AudioError("no track loaded".to_string()));
        }
        self.position_ms = position_ms;
        Ok(())
    }

    fn set_volume(&mut self, volume: f32) -> CoreResult<()> {
        if !volume.is_finite() {
            return Err(CoreError::InvalidInput("volume must be finite".to_string()));
        }
        self.volume = volume.clamp(0.0, 1.0);
        Ok(())
    }

    fn position_ms(&self) -> u64 {
        self.position_ms
    }

    fn is_playing(&self) -> bool {
        self.state == PlaybackState::Playing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_formats_case_insensitively() {
        assert_eq!(
            AudioFormat::from_path(Path::new("song.opus")),
            Some(AudioFormat::Opus)
        );
        assert_eq!(
            AudioFormat::from_path(Path::new("song.MP3")),
            Some(AudioFormat::Mp3)
        );
        assert_eq!(
            AudioFormat::from_path(Path::new("dir/track.FlAc")),
            Some(AudioFormat::Flac)
        );
        assert_eq!(
            AudioFormat::from_path(Path::new("album/01.m4a")),
            Some(AudioFormat::M4a)
        );
        assert_eq!(
            AudioFormat::from_path(Path::new("loop.ogg")),
            Some(AudioFormat::Ogg)
        );
        assert_eq!(AudioFormat::from_path(Path::new("notes.txt")), None);
        assert_eq!(
            AudioFormat::from_extension(".OPUS"),
            Some(AudioFormat::Opus)
        );
    }

    #[test]
    fn engine_state_transitions_and_commands() {
        let mut engine = AudioEngine::new();
        assert_eq!(engine.state(), PlaybackState::Stopped);
        assert!(!engine.is_playing());
        assert!(engine.apply(AudioCommand::Play).is_err());

        engine.play("library/demo.opus").unwrap();
        assert_eq!(engine.state(), PlaybackState::Playing);
        assert_eq!(engine.current_format(), Some(AudioFormat::Opus));
        assert!(engine.is_playing());

        engine.apply(AudioCommand::SeekMs(42_500)).unwrap();
        assert_eq!(engine.position_ms(), 42_500);

        engine.apply(AudioCommand::Pause).unwrap();
        assert_eq!(engine.state(), PlaybackState::Paused);
        assert!(!engine.is_playing());

        engine.apply(AudioCommand::Play).unwrap();
        assert_eq!(engine.state(), PlaybackState::Playing);

        engine.apply(AudioCommand::SetVolume(1.5)).unwrap();
        assert!((engine.volume() - 1.0).abs() < f32::EPSILON);
        engine.apply(AudioCommand::SetVolume(-0.2)).unwrap();
        assert!((engine.volume() - 0.0).abs() < f32::EPSILON);
        assert!(engine.apply(AudioCommand::SetVolume(f32::NAN)).is_err());

        engine.apply(AudioCommand::Stop).unwrap();
        assert_eq!(engine.state(), PlaybackState::Stopped);
        assert_eq!(engine.position_ms(), 0);
    }

    #[test]
    fn rejects_empty_and_unsupported_paths() {
        let mut engine = AudioEngine::new();
        assert!(engine.play("   ").is_err());
        assert!(engine.play("video.mp4").is_err());
    }

    #[test]
    fn replay_gain_commands_update_linear_gain_and_validate() {
        let mut engine = AudioEngine::new();
        assert_eq!(engine.replay_gain_db(), None);
        assert_eq!(engine.replay_gain_linear(), 1.0);

        engine
            .apply(AudioCommand::SetReplayGainDb(Some(-6.0)))
            .unwrap();
        assert_eq!(engine.replay_gain_db(), Some(-6.0));
        assert!((engine.replay_gain_linear() - 0.501_187_2).abs() < 1.0e-4);

        engine.apply(AudioCommand::SetReplayGainDb(None)).unwrap();
        assert_eq!(engine.replay_gain_db(), None);
        assert_eq!(engine.replay_gain_linear(), 1.0);

        assert!(engine
            .apply(AudioCommand::SetReplayGainDb(Some(f32::NAN)))
            .is_err());
    }
}
