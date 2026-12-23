//! Background task spawners, playback orchestration, and ambient color helpers.

use std::fs;
use std::path::Path;

use iced::Task;
use rustune_audio::PlaybackCommand;
use rustune_core::{PlayEvent, RepeatMode};
use rustune_stats::is_valid_scrobble;

use crate::gui_helpers::now_epoch_ms;
use crate::lyrics;
use crate::net::is_symlink_or_reparse;
use crate::settings;
use crate::theme::extract_dominant_color_encoded;
use crate::updater;

use super::{Message, RustuneApp};

const MAX_CONCURRENT_LYRICS_FETCHES: usize = 4;
const MAX_COVER_SIDECAR_BYTES: u64 = 16 * 1024 * 1024;

impl RustuneApp {
    pub(super) fn spawn_update_check_task(&self) -> Task<Message> {
        let offline_strict = self.offline_strict;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || updater::check_for_app_update(offline_strict))
                    .await
                    .unwrap_or_else(|err| Err(format!("Update check task failed: {err}")))
            },
            Message::AppUpdateChecked,
        )
    }

    pub(super) fn sync_ambient_color_for_current_track(&mut self) -> Task<Message> {
        let Some(idx) = self.current_index else {
            self.ambient_bg.set_target_hex(&self.sleeve_hex(0));
            return Task::none();
        };
        let Some(track) = self.tracks.get(idx).cloned() else {
            return Task::none();
        };

        if let Some(cached_hex) = self.ambient_color_cache.get(&track.id).cloned() {
            self.ambient_bg.set_target_hex(&cached_hex);
            return Task::none();
        }

        // Seed smoothly with the deterministic sleeve palette while checking cover art on disk.
        self.ambient_bg.set_target_hex(&self.sleeve_hex(idx));

        let Some(audio_path) = self.resolve_track_path(&track.file_path) else {
            return Task::none();
        };
        let track_id = track.id;

        Task::perform(
            async move {
                let hex = tokio::task::spawn_blocking(move || {
                    extract_sidecar_cover_dominant_color(&audio_path)
                })
                .await
                .ok()
                .flatten();
                (track_id, hex)
            },
            |(id, hex)| Message::AmbientColorExtracted(id, hex),
        )
    }

    pub(super) fn sync_lyrics_for_current_track(&mut self, force_refresh: bool) -> Task<Message> {
        let Some(track) = self.current_track().cloned() else {
            self.active_lyrics = None;
            self.lyrics_error = None;
            self.last_lyrics_line_idx = None;
            return Task::none();
        };

        if !force_refresh
            && self
                .active_lyrics
                .as_ref()
                .is_some_and(|l| l.track_id == track.id)
        {
            return Task::none();
        }

        self.fetch_lyrics_for_track(track, force_refresh, true)
    }

    pub(super) fn fetch_lyrics_for_track_id(
        &mut self,
        track_id: &str,
        force_refresh: bool,
    ) -> Task<Message> {
        let Some(track) = self
            .tracks
            .iter()
            .find(|t| t.id == track_id)
            .cloned()
            .or_else(|| self.library_tracks_by_id.get(track_id).cloned())
        else {
            return Task::none();
        };

        let is_current = self.current_track().is_some_and(|t| t.id == track.id);
        self.fetch_lyrics_for_track(track, force_refresh, is_current)
    }

    fn fetch_lyrics_for_track(
        &mut self,
        track: rustune_core::Track,
        force_refresh: bool,
        is_current: bool,
    ) -> Task<Message> {
        if !force_refresh {
            if let Ok(Some(cached)) = self.db.get_track_lyrics(&track.id) {
                if cached.synced_lrc.is_some() || cached.plain_lyrics.is_some() {
                    self.cached_lyrics_track_ids.insert(track.id.clone());
                    self.failed_lyrics_track_ids.remove(&track.id);
                    if is_current {
                        self.active_lyrics = Some(lyrics::build_lyrics_data(
                            track.id,
                            cached.synced_lrc.as_deref(),
                            cached.plain_lyrics.as_deref(),
                            format!("{} (cached)", cached.source),
                        ));
                        self.lyrics_error = None;
                        self.last_lyrics_line_idx = None;
                    }
                    return Task::none();
                }
            }

            let roots = settings::collect_roots(&self.settings_snapshot());
            if let Some(audio_path) = settings::resolve_track_path(&track.file_path, &roots) {
                if let Some(local) = lyrics::load_sidecar_lrc(&audio_path) {
                    let _ = self.db.upsert_track_lyrics(
                        &track.id,
                        local.synced_lrc.as_deref(),
                        local.plain_lyrics.as_deref(),
                        &local.source,
                        now_epoch_ms(),
                    );
                    self.cached_lyrics_track_ids.insert(track.id.clone());
                    self.failed_lyrics_track_ids.remove(&track.id);
                    if is_current {
                        self.active_lyrics = Some(lyrics::build_lyrics_data(
                            track.id,
                            local.synced_lrc.as_deref(),
                            local.plain_lyrics.as_deref(),
                            local.source,
                        ));
                        self.lyrics_error = None;
                        self.last_lyrics_line_idx = None;
                    }
                    return Task::none();
                }
            }
        }

        if self.offline_strict {
            if !self.cached_lyrics_track_ids.contains(&track.id) {
                self.record_failed_lyrics(track.id.clone());
            }
            if is_current {
                if !force_refresh {
                    self.active_lyrics = None;
                }
                self.lyrics_error = Some(
                    "Lyrics not cached yet. Switch to Online to download automatically."
                        .to_string(),
                );
                self.last_lyrics_line_idx = None;
            }
            self.status_message = format!(
                "Failed to fetch lyrics for \"{}\": Offline strict is enabled.",
                track.title
            );
            return Task::none();
        }

        if self.lyrics_fetching_track_ids.contains(&track.id) {
            return Task::none();
        }
        if self.lyrics_fetching_track_ids.len() >= MAX_CONCURRENT_LYRICS_FETCHES {
            self.status_message =
                "Lyrics queue busy (max 4 concurrent downloads); try again shortly.".to_string();
            return Task::none();
        }

        self.lyrics_fetching_track_ids.insert(track.id.clone());
        self.failed_lyrics_track_ids.remove(&track.id);
        self.status_message = format!("Downloading lyrics for \"{}\"...", track.title);
        if is_current {
            self.lyrics_error = None;
            self.last_lyrics_line_idx = None;
            if force_refresh {
                self.active_lyrics = None;
            }
        }

        let track_id = track.id.clone();
        Task::perform(
            async move {
                let res =
                    tokio::task::spawn_blocking(move || lyrics::fetch_lrclib_lyrics(&track, false))
                        .await
                        .unwrap_or_else(|err| Err(format!("Lyrics task failed: {err}")));
                (track_id, res)
            },
            |(id, res)| Message::LyricsFetched(id, res),
        )
    }

    pub(super) fn play_track_file(&mut self, file_path: &str, title: &str) -> bool {
        let Some(resolved) = self.resolve_track_path(file_path) else {
            let message = format!("Could not find audio file for \"{title}\": {file_path}");
            tracing::warn!(file_path, title, "track file missing on disk");
            self.last_playback_error = Some(message.clone());
            self.status_message = message;
            return false;
        };

        self.apply_replay_gain_for_path(Some(&resolved));

        self.last_playback_error = None;
        self.playback_watch_ticks = 40;
        self.last_completed_count = self.player.snapshot().completed_count;
        self.player.clear_error();
        match self.player.play_file(&resolved) {
            Ok(()) => {
                let track = self.current_track().cloned();
                self.tray_state.set_track(track.as_ref());
                self.tray_state.set_playing(true);
                true
            }
            Err(err) => {
                let message = format!("Could not start playback: {err}");
                tracing::error!(
                    error = %err,
                    path = %resolved.display(),
                    "failed to start playback"
                );
                self.last_playback_error = Some(message.clone());
                self.status_message = message;
                false
            }
        }
    }

    pub(super) fn advance_track(&mut self, from_end_of_track: bool) {
        if self.tracks.is_empty() {
            return;
        }
        let next = match (self.current_index, self.repeat_mode) {
            (Some(i), RepeatMode::One) => Some(i),
            (Some(i), RepeatMode::All) => Some((i + 1) % self.tracks.len()),
            (Some(i), RepeatMode::Off) => {
                if i + 1 < self.tracks.len() {
                    Some(i + 1)
                } else if from_end_of_track {
                    None
                } else {
                    Some(i)
                }
            }
            (None, _) => Some(0),
        };
        if let Some(idx) = next {
            self.current_index = Some(idx);
            self.seek_secs = 0.0;
            if let Some((file_path, title, artist)) = self
                .tracks
                .get(idx)
                .map(|t| (t.file_path.clone(), t.title.clone(), t.artist.clone()))
            {
                if self.play_track_file(&file_path, &title) {
                    self.active_started_at_ms = Some(now_epoch_ms());
                    self.status_message = format!("Playing {title} by {artist}");
                }
            }
        } else {
            self.seek_secs = 0.0;
            self.status_message = "Finished queue.".to_string();
        }
    }

    pub(super) fn record_active_play_event(&mut self, completed: bool) {
        let Some(started_at_ms) = self.active_started_at_ms.take() else {
            return;
        };
        let Some(track) = self.current_track().cloned() else {
            return;
        };
        let snap = self.player.snapshot();
        let wall_elapsed_ms = now_epoch_ms().saturating_sub(started_at_ms).max(0) as u64;
        let listened_ms = snap.position_ms.max(wall_elapsed_ms);
        let duration_ms = snap.duration_ms.max(track.duration_ms);
        if listened_ms < 1_000 {
            return;
        }
        let valid = is_valid_scrobble(listened_ms, duration_ms);
        let event = PlayEvent {
            id: format!("ev-{started_at_ms}-{}", track.id),
            track_id: track.id,
            artist: track.artist,
            started_at_ms,
            listened_ms,
            duration_ms,
            completed: completed || valid,
            skipped: !completed && listened_ms < 30_000,
        };
        let _ = self.db.record_play_event(&event);
        self.invalidate_stats_cache();
    }

    /// Reads optional ReplayGain tags for `path` and updates the live playback thread.
    pub(super) fn apply_replay_gain_for_path(&self, path: Option<&Path>) {
        let cmd = build_replay_gain_command(self.replay_gain_enabled, path);
        if let Err(err) = self.player.send(cmd) {
            tracing::debug!(error = %err, "could not send ReplayGain command");
        }
    }
}

