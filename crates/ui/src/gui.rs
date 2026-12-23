//! Native Iced 0.14 desktop GUI shell for Rustune (PRD §3.3 & §5).
//!
//! Three-panel Spotify-style layout with translucent glassmorphism surfaces
//! (`rgba(18, 18, 24, 0.65)` and `1px solid rgba(255, 255, 255, 0.10)`), ambient
//! tint per track, Performance Mode toggle, Offline Strict Mode guard, and
//! direct integration with the workspace crates.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use iced::widget::{
    button, column, container, row, scrollable, slider, text, text_input, Column, Row,
};
use iced::{Background, Border, Color, Element, Length, Task, Theme};
use rustune_audio::{PlaybackCommand, PlaybackState, PlaybackThread};
use rustune_core::{PlayEvent, Playlist, PlaylistSource, RepeatMode, Track};
use rustune_downloader::{sanitize_filename, validate_youtube_url};
use rustune_library::{scan_directory, LibraryDb};
use rustune_stats::{compute_summary, is_valid_scrobble, smart_shuffle, SmartShuffleConfig};

use crate::theme::{needs_dark_scrim, parse_hex_rgb};

/// Active main-stage view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    Search,
    Playlists,
    Stats,
    Downloads,
    Artists,
    Formats,
}

/// Messages processed by [`RustuneApp::update`].
#[derive(Debug, Clone)]
pub enum Message {
    Navigate(View),
    ToggleOfflineStrict,
    TogglePerformanceMode,
    ToggleQueue,
    AcceptConsent,
    PlayTrack(usize),
    TogglePlayPause,
    NextTrack,
    PreviousTrack,
    CycleRepeat,
    SmartShuffle,
    SeekChanged(f32),
    VolumeChanged(f32),
    SearchQueryChanged(String),
    ScanRootChanged(String),
    RunScan,
    UrlInputChanged(String),
    ValidateUrl,
    PlaylistNameChanged(String),
    CreatePlaylist,
    AddCurrentToPlaylist(String),
}

/// Root Iced application state.
pub struct RustuneApp {
    db: LibraryDb,
    player: PlaybackThread,
    active_started_at_ms: Option<i64>,
    tracks: Vec<Track>,
    search_results: Vec<Track>,
    playlists: Vec<Playlist>,
    current_index: Option<usize>,
    view: View,
    show_queue: bool,
    offline_strict: bool,
    performance_mode: bool,
    consent_accepted: bool,
    repeat_mode: RepeatMode,
    seek_secs: f32,
    volume: f32,
    search_query: String,
    scan_root: String,
    playlist_name_input: String,
    url_input: String,
    status_message: String,
    url_validation_status: Option<(bool, String)>,
}

impl Default for RustuneApp {
    fn default() -> Self {
        Self::new()
    }
}

impl RustuneApp {
    /// Initializes the GUI with a persistent local SQLite library (`rustune_library.db`),
    /// falling back to an in-memory database if disk storage is unavailable.
    pub fn new() -> Self {
        let (db, storage_label) = match LibraryDb::open(std::path::Path::new("rustune_library.db"))
        {
            Ok(db) => (db, "rustune_library.db"),
            Err(_) => (
                LibraryDb::open_in_memory().expect("in-memory SQLite library should initialize"),
                "in-memory",
            ),
        };

        let existing = db.list_tracks(0, 500).unwrap_or_default();
        let tracks = if existing.is_empty() {
            let samples = demo_tracks();
            for track in &samples {
                let _ = db.upsert_track(track);
            }
            db.list_tracks(0, 500).unwrap_or(samples)
        } else {
            existing
        };
        let playlists = db.list_playlists().unwrap_or_default();
        let current_index = if tracks.is_empty() { None } else { Some(0) };

        let player = PlaybackThread::spawn().expect("audio worker thread should spawn");
        let _ = player.send(PlaybackCommand::SetVolume(0.75));

        Self {
            db,
            player,
            active_started_at_ms: None,
            search_results: tracks.clone(),
            playlists,
            tracks,
            current_index,
            view: View::Home,
            show_queue: true,
            offline_strict: true,
            performance_mode: false,
            consent_accepted: false,
            repeat_mode: RepeatMode::Off,
            seek_secs: 0.0,
            volume: 0.75,
            search_query: String::new(),
            scan_root: String::new(),
            playlist_name_input: String::new(),
            url_input: String::new(),
            status_message: format!("Ready (Offline Strict enabled · storage: {storage_label})"),
            url_validation_status: None,
        }
    }

