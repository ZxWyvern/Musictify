//! Update handlers for playback, queue ordering, ambient color, and synced lyrics.

use iced::widget::scrollable;
use iced::Task;
use rustune_audio::{PlaybackCommand, PlaybackState};
use rustune_core::RepeatMode;

use crate::gui_helpers::{now_epoch_ms, shuffle_queue_preserving_current};
use crate::lyrics;

use super::state::load_all_tracks;
use super::{Message, RustuneApp, View};

impl RustuneApp {
    pub(super) fn handle_playback_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::PlaybackTick => {
                if !self.performance_mode && self.ambient_bg.is_animating() {
                    self.ambient_bg.step(0.18);
                }
                let snap = self.player.snapshot();
                self.seek_secs = snap.position_ms as f32 / 1000.0;
                if snap.state != PlaybackState::Stopped {
                    // Keep polling briefly after a stop so a runtime output or
                    // decode error is still observed even if the UI updates in
                    // between ticks.
                    self.playback_watch_ticks = 8;
                } else if self.playback_watch_ticks > 0 && snap.last_error.is_none() {
                    self.playback_watch_ticks = self.playback_watch_ticks.saturating_sub(1);
                }
                if let Some(err) = snap.last_error.clone() {
                    if self.last_playback_error.as_deref() != Some(err.as_str()) {
                        self.last_playback_error = Some(err.clone());
                        self.status_message = err;
                        self.active_started_at_ms = None;
                    }
                    self.playback_watch_ticks = 0;
                }
                if snap.completed_count != self.last_completed_count {
                    self.last_completed_count = snap.completed_count;
                    // A manual play/next/previous may have already consumed the
                    // completion before this tick; only auto-advance when the
                    // worker is still parked at natural EOF.
                    if snap.finished {
                        self.record_active_play_event(true);
                        self.advance_track(true);
                        let lyrics_task = self.sync_lyrics_for_current_track(false);
                        let ambient_task = self.sync_ambient_color_for_current_track();
                        return Task::batch([lyrics_task, ambient_task]);
                    }
                }
                if self.view == View::Lyrics {
                    if let Some(lyrics) = &self.active_lyrics {
                        if !lyrics.synced_lines.is_empty() {
                            let pos_ms = (self.seek_secs.max(0.0) * 1000.0) as u64;
                            let active_idx = lyrics::active_lrc_index(&lyrics.synced_lines, pos_ms);
                            if active_idx != self.last_lyrics_line_idx {
                                self.last_lyrics_line_idx = active_idx;
                                if let Some(idx) = active_idx {
                                    let total = lyrics.synced_lines.len();
                                    let ratio = if total > 1 {
                                        (idx as f32 / (total - 1) as f32).clamp(0.0, 1.0)
                                    } else {
                                        0.0
                                    };
                                    return iced::widget::operation::snap_to(
                                        self.lyrics_scroll_id.clone(),
                                        scrollable::RelativeOffset { x: 0.0, y: ratio },
                                    );
                                }
                            }
                        }
                    }
                }
            }
            Message::ToggleQueue => {
                self.show_queue = !self.show_queue;
            }
            Message::ToggleLyricsView => {
                self.view = if self.view == View::Lyrics {
                    View::Home
                } else {
                    View::Lyrics
                };
                if self.view == View::Lyrics {
                    return self.sync_lyrics_for_current_track(false);
                }
            }
            Message::RefreshLyrics => {
                return self.sync_lyrics_for_current_track(true);
            }
            Message::FetchTrackLyrics(track_id) => {
                return self.fetch_lyrics_for_track_id(&track_id, true);
            }
            Message::LyricsFetched(track_id, result) => {
                self.lyrics_fetching_track_ids.remove(&track_id);
                let track_title = self
                    .tracks
                    .iter()
                    .find(|t| t.id == track_id)
                    .map(|t| t.title.clone())
                    .unwrap_or_else(|| "track".to_string());
                match result {
                    Ok(Some(fetched)) => {
                        let _ = self.db.upsert_track_lyrics(
                            &track_id,
                            fetched.synced_lrc.as_deref(),
                            fetched.plain_lyrics.as_deref(),
                            &fetched.source,
                            now_epoch_ms(),
                        );
                        self.cached_lyrics_track_ids.insert(track_id.clone());
                        self.failed_lyrics_track_ids.remove(&track_id);
                        self.status_message = format!(
                            "Lyrics cached for \"{}\" ({}).",
                            track_title, fetched.source
                        );
                        if self.current_track().is_some_and(|t| t.id == track_id) {
                            self.active_lyrics = Some(lyrics::build_lyrics_data(
                                track_id,
                                fetched.synced_lrc.as_deref(),
                                fetched.plain_lyrics.as_deref(),
                                format!("{} (cached)", fetched.source),
                            ));
                            self.lyrics_error = None;
                            self.last_lyrics_line_idx = None;
                        }
                    }
                    Ok(None) => {
                        if !self.cached_lyrics_track_ids.contains(&track_id) {
                            self.record_failed_lyrics(track_id.clone());
                        }
                        self.status_message =
                            format!("Failed to fetch lyrics for \"{track_title}\": not found.");
                        if self.current_track().is_some_and(|t| t.id == track_id) {
                            self.active_lyrics = None;
                            self.lyrics_error =
                                Some("No lyrics found for this track on LRCLIB.".to_string());
                        }
                    }
                    Err(err) => {
                        if !self.cached_lyrics_track_ids.contains(&track_id) {
                            self.record_failed_lyrics(track_id.clone());
                        }
                        self.status_message =
                            format!("Failed to fetch lyrics for \"{track_title}\": {err}");
                        if self.current_track().is_some_and(|t| t.id == track_id) {
                            self.lyrics_error = Some(err);
                        }
                    }
                }
            }
            Message::AmbientColorExtracted(track_id, maybe_hex) => {
                let hex = maybe_hex.unwrap_or_else(|| {
                    let idx = self
                        .tracks
                        .iter()
                        .position(|t| t.id == track_id)
                        .unwrap_or(0);
                    self.sleeve_hex(idx)
                });
                self.cache_ambient_color(track_id.clone(), hex.clone());
                if self.current_track().is_some_and(|t| t.id == track_id) {
                    self.ambient_bg.set_target_hex(&hex);
                    if self.view == View::Stats {
                        self.refresh_stats_cache_if_needed();
                    }
                }
            }
            Message::QueueDragStart(idx) => {
                if idx < self.tracks.len() && self.current_index != Some(idx) {
                    self.dragging_queue_idx = Some(idx);
                    self.drag_hover_queue_idx = Some(idx);
                }
            }
            Message::QueueDragEnter(idx) => {
                if self.dragging_queue_idx.is_some() && idx < self.tracks.len() {
                    self.drag_hover_queue_idx = Some(idx);
                }
            }
            Message::QueueDrop => {
                if let (Some(from), Some(to)) = (
                    self.dragging_queue_idx.take(),
                    self.drag_hover_queue_idx.take(),
                ) {
                    if from != to && from < self.tracks.len() && to < self.tracks.len() {
                        let moved = self.tracks.remove(from);
                        self.tracks.insert(to, moved);
                        self.current_index = self.remap_index_after_move(from, to);
                        self.status_message = "Reordered queue.".to_string();
                    }
                } else {
                    self.dragging_queue_idx = None;
                    self.drag_hover_queue_idx = None;
                }
            }
            Message::QueueRemove(idx) => {
                if idx < self.tracks.len() && self.current_index != Some(idx) {
                    self.tracks.remove(idx);
                    if let Some(cur) = self.current_index {
                        if idx < cur {
                            self.current_index = Some(cur - 1);
                        }
                    }
                    self.rebuild_group_counts();
                    self.status_message = "Removed track from queue.".to_string();
                }
            }
            Message::ToggleMute => {
                if self.volume > 0.001 {
                    self.prev_volume = self.volume;
                    self.volume = 0.0;
                } else {
                    self.volume = if self.prev_volume > 0.001 {
                        self.prev_volume
                    } else {
                        0.75
                    };
                }
                let _ = self.player.send(PlaybackCommand::SetVolume(self.volume));
            }
            Message::PlayTrack(index) => {
                let Some((file_path, title, artist)) = self
                    .tracks
                    .get(index)
                    .map(|t| (t.file_path.clone(), t.title.clone(), t.artist.clone()))
                else {
                    return Task::none();
                };
                self.record_active_play_event(false);
                self.current_index = Some(index);
                self.seek_secs = 0.0;
                if self.play_track_file(&file_path, &title) {
                    self.active_started_at_ms = Some(now_epoch_ms());
                    self.status_message = format!("Playing {title} by {artist}");
                }
                let lyrics_task = self.sync_lyrics_for_current_track(false);
                let ambient_task = self.sync_ambient_color_for_current_track();
                if self.view == View::Stats {
                    self.refresh_stats_cache_if_needed();
                }
                return Task::batch([lyrics_task, ambient_task]);
            }
            Message::PlayLibraryTrack(track_id) => {
                if let Some(pos) = self.tracks.iter().position(|t| t.id == track_id) {
                    return self.handle_playback_message(Message::PlayTrack(pos));
                }
                let all_tracks: Vec<_> = load_all_tracks(&self.db)
                    .into_iter()
                    .filter(|t| !t.id.starts_with("demo-"))
                    .collect();
                if let Some(pos) = all_tracks.iter().position(|t| t.id == track_id) {
                    self.tracks = all_tracks;
                    self.sync_library_cache(&self.tracks.clone());
                    return self.handle_playback_message(Message::PlayTrack(pos));
                }
            }
            Message::TogglePlayPause => {
                let state = self.player.state();
                if state == PlaybackState::Playing {
                    let _ = self.player.send(PlaybackCommand::Pause);
                    self.tray_state.set_playing(false);
                    self.status_message = "Paused.".to_string();
                } else if let Some(track) = self.current_track().cloned() {
                    if state == PlaybackState::Stopped {
                        if self.play_track_file(&track.file_path, &track.title) {
                            self.active_started_at_ms = Some(now_epoch_ms());
                            self.status_message =
                                format!("Playing {} by {}", track.title, track.artist);
                        }
                        return self.sync_ambient_color_for_current_track();
                    } else {
                        let _ = self.player.send(PlaybackCommand::Resume);
                        self.tray_state.set_track(Some(&track));
                        self.tray_state.set_playing(true);
                        self.status_message =
                            format!("Playing {} by {}", track.title, track.artist);
                    }
                }
            }
            Message::NextTrack => {
                let snap = self.player.snapshot();
                self.record_active_play_event(snap.finished);
                self.advance_track(false);
                let lyrics_task = self.sync_lyrics_for_current_track(false);
                let ambient_task = self.sync_ambient_color_for_current_track();
                if self.view == View::Stats {
                    self.refresh_stats_cache_if_needed();
                }
                return Task::batch([lyrics_task, ambient_task]);
            }
            Message::PreviousTrack => {
                self.record_active_play_event(false);
                if !self.tracks.is_empty() {
                    let prev = match self.current_index {
                        Some(0) | None => 0,
                        Some(i) => i - 1,
                    };
                    self.current_index = Some(prev);
                    self.seek_secs = 0.0;
                    if let Some((file_path, title, artist)) = self
                        .tracks
                        .get(prev)
                        .map(|t| (t.file_path.clone(), t.title.clone(), t.artist.clone()))
                    {
                        if self.play_track_file(&file_path, &title) {
                            self.active_started_at_ms = Some(now_epoch_ms());
                            self.status_message = format!("Playing {title} by {artist}");
                        }
                    }
                }
                let lyrics_task = self.sync_lyrics_for_current_track(false);
                let ambient_task = self.sync_ambient_color_for_current_track();
                if self.view == View::Stats {
                    self.refresh_stats_cache_if_needed();
                }
                return Task::batch([lyrics_task, ambient_task]);
            }
            Message::CycleRepeat => {
                self.repeat_mode = match self.repeat_mode {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::One,
                    RepeatMode::One => RepeatMode::Off,
                };
            }
            Message::SmartShuffle => {
                let events = self.db.list_play_events(500).unwrap_or_default();
                let now_ms = now_epoch_ms();
                let (shuffled, next_index) = shuffle_queue_preserving_current(
                    &self.tracks,
                    self.current_index,
                    &events,
                    now_ms,
                    now_ms.unsigned_abs(),
                );
                self.tracks = shuffled;
                if self.search_query.trim().is_empty() {
                    self.search_results = self.tracks.clone();
                }
                self.current_index = next_index;
                self.status_message =
                    "Queue shuffled (minimum 3 tracks between same artist).".to_string();
            }
            Message::SeekChanged(secs) => {
                if !secs.is_finite() {
                    return Task::none();
                }
                let max_secs = self
                    .current_track()
                    .map(|t| (t.duration_ms as f32 / 1000.0).max(1.0))
                    .unwrap_or(1.0);
                let clamped = secs.clamp(0.0, max_secs);
                self.seek_secs = clamped;
                let _ = self
                    .player
                    .send(PlaybackCommand::SeekMs((clamped * 1000.0) as u64));
            }
            Message::VolumeChanged(vol) => {
                if !vol.is_finite() {
                    return Task::none();
                }
                let clamped = vol.clamp(0.0, 1.0);
                self.volume = clamped;
                if clamped > 0.001 {
                    self.prev_volume = clamped;
                }
                let _ = self.player.send(PlaybackCommand::SetVolume(clamped));
            }
            _ => {}
        }
        Task::none()
    }
}