/// Builds the [`PlaybackCommand`] to apply or clear ReplayGain normalization for `path`.
pub(super) fn build_replay_gain_command(enabled: bool, path: Option<&Path>) -> PlaybackCommand {
    if !enabled {
        return PlaybackCommand::SetReplayGainDb(None);
    }
    let tags = path.and_then(rustune_library::read_replaygain_tags);
    PlaybackCommand::SetReplayGain {
        gain_db: tags.as_ref().and_then(|t| t.track_gain_db),
        peak: tags.as_ref().and_then(|t| t.track_peak),
    }
}

fn extract_sidecar_cover_dominant_color(audio_path: &Path) -> Option<String> {
    let parent = audio_path.parent()?;
    let mut candidates = Vec::new();
    if let Some(stem) = audio_path.file_stem().and_then(|s| s.to_str()) {
        candidates.push(parent.join(format!("{stem}.png")));
    }
    for name in ["cover.png", "folder.png", "album.png", "front.png"] {
        candidates.push(parent.join(name));
    }
    for candidate in candidates {
        if is_symlink_or_reparse(&candidate) || !candidate.is_file() {
            continue;
        }
        let Ok(meta) = fs::metadata(&candidate) else {
            continue;
        };
        if meta.len() > MAX_COVER_SIDECAR_BYTES {
            continue;
        }
        if let Ok(bytes) = fs::read(&candidate) {
            if let Some(hex) = extract_dominant_color_encoded(&bytes) {
                return Some(hex);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use rustune_audio::{replay_gain_linear, PlaybackThread};
    use tempfile::tempdir;

    use super::*;

    fn id3v2_txxx_frame(description: &str, value: &str) -> Vec<u8> {
        let mut payload = Vec::with_capacity(1 + description.len() + 1 + value.len());
        payload.push(0x00); // ISO-8859-1 encoding
        payload.extend_from_slice(description.as_bytes());
        payload.push(0x00);
        payload.extend_from_slice(value.as_bytes());

        let size = (payload.len() as u32).to_be_bytes();
        let mut frame = Vec::with_capacity(10 + payload.len());
        frame.extend_from_slice(b"TXXX");
        frame.extend_from_slice(&size);
        frame.extend_from_slice(&[0x00, 0x00]);
        frame.extend_from_slice(&payload);
        frame
    }

    fn write_mp3_with_replaygain(path: &Path, gain: &str, peak: &str) {
        let mut tag_body = id3v2_txxx_frame("REPLAYGAIN_TRACK_GAIN", gain);
        tag_body.extend_from_slice(&id3v2_txxx_frame("REPLAYGAIN_TRACK_PEAK", peak));

        let tag_len = tag_body.len() as u32;
        let synchsafe = [
            ((tag_len >> 21) & 0x7F) as u8,
            ((tag_len >> 14) & 0x7F) as u8,
            ((tag_len >> 7) & 0x7F) as u8,
            (tag_len & 0x7F) as u8,
        ];

        let mut bytes = Vec::with_capacity(10 + tag_body.len() + 417);
        bytes.extend_from_slice(b"ID3");
        bytes.extend_from_slice(&[3, 0, 0]); // ID3v2.3.0, no flags
        bytes.extend_from_slice(&synchsafe);
        bytes.extend_from_slice(&tag_body);

        // Single valid MPEG1 Layer III 128kbps 44.1kHz frame (417 bytes).
        let mut mpeg_frame = vec![0u8; 417];
        mpeg_frame[0] = 0xFF;
        mpeg_frame[1] = 0xFB;
        mpeg_frame[2] = 0x90;
        mpeg_frame[3] = 0x00;
        bytes.extend_from_slice(&mpeg_frame);

        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn build_replay_gain_command_reads_tags_and_applies_to_playback_thread() {
        let dir = tempdir().unwrap();
        let mp3_path = dir.path().join("rg_wired.mp3");
        write_mp3_with_replaygain(&mp3_path, "-6.42 dB", "0.9851");

        match build_replay_gain_command(true, Some(&mp3_path)) {
            PlaybackCommand::SetReplayGain { gain_db, peak } => {
                assert_eq!(gain_db, Some(-6.42));
                assert_eq!(peak, Some(0.9851));
            }
            other => panic!("expected SetReplayGain command, got {other:?}"),
        }

        match build_replay_gain_command(false, Some(&mp3_path)) {
            PlaybackCommand::SetReplayGainDb(None) => {}
            other => panic!("expected SetReplayGainDb(None), got {other:?}"),
        }

        let missing = dir.path().join("missing.mp3");
        match build_replay_gain_command(true, Some(&missing)) {
            PlaybackCommand::SetReplayGain {
                gain_db: None,
                peak: None,
            } => {}
            other => panic!("expected empty SetReplayGain for missing file, got {other:?}"),
        }

        let player = PlaybackThread::spawn().expect("spawn player thread");
        player
            .send(build_replay_gain_command(true, Some(&mp3_path)))
            .unwrap();
        let expected = replay_gain_linear(-6.42, Some(0.9851), true);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let snap = player.snapshot();
            if (snap.replay_gain - expected).abs() < 1.0e-5 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for ReplayGain {expected}, got {}",
                snap.replay_gain
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        player
            .send(build_replay_gain_command(false, Some(&mp3_path)))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let snap = player.snapshot();
            if (snap.replay_gain - 1.0).abs() < 1.0e-6 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for ReplayGain reset to 1.0, got {}",
                snap.replay_gain
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