    pub fn title(&self) -> String {
        match self.current_track() {
            Some(t) => format!("Rustune — {} ({})", t.title, t.artist),
            None => "Rustune — Offline-First Music Player".to_string(),
        }
    }

    pub fn theme(&self) -> Theme {
        Theme::Dark
    }

    fn current_track(&self) -> Option<&Track> {
        self.current_index.and_then(|i| self.tracks.get(i))
    }

    fn ambient_hex(&self) -> &'static str {
        const PALETTE: &[&str] = &["#6D28D9", "#0284C7", "#059669", "#D97706", "#BE123C"];
        let idx = self.current_index.unwrap_or(0) % PALETTE.len();
        PALETTE[idx]
    }

    fn ambient_color(&self) -> Color {
        let (r, g, b) = parse_hex_rgb(self.ambient_hex()).unwrap_or((109, 40, 217));
        Color::from_rgb8(r, g, b)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Navigate(view) => {
                self.view = view;
                if view == View::Search {
                    self.refresh_search();
                }
            }
            Message::ToggleOfflineStrict => {
                self.offline_strict = !self.offline_strict;
                self.status_message = if self.offline_strict {
                    "Offline Strict enabled: all outbound network calls blocked.".to_string()
                } else {
                    "Offline Strict disabled: URL validation ready.".to_string()
                };
            }
            Message::TogglePerformanceMode => {
                self.performance_mode = !self.performance_mode;
                self.status_message = if self.performance_mode {
                    "Performance Mode enabled: solid low-overhead surfaces active.".to_string()
                } else {
                    "Glassmorphism Mode enabled.".to_string()
                };
            }
            Message::ToggleQueue => {
                self.show_queue = !self.show_queue;
            }
            Message::AcceptConsent => {
                self.consent_accepted = true;
                self.status_message = "Downloader disclaimer accepted.".to_string();
            }
            Message::PlayTrack(index) => {
                self.record_active_play_event(false);
                if let Some(track) = self.tracks.get(index) {
                    self.current_index = Some(index);
                    self.seek_secs = 0.0;
                    self.active_started_at_ms = Some(now_epoch_ms());
                    let _ = self.player.play_file(&track.file_path);
                    self.status_message =
                        format!("Now playing: {} — {}", track.title, track.artist);
                }
            }
            Message::TogglePlayPause => {
                let state = self.player.state();
                if state == PlaybackState::Playing {
                    let _ = self.player.send(PlaybackCommand::Pause);
                } else if let Some(track) = self.current_track().cloned() {
                    if state == PlaybackState::Stopped {
                        self.active_started_at_ms = Some(now_epoch_ms());
                        let _ = self.player.play_file(&track.file_path);
                    } else {
                        let _ = self.player.send(PlaybackCommand::Resume);
                    }
                }
            }
            Message::NextTrack => {
                let snap = self.player.snapshot();
                self.record_active_play_event(snap.finished);
                if !self.tracks.is_empty() {
                    let next = match (self.current_index, self.repeat_mode) {
                        (Some(i), RepeatMode::One) => i,
                        (Some(i), RepeatMode::All) => (i + 1) % self.tracks.len(),
                        (Some(i), RepeatMode::Off) => (i + 1).min(self.tracks.len() - 1),
                        (None, _) => 0,
                    };
                    self.current_index = Some(next);
                    self.seek_secs = 0.0;
                    if let Some(track) = self.tracks.get(next) {
                        self.active_started_at_ms = Some(now_epoch_ms());
                        let _ = self.player.play_file(&track.file_path);
                    }
                }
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
                    if let Some(track) = self.tracks.get(prev) {
                        self.active_started_at_ms = Some(now_epoch_ms());
                        let _ = self.player.play_file(&track.file_path);
                    }
                }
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
                let shuffled = smart_shuffle(
                    &self.tracks,
                    &events,
                    now_ms,
                    now_ms.unsigned_abs(),
                    SmartShuffleConfig::default(),
                );
                self.tracks = shuffled;
                self.search_results = self.tracks.clone();
                self.current_index = if self.tracks.is_empty() {
                    None
                } else {
                    Some(0)
                };
                self.seek_secs = 0.0;
                self.status_message = "Smart Shuffle applied (artist separation = 3).".to_string();
            }
            Message::SeekChanged(secs) => {
                self.seek_secs = secs;
                let _ = self
                    .player
                    .send(PlaybackCommand::SeekMs((secs * 1000.0) as u64));
            }
            Message::VolumeChanged(vol) => {
                self.volume = vol;
                let _ = self.player.send(PlaybackCommand::SetVolume(vol));
            }
            Message::SearchQueryChanged(query) => {
                self.search_query = query;
                self.refresh_search();
            }
            Message::ScanRootChanged(path) => {
                self.scan_root = path;
            }
            Message::RunScan => {
                let path = PathBuf::from(self.scan_root.trim());
                if self.scan_root.trim().is_empty() {
                    self.status_message = "Enter a local folder path to scan.".to_string();
                } else {
                    match scan_directory(&self.db, &path) {
                        Ok(summary) => {
                            self.tracks = self.db.list_tracks(0, 500).unwrap_or_default();
                            self.refresh_search();
                            self.status_message = format!(
                                "Scanned {} files: {} indexed, {} skipped.",
                                summary.discovered, summary.indexed, summary.skipped
                            );
                        }
                        Err(err) => {
                            self.status_message = format!("Scan failed: {err}");
                        }
                    }
                }
            }
            Message::UrlInputChanged(url) => {
                self.url_input = url;
            }
            Message::ValidateUrl => {
                if self.offline_strict {
                    self.url_validation_status = Some((
                        false,
                        "Blocked: Offline Strict Mode is enabled.".to_string(),
                    ));
                } else if !self.consent_accepted {
                    self.url_validation_status = Some((
                        false,
                        "Accept the first-use disclaimer before validating URLs.".to_string(),
                    ));
                } else {
                    match validate_youtube_url(self.url_input.trim()) {
                        Ok(url) => {
                            let safe = sanitize_filename(url.as_str());
                            self.url_validation_status = Some((
                                true,
                                format!(
                                    "Valid HTTPS YouTube URL ({}) · safe key: {safe}",
                                    url.host_str().unwrap_or("youtube")
                                ),
                            ));
                        }
                        Err(err) => {
                            self.url_validation_status = Some((false, format!("Rejected: {err}")));
                        }
                    }
                }
            }
            Message::PlaylistNameChanged(name) => {
                self.playlist_name_input = name;
            }
            Message::CreatePlaylist => {
                let name = self.playlist_name_input.trim().to_string();
                if name.is_empty() {
                    self.status_message = "Enter a playlist name first.".to_string();
                } else {
                    let now_ms = now_epoch_ms();
                    let playlist = Playlist {
                        id: format!("pl-{now_ms}"),
                        name: name.clone(),
                        description: None,
                        source: PlaylistSource::Local,
                        track_ids: Vec::new(),
                        created_at_ms: now_ms,
                        updated_at_ms: now_ms,
                    };
                    match self.db.create_playlist(&playlist) {
                        Ok(()) => {
                            self.playlist_name_input.clear();
                            self.playlists = self.db.list_playlists().unwrap_or_default();
                            self.status_message = format!("Created playlist '{name}'.");
                        }
                        Err(err) => {
                            self.status_message = format!("Failed to create playlist: {err}");
                        }
                    }
                }
            }
            Message::AddCurrentToPlaylist(playlist_id) => {
                if let Some(track) = self.current_track().cloned() {
                    match self.db.add_track_to_playlist(&playlist_id, &track.id) {
                        Ok(()) => {
                            self.playlists = self.db.list_playlists().unwrap_or_default();
                            self.status_message = format!("Added '{}' to playlist.", track.title);
                        }
                        Err(err) => {
                            self.status_message = format!("Failed to add track: {err}");
                        }
                    }
                } else {
                    self.status_message = "Select a track first.".to_string();
                }
            }
        }
        Task::none()
    }

    fn record_active_play_event(&mut self, completed: bool) {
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

    fn refresh_search(&mut self) {
        let q = self.search_query.trim();
        if q.is_empty() {
            self.search_results = self.tracks.clone();
        } else {
            self.search_results = self
                .db
                .search_tracks(q, 100)
                .unwrap_or_else(|_| self.tracks.clone());
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let glass_alpha = if self.performance_mode { 1.0 } else { 0.65 };
        let ambient = self.ambient_color();
        let bg_color = if self.performance_mode {
            Color::from_rgb8(14, 14, 20)
        } else {
            Color::from_rgb(
                0.04 + ambient.r * 0.08,
                0.04 + ambient.g * 0.08,
                0.07 + ambient.b * 0.10,
            )
        };

        let sidebar = self.view_sidebar(glass_alpha);
        let stage = self.view_stage(glass_alpha, ambient);
        let mut top_row = Row::new().spacing(10).height(Length::Fill);
        top_row = top_row.push(sidebar).push(stage);
        if self.show_queue {
            top_row = top_row.push(self.view_queue(glass_alpha));
        }

        let player_bar = self.view_player_bar(glass_alpha);
        let root = column![top_row, player_bar]
            .spacing(10)
            .padding(10)
            .width(Length::Fill)
            .height(Length::Fill);

        container(root)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(bg_color)),
                text_color: Some(Color::from_rgb8(245, 245, 247)),
                ..Default::default()
            })
            .into()
    }

    fn view_sidebar(&self, alpha: f32) -> Element<'_, Message> {
        let nav_btn = |label: &'static str, target: View| {
            let active = self.view == target;
            button(text(label).size(13))
                .width(Length::Fill)
                .padding([8, 12])
                .style(move |_, _| nav_button_style(active))
                .on_press(Message::Navigate(target))
        };

        let offline_label = if self.offline_strict {
            "Offline Strict: ON"
        } else {
            "Offline Strict: OFF"
        };
        let perf_label = if self.performance_mode {
            "Perf Mode: ON"
        } else {
            "Perf Mode: OFF"
        };

        let content = column![
            text("Rustune").size(20),
            text("Iced + Mica · v0.1 MVP")
                .size(11)
                .color(Color::from_rgb8(161, 161, 170)),
            text("LIBRARY")
                .size(10)
                .color(Color::from_rgb8(161, 161, 170)),
            nav_btn("Home", View::Home),
            nav_btn("Search (FTS5)", View::Search),
            nav_btn("Playlists", View::Playlists),
            nav_btn("Stats", View::Stats),
            nav_btn("Download Manager", View::Downloads),
            text("AUTO-ORGANIZED")
                .size(10)
                .color(Color::from_rgb8(161, 161, 170)),
            nav_btn("By Artist", View::Artists),
            nav_btn("By Genre", View::Formats),
            container(text("")).height(Length::Fill),
            button(text(offline_label).size(12))
                .width(Length::Fill)
                .padding([8, 10])
                .on_press(Message::ToggleOfflineStrict),
            button(text(perf_label).size(12))
                .width(Length::Fill)
                .padding([8, 10])
                .on_press(Message::TogglePerformanceMode),
        ]
        .spacing(6)
        .padding(14);

        container(content)
            .width(Length::Fixed(230.0))
            .height(Length::Fill)
            .style(move |_| glass_panel_style(alpha))
            .into()
    }

    fn view_stage(&self, alpha: f32, ambient: Color) -> Element<'_, Message> {
        let body: Element<'_, Message> = match self.view {
            View::Home => self.view_home(ambient),
            View::Search => self.view_search(),
            View::Playlists => self.view_playlists(),
            View::Stats => self.view_stats(),
            View::Downloads => self.view_downloads(),
            View::Artists => self.view_grouped(true),
            View::Formats => self.view_grouped(false),
        };

        let snap = self.player.snapshot();
        let mode = if snap.hardware_audio {
            "cpal"
        } else {
            "headless"
        };
        let status_bar = text(format!(
            "{}  |  audio: {mode} · underruns={}",
            self.status_message, snap.underruns
        ))
        .size(11)
        .color(Color::from_rgb8(161, 161, 170));

        container(
            column![container(body).height(Length::Fill), status_bar]
                .spacing(10)
                .padding(18),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| glass_panel_style(alpha))
        .into()
    }

    fn view_home(&self, ambient: Color) -> Element<'_, Message> {
        let scrim = needs_dark_scrim(self.ambient_hex());
        let hero_bg = if self.performance_mode || scrim {
            Color::from_rgba(0.07, 0.07, 0.09, 0.85)
        } else {
            Color::from_rgba(ambient.r, ambient.g, ambient.b, 0.25)
        };

        let hero = container(
            row![
                column![
                    text("Offline Library").size(24),
                    text(format!(
                        "{} tracks · SQLite WAL + FTS5 · Mica-ready",
                        self.tracks.len()
                    ))
                    .size(12)
                    .color(Color::from_rgb8(190, 190, 200)),
                ]
                .spacing(4)
                .width(Length::Fill),
                button(text("Smart Shuffle").size(12))
                    .padding([8, 12])
                    .on_press(Message::SmartShuffle),
                button(text(if self.player.state() == PlaybackState::Playing {
                    "Pause"
                } else {
                    "Play"
                }))
                .padding([8, 16])
                .on_press(Message::TogglePlayPause),
            ]
            .spacing(10)
            .padding(16),
        )
        .style(move |_| container::Style {
            background: Some(Background::Color(hero_bg)),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
                width: 1.0,
                radius: 12.0.into(),
            },
            ..Default::default()
        });

        let scan_bar = row![
            text_input("Local folder path to scan...", &self.scan_root)
                .on_input(Message::ScanRootChanged)
                .padding(8)
                .width(Length::Fill),
            button(text("Scan Folder").size(12))
                .padding([8, 14])
                .on_press(Message::RunScan),
        ]
        .spacing(8);

        let rows =
            self.tracks
                .iter()
                .enumerate()
                .fold(Column::new().spacing(4), |col, (idx, track)| {
                    let is_current = self.current_index == Some(idx);
                    let fmt = if track.format.is_empty() {
                        "LOCAL"
                    } else {
                        track.format.as_str()
                    };
                    let label = format!(
                        "{:>2}.  {}  —  {}  [{} · {}]",
                        idx + 1,
                        track.title,
                        track.artist,
                        fmt.to_ascii_uppercase(),
                        format_duration_ms(track.duration_ms)
                    );
                    col.push(
                        button(text(label).size(13))
                            .width(Length::Fill)
                            .padding([8, 12])
                            .style(move |_, _| nav_button_style(is_current))
                            .on_press(Message::PlayTrack(idx)),
                    )
                });

        column![hero, scan_bar, scrollable(rows).height(Length::Fill)]
            .spacing(12)
            .into()
    }

    fn view_search(&self) -> Element<'_, Message> {
        let input = text_input(
            "Instant FTS5 prefix search (title, artist, album)...",
            &self.search_query,
        )
        .on_input(Message::SearchQueryChanged)
        .padding(10);

        let list = self
            .search_results
            .iter()
            .fold(Column::new().spacing(4), |col, track| {
                let target_idx = self.tracks.iter().position(|t| t.id == track.id);
                let row_btn = button(
                    text(format!(
                        "{} — {} ({})",
                        track.title,
                        track.artist,
                        track.album.as_deref().unwrap_or("Single")
                    ))
                    .size(13),
                )
                .width(Length::Fill)
                .padding([8, 12])
                .style(|_, _| nav_button_style(false));
                if let Some(idx) = target_idx {
                    col.push(row_btn.on_press(Message::PlayTrack(idx)))
                } else {
                    col.push(row_btn)
                }
            });

        column![
            text("Instant FTS5 Search").size(22),
            input,
            scrollable(list).height(Length::Fill),
        ]
        .spacing(12)
        .into()
    }

    fn view_playlists(&self) -> Element<'_, Message> {
        let create_bar = row![
            text_input("New playlist name...", &self.playlist_name_input)
                .on_input(Message::PlaylistNameChanged)
                .padding(8)
                .width(Length::Fill),
            button(text("Create Playlist").size(12))
                .padding([8, 14])
                .on_press(Message::CreatePlaylist),
        ]
        .spacing(8);

        let list: Element<'_, Message> = if self.playlists.is_empty() {
            text("No custom playlists yet. Create one above to organize your library.")
                .size(13)
                .color(Color::from_rgb8(161, 161, 170))
                .into()
        } else {
            let col = self
                .playlists
                .iter()
                .fold(Column::new().spacing(8), |c, pl| {
                    let pid = pl.id.clone();
                    c.push(
                        row![
                            stat_card(pl.name.clone(), format!("{} track(s)", pl.track_ids.len())),
                            button(text("+ Current Track").size(12))
                                .padding([10, 12])
                                .on_press(Message::AddCurrentToPlaylist(pid)),
                        ]
                        .spacing(8),
                    )
                });
            scrollable(col).height(Length::Fill).into()
        };

        column![
            text("Custom Playlists (Persisted in SQLite)").size(22),
            create_bar,
            list,
        ]
        .spacing(12)
        .into()
    }

    fn view_stats(&self) -> Element<'_, Message> {
        let events = self.db.list_play_events(500).unwrap_or_default();
        let summary = compute_summary(&events, now_epoch_ms());
        let cards = row![
            stat_card("Today", format_duration_ms(summary.today.listened_ms)),
            stat_card("7 Days", format_duration_ms(summary.last_7d.listened_ms)),
            stat_card("30 Days", format_duration_ms(summary.last_30d.listened_ms)),
            stat_card("All Time", format_duration_ms(summary.all_time.listened_ms)),
        ]
        .spacing(10);

        column![
            text("Listening Stats (Local-Only)").size(22),
            cards,
            text(format!(
                "Total valid scrobbles recorded locally: {}",
                summary.all_time.play_count
            ))
            .size(13)
            .color(Color::from_rgb8(161, 161, 170)),
            text("Zero telemetry: play history never leaves your local SQLite database.")
                .size(12)
                .color(Color::from_rgb8(52, 211, 153)),
        ]
        .spacing(14)
        .into()
    }

    fn view_downloads(&self) -> Element<'_, Message> {
        let consent_row: Element<'_, Message> = if self.consent_accepted {
            text("Disclaimer accepted · Strict HTTPS YouTube allowlist · argv-only yt-dlp sidecar")
                .size(12)
                .color(Color::from_rgb8(52, 211, 153))
                .into()
        } else {
            row![
                text("First-use consent required before enabling downloader features.").size(12),
                button(text("I Understand").size(12))
                    .padding([6, 12])
                    .on_press(Message::AcceptConsent),
            ]
            .spacing(10)
            .into()
        };

        let url_row = row![
            text_input("https://music.youtube.com/watch?v=...", &self.url_input)
                .on_input(Message::UrlInputChanged)
                .padding(8)
                .width(Length::Fill),
            button(text("Validate URL").size(12))
                .padding([8, 14])
                .on_press(Message::ValidateUrl),
        ]
        .spacing(8);

        let feedback: Element<'_, Message> = match &self.url_validation_status {
            Some((true, msg)) => text(msg)
                .size(12)
                .color(Color::from_rgb8(52, 211, 153))
                .into(),
            Some((false, msg)) => text(msg)
                .size(12)
                .color(Color::from_rgb8(248, 113, 113))
                .into(),
            None => text("Paste a YouTube / YT Music link to validate it safely.")
                .size(12)
                .color(Color::from_rgb8(161, 161, 170))
                .into(),
        };

        column![
            text("Download Manager (yt-dlp Sidecar)").size(22),
            consent_row,
            url_row,
            feedback,
        ]
        .spacing(12)
        .into()
    }

    fn view_grouped(&self, by_artist: bool) -> Element<'_, Message> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for t in &self.tracks {
            let key = if by_artist {
                t.artist.clone()
            } else {
                t.genre.clone().unwrap_or_else(|| "Unknown".to_string())
            };
            *counts.entry(key).or_insert(0) += 1;
        }
        let heading = if by_artist {
            "Auto-Organized by Artist"
        } else {
            "Auto-Organized by Genre"
        };
        let list = counts
            .into_iter()
            .fold(Column::new().spacing(6), |col, (name, count)| {
                col.push(stat_card(name, format!("{count} track(s)")))
            });

        column![
            text(heading).size(22),
            scrollable(list).height(Length::Fill)
        ]
        .spacing(12)
        .into()
    }

    fn view_queue(&self, alpha: f32) -> Element<'_, Message> {
        let items =
            self.tracks
                .iter()
                .enumerate()
                .fold(Column::new().spacing(4), |col, (idx, t)| {
                    let active = self.current_index == Some(idx);
                    col.push(
                        button(text(format!("{}\n{}", t.title, t.artist)).size(12))
                            .width(Length::Fill)
                            .padding([6, 10])
                            .style(move |_, _| nav_button_style(active))
                            .on_press(Message::PlayTrack(idx)),
                    )
                });

        container(
            column![
                text(format!("Up Next ({})", self.tracks.len())).size(14),
                scrollable(items).height(Length::Fill),
            ]
            .spacing(8)
            .padding(12),
        )
        .width(Length::Fixed(240.0))
        .height(Length::Fill)
        .style(move |_| glass_panel_style(alpha))
        .into()
    }

    fn view_player_bar(&self, alpha: f32) -> Element<'_, Message> {
        let (title, artist, max_secs) = match self.current_track() {
            Some(t) => (
                t.title.as_str(),
                t.artist.as_str(),
                (t.duration_ms as f32 / 1000.0).max(1.0),
            ),
            None => ("Nothing playing", "Select a track", 1.0),
        };
        let repeat_label = match self.repeat_mode {
            RepeatMode::Off => "Repeat: Off",
            RepeatMode::All => "Repeat: All",
            RepeatMode::One => "Repeat: One",
        };
        let play_label = if self.player.state() == PlaybackState::Playing {
            "Pause"
        } else {
            "Play"
        };

        let left = column![
            text(title).size(14),
            text(artist).size(11).color(Color::from_rgb8(161, 161, 170)),
        ]
        .width(Length::Fixed(240.0));

        let center = column![
            row![
                button(text("Shuffle").size(11))
                    .padding([5, 10])
                    .on_press(Message::SmartShuffle),
                button(text("Prev").size(11))
                    .padding([5, 10])
                    .on_press(Message::PreviousTrack),
                button(text(play_label).size(12))
                    .padding([6, 16])
                    .on_press(Message::TogglePlayPause),
                button(text("Next").size(11))
                    .padding([5, 10])
                    .on_press(Message::NextTrack),
                button(text(repeat_label).size(11))
                    .padding([5, 10])
                    .on_press(Message::CycleRepeat),
            ]
            .spacing(8),
            slider(0.0..=max_secs, self.seek_secs, Message::SeekChanged),
        ]
        .spacing(4)
        .width(Length::Fill);

        let right = row![
            text("Vol").size(11).color(Color::from_rgb8(161, 161, 170)),
            slider(0.0..=1.0, self.volume, Message::VolumeChanged).width(Length::Fixed(90.0)),
            button(text("Queue").size(11))
                .padding([5, 10])
                .on_press(Message::ToggleQueue),
        ]
        .spacing(8);

        container(row![left, center, right].spacing(16).padding([10, 16]))
            .width(Length::Fill)
            .style(move |_| glass_panel_style(alpha))
            .into()
    }
}

