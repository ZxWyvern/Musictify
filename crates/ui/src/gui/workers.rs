//! Background task spawners, playback orchestration, and ambient color helpers.

use std::fs;
use std::path::Path;

use iced::Task;
use rustune_core::{PlayEvent, RepeatMode};
use rustune_stats::is_valid_scrobble;

use crate::gui_helpers::now_epoch_ms;
use crate::lyrics;
use crate::settings;
use crate::theme::extract_dominant_color_encoded;
use crate::updater;

use super::{Message, RustuneApp};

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

        if !force_refresh {
            if self
                .active_lyrics
                .as_ref()
                .is_some_and(|l| l.track_id == track.id)
            {
                return Task::none();
            }

            if let Ok(Some(cached)) = self.db.get_track_lyrics(&track.id) {
                self.active_lyrics = Some(lyrics::build_lyrics_data(
                    track.id,
                    cached.synced_lrc.as_deref(),
                    cached.plain_lyrics.as_deref(),
                    format!("{} (cached)", cached.source),
                ));
                self.lyrics_error = None;
                self.last_lyrics_line_idx = None;
                return Task::none();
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
                    self.active_lyrics = Some(lyrics::build_lyrics_data(
                        track.id,
                        local.synced_lrc.as_deref(),
                        local.plain_lyrics.as_deref(),
                        local.source,
                    ));
                    self.lyrics_error = None;
                    self.last_lyrics_line_idx = None;
                    return Task::none();
                }
            }
        }

        if self.offline_strict {
            if !force_refresh {
                self.active_lyrics = None;
            }
            self.lyrics_error = Some(
                "Lyrics not cached yet. Switch to Online to download automatically.".to_string(),
            );
            self.last_lyrics_line_idx = None;
            return Task::none();
        }

        if self.lyrics_loading_track_id.as_deref() == Some(track.id.as_str()) {
            return Task::none();
        }

        self.lyrics_loading_track_id = Some(track.id.clone());
        self.lyrics_error = None;
        self.last_lyrics_line_idx = None;
        if force_refresh {
            self.active_lyrics = None;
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

        // ReplayGain hookup placeholder: once coordinator wires
        // `rustune_library::read_replaygain_tags(&resolved)` and `rustune-audio`
        // per-track gain scaling, apply normalized gain here when
        // `self.replay_gain_enabled` is `true`.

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
        if candidate.is_file() {
            if let Ok(bytes) = fs::read(&candidate) {
                if let Some(hex) = extract_dominant_color_encoded(&bytes) {
                    return Some(hex);
                }
            }
        }
    }
    None
}