fn glass_panel_style(alpha: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(
            18.0 / 255.0,
            18.0 / 255.0,
            24.0 / 255.0,
            alpha,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            width: 1.0,
            radius: 14.0.into(),
        },
        text_color: Some(Color::from_rgb8(245, 245, 247)),
        ..Default::default()
    }
}

fn nav_button_style(active: bool) -> button::Style {
    button::Style {
        background: Some(Background::Color(if active {
            Color::from_rgba(1.0, 1.0, 1.0, 0.12)
        } else {
            Color::TRANSPARENT
        })),
        border: Border {
            color: if active {
                Color::from_rgba(1.0, 1.0, 1.0, 0.14)
            } else {
                Color::TRANSPARENT
            },
            width: 1.0,
            radius: 8.0.into(),
        },
        text_color: if active {
            Color::from_rgb8(255, 255, 255)
        } else {
            Color::from_rgb8(185, 185, 195)
        },
        ..Default::default()
    }
}

fn stat_card<'a>(label: impl Into<String>, value: impl Into<String>) -> Element<'a, Message> {
    container(
        column![
            text(label.into())
                .size(11)
                .color(Color::from_rgb8(161, 161, 170)),
            text(value.into()).size(18),
        ]
        .spacing(4)
        .padding(14),
    )
    .width(Length::Fill)
    .style(|_| container::Style {
        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.05))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            width: 1.0,
            radius: 10.0.into(),
        },
        text_color: Some(Color::from_rgb8(245, 245, 247)),
        ..Default::default()
    })
    .into()
}

fn format_duration_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn demo_tracks() -> Vec<Track> {
    let added_at_ms = now_epoch_ms();
    vec![
        Track {
            id: "demo-1".to_string(),
            title: "Midnight Glass".to_string(),
            artist: "Aurora Vale".to_string(),
            artists: vec!["Aurora Vale".to_string()],
            album: Some("Refraction".to_string()),
            genre: Some("Electronic".to_string()),
            file_path: "tracks/midnight_glass.flac".to_string(),
            duration_ms: 224_000,
            file_size_bytes: 0,
            modified_at_ms: added_at_ms,
            format: "flac".to_string(),
            content_hash: None,
            added_at_ms,
        },
        Track {
            id: "demo-2".to_string(),
            title: "Neon Rain (feat. Kairo)".to_string(),
            artist: "Solis".to_string(),
            artists: vec!["Solis".to_string(), "Kairo".to_string()],
            album: Some("City After 2AM".to_string()),
            genre: Some("Synthwave".to_string()),
            file_path: "tracks/neon_rain.opus".to_string(),
            duration_ms: 198_000,
            file_size_bytes: 0,
            modified_at_ms: added_at_ms,
            format: "opus".to_string(),
            content_hash: None,
            added_at_ms,
        },
        Track {
            id: "demo-3".to_string(),
            title: "Paper Lanterns".to_string(),
            artist: "Hana Mori".to_string(),
            artists: vec!["Hana Mori".to_string()],
            album: Some("Quiet Hours".to_string()),
            genre: Some("Lo-Fi".to_string()),
            file_path: "tracks/paper_lanterns.mp3".to_string(),
            duration_ms: 175_000,
            file_size_bytes: 0,
            modified_at_ms: added_at_ms,
            format: "mp3".to_string(),
            content_hash: None,
            added_at_ms,
        },
        Track {
            id: "demo-4".to_string(),
            title: "Echoes in Jakarta".to_string(),
            artist: "Nusa Sound".to_string(),
            artists: vec!["Nusa Sound".to_string()],
            album: Some("Monsoon".to_string()),
            genre: Some("Ambient".to_string()),
            file_path: "tracks/echoes_in_jakarta.flac".to_string(),
            duration_ms: 263_000,
            file_size_bytes: 0,
            modified_at_ms: added_at_ms,
            format: "flac".to_string(),
            content_hash: None,
            added_at_ms,
        },
    ]
}
