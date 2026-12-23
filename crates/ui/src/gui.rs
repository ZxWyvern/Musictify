//! Native Iced 0.14 desktop GUI shell for Rustune.
//!
//! Four-region layout matching the Spotify desktop reference:
//! - Top global bar (brand, Home button, pill search bar, quick toggles)
//! - Left "Your Library" panel with filter chips and cover tiles
//! - Center main stage with subtle top ambient wash, quick-pick tiles,
//!   featured track card, and horizontal shelf
//! - Right "Queue" panel (toggleable)
//! - Flush bottom player bar with icon transport and slim seek/volume bars

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use iced::alignment::{Horizontal, Vertical};
use iced::keyboard;
use iced::widget::{
    button, column, container, mouse_area, progress_bar, row, rule, scrollable, slider, text,
    text_input, Column, Row, Space,
};
use iced::{
    event, mouse, window, Alignment, Color, Element, Length, Padding, Subscription, Task, Theme,
};
use rustune_audio::{PlaybackCommand, PlaybackState, PlaybackThread};
use rustune_core::normalizer::split_artists;
use rustune_core::{
    AppConfig, DownloadItem, DownloadStatus, PlayEvent, Playlist, PlaylistSource, RepeatMode, Track,
};
use rustune_downloader::{sanitize_filename, validate_youtube_url};
use rustune_library::{
    export_m3u8, export_musicbak, import_musicbak, match_m3u8_to_library, parse_m3u8,
    read_audio_metadata, scan_directory, write_audio_metadata, AudioMetadata, LibraryDb,
};
use rustune_platform::{SystemKeyringStore, TrayState};
use rustune_stats::{compute_patterns, compute_summary, is_valid_scrobble, top_tracks};
use rustune_sync::{YtMusicSync, EXPERIMENTAL_COOKIE_AUTH_WARNING, SESSION_COOKIES_KEY};

use crate::gui_helpers::{
    format_duration_ms, monogram, now_epoch_ms, shuffle_queue_preserving_current,
    track_artists_list, truncate_label,
};

use crate::hot_reload::{Palette, ReloadOutcome, ThemeWatcher, DEFAULT_THEME_FILE};
use crate::icons;
use crate::import_progress::{ImportItemProgress, ImportItemState, ImportProgressHandle};
use crate::importer::{self, ImportReport, SidecarReport, DEFAULT_DOWNLOAD_DIR};
use crate::installer::{self, InstallOptions, UninstallOptions};
use crate::lyrics::{self, FetchedLyrics, LyricsData};
use crate::paths::AppPaths;
use crate::settings::{self, AppSettings};
use crate::style;
use crate::theme::parse_hex_rgb;
use crate::updater::{self, AppUpdateInfo};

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
    Lyrics,
    TagEditor,
}

/// Filter chip shared by the Home stage and Your Library sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryFilter {
    All,
    Playlists,
    Artists,
    Genres,
}

/// Messages processed by [`RustuneApp::update`].
#[derive(Debug, Clone)]
pub enum Message {
    Navigate(View),
    SetFilter(LibraryFilter),
    DragWindow,
    MinimizeWindow,
    ToggleMaximizeWindow,
    CloseWindow,
    ToggleOfflineStrict,
    CheckForAppUpdate,
    AppUpdateChecked(Result<Option<AppUpdateInfo>, String>),
    StartSelfUpdate,
    SelfUpdateFinished(Result<PathBuf, String>),
    OpenUpdateReleaseUrl(String),
    DismissUpdateBanner,
    InstallDirChanged(String),
    ToggleDesktopShortcut,
    ToggleStartMenuShortcut,
    RunUserInstall,
    SkipInstallWizard,
    OpenUninstallView,
    CancelUninstall,
    ToggleUninstallRemoveData,
    RunUninstall,
    TogglePerformanceMode,
    ToggleHotReload,
    HotReloadTick,
    PlaybackTick,
    ToggleQueue,
    ToggleLyricsView,
    RefreshLyrics,
    LyricsFetched(String, Result<Option<FetchedLyrics>, String>),
    QueueDragStart(usize),
    QueueDragEnter(usize),
    QueueDrop,
    QueueRemove(usize),
    ToggleMute,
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
    ImportPlaylistNameChanged(String),
    ImportDirChanged(String),
    RefreshYtDlp,
    InstallOrUpdateYtDlp,
    SidecarFinished(Result<SidecarReport, String>),
    StartImport,
    ImportProgressTick,
    ImportFinished(Result<ImportReport, String>),
    ToggleDownloadQueuePause,
    RetryDownloadItem(String),
    ClearCompletedDownloads,
    ManualImportPathChanged(String),
    RunManualFileImport,
    PlaylistNameChanged(String),
    CreatePlaylist,
    OpenPlaylist(String),
    ClosePlaylist,
    PlayPlaylist(String),
    PlayTrackFromPlaylist(String, usize),
    RequestDelete(String),
    CancelDelete,
    RenameInputChanged(String),
    RenamePlaylist(String),
    DeletePlaylist(String),
    RemoveFromPlaylist(String, String),
    DeleteTrack(String),
    AddCurrentToPlaylist(String),
    SelectGroup(Option<(bool, String)>),
    ToggleTagSelectTrack(String),
    SelectAllTagTracks,
    ClearTagTrackSelection,
    BulkArtistChanged(String),
    BulkAlbumChanged(String),
    BulkGenreChanged(String),
    ApplyBulkTags,
    M3u8PathChanged(String),
    ExportSelectedPlaylistM3u8,
    ImportM3u8IntoPlaylist,
    BackupPathChanged(String),
    ExportMusicbakBackup,
    RestoreMusicbakBackup,
    CookieInputChanged(String),
    SaveYtMusicCookies,
    ClearYtMusicCookies,
    SyncYtMusicWithSession,
}

/// Root Iced application state.
pub struct RustuneApp {
    paths: AppPaths,
    db: LibraryDb,
    player: PlaybackThread,
    palette: Palette,
    theme_watcher: ThemeWatcher,
    hot_reload_enabled: bool,
    active_started_at_ms: Option<i64>,
    tracks: Vec<Track>,
    search_results: Vec<Track>,
    playlists: Vec<Playlist>,
    selected_playlist_id: Option<String>,
    rename_input: String,
    pending_delete: Option<String>,
    current_index: Option<usize>,
    view: View,
    filter: LibraryFilter,
    show_queue: bool,
    dragging_queue_idx: Option<usize>,
    drag_hover_queue_idx: Option<usize>,
    offline_strict: bool,
    performance_mode: bool,
    consent_accepted: bool,
    repeat_mode: RepeatMode,
    seek_secs: f32,
    volume: f32,
    prev_volume: f32,
    search_query: String,
    scan_root: String,
    playlist_name_input: String,
    url_input: String,
    import_playlist_name: String,
    import_output_dir: String,
    yt_dlp_path: Option<PathBuf>,
    yt_dlp_version: Option<String>,
    is_updating_yt_dlp: bool,
    is_importing: bool,
    import_log: Vec<String>,
    import_progress: Option<ImportProgressHandle>,
    import_items: Vec<ImportItemProgress>,
    download_queue: Vec<DownloadItem>,
    active_download_id: Option<String>,
    downloads_paused: bool,
    manual_import_path: String,
    library_roots: Vec<String>,
    last_playback_error: Option<String>,
    last_completed_count: u64,
    playback_watch_ticks: u8,
    status_message: String,
    url_validation_status: Option<(bool, String)>,
    available_update: Option<AppUpdateInfo>,
    update_banner_dismissed: bool,
    update_check_in_flight: bool,
    has_checked_update_this_session: bool,
    is_updating_app: bool,
    app_update_error: Option<String>,
    setup_completed: bool,
    show_install_wizard: bool,
    install_dir_input: String,
    create_desktop_shortcut: bool,
    create_start_menu_shortcut: bool,
    install_error: Option<String>,
    show_uninstall_view: bool,
    uninstall_remove_data: bool,
    uninstall_status: Option<String>,
    active_lyrics: Option<LyricsData>,
    lyrics_loading_track_id: Option<String>,
    lyrics_error: Option<String>,
    last_lyrics_line_idx: Option<usize>,
    lyrics_scroll_id: iced::widget::Id,
    tray_state: TrayState,
    selected_group: Option<(bool, String)>,
    selected_tag_track_ids: HashSet<String>,
    bulk_artist_input: String,
    bulk_album_input: String,
    bulk_genre_input: String,
    m3u8_path_input: String,
    backup_path_input: String,
    cookie_input: String,
    yt_music_session_active: bool,
    yt_music_sync_status: Option<String>,
}

impl Default for RustuneApp {
    fn default() -> Self {
        Self::new()
    }
}

impl RustuneApp {
    /// Initializes the GUI with a persistent SQLite library inside the OS user
    /// data directory, automatically migrating legacy portable data if found.
    pub fn new() -> Self {
        let paths = AppPaths::resolve_and_migrate();
        let (db, storage_label) = match LibraryDb::open(&paths.db_path) {
            Ok(db) => (db, "local library"),
            Err(_) => (
                LibraryDb::open_in_memory().expect("in-memory SQLite library should initialize"),
                "temporary memory",
            ),
        };

        let mut app_settings = settings::load(&paths.settings_path);
        let downloads_str = paths.downloads_dir.to_string_lossy().into_owned();
        let mut settings_updated = false;
        if app_settings.download_dir == DEFAULT_DOWNLOAD_DIR
            || (!Path::new(&app_settings.download_dir).is_dir()
                && app_settings
                    .download_dir
                    .to_ascii_lowercase()
                    .contains("rustune-"))
        {
            app_settings.download_dir = downloads_str.clone();
            settings_updated = true;
        }
        app_settings.library_roots.retain(|root| {
            Path::new(root).is_dir() || !root.to_ascii_lowercase().contains("rustune-")
        });
        if !app_settings
            .library_roots
            .iter()
            .any(|r| r == &downloads_str)
        {
            app_settings.library_roots.push(downloads_str);
            settings_updated = true;
        }
        if settings_updated {
            let _ = settings::save(&paths.settings_path, &app_settings);
        }

        let mut known_roots = settings::collect_roots(&app_settings);
        if !known_roots.contains(&paths.downloads_dir) {
            known_roots.push(paths.downloads_dir.clone());
        }
        if let Err(err) = db.reconcile_library_paths(&known_roots) {
            tracing::warn!(error = %err, "could not reconcile library paths");
        }
        if db.list_play_events(1).is_ok_and(|events| events.is_empty()) {
            for candidate in crate::paths::legacy_candidate_dirs(&paths.data_dir) {
                let legacy_db = candidate.join(crate::paths::DEFAULT_DB_FILE);
                if legacy_db.is_file() {
                    match db.merge_play_history_from(&legacy_db) {
                        Ok(count) if count > 0 => {
                            tracing::info!(
                                count,
                                source = %legacy_db.display(),
                                "migrated listening stats from legacy database"
                            );
                            break;
                        }
                        Ok(_) => {}
                        Err(err) => {
                            tracing::warn!(error = %err, source = %legacy_db.display(), "could not merge legacy stats");
                        }
                    }
                }
            }
        }

        let tracks: Vec<Track> = db
            .list_tracks(0, 500)
            .unwrap_or_default()
            .into_iter()
            .filter(|t| !t.id.starts_with("demo-"))
            .collect();
        let playlists = db.list_playlists().unwrap_or_default();
        let download_queue = db.list_download_queue().unwrap_or_default();
        let current_index = if tracks.is_empty() { None } else { Some(0) };

        let player = PlaybackThread::spawn().expect("audio worker thread should spawn");
        let _ = player.send(PlaybackCommand::SetVolume(0.75));

        let offline_label = if app_settings.offline_strict {
            "on"
        } else {
            "off"
        };

        let mut theme_watcher = ThemeWatcher::new(&paths.theme_path);
        let (palette, status_message) = match theme_watcher.poll() {
            ReloadOutcome::Updated(loaded) => (
                *loaded,
                format!("Loaded theme from {DEFAULT_THEME_FILE} ({storage_label})."),
            ),
            ReloadOutcome::Error(err) => (Palette::default(), format!("{err} ({storage_label}).")),
            ReloadOutcome::Unchanged => (
                Palette::default(),
                format!("Ready ({storage_label}). Offline strict is {offline_label}."),
            ),
        };

        let yt_dlp_path = importer::find_yt_dlp_in(&paths.bin_dir);
        let yt_dlp_version = yt_dlp_path
            .as_deref()
            .and_then(importer::get_yt_dlp_version);

        let default_install = installer::default_user_install_dir();
        let effective_install_dir = if app_settings.install_dir.trim().is_empty() {
            default_install
        } else {
            PathBuf::from(app_settings.install_dir.trim())
        };
        let show_install_wizard = !app_settings.setup_completed
            && !installer::is_running_from_install_dir(&effective_install_dir);

        let m3u8_default = paths
            .data_dir
            .join("playlist.m3u8")
            .to_string_lossy()
            .into_owned();
        let backup_default = paths
            .data_dir
            .join("rustune-backup.musicbak")
            .to_string_lossy()
            .into_owned();

        let yt_music_session_active = YtMusicSync::new(Box::new(SystemKeyringStore::default()))
            .has_session()
            .unwrap_or(false);

        Self {
            paths,
            db,
            player,
            palette,
            theme_watcher,
            hot_reload_enabled: false,
            active_started_at_ms: None,
            search_results: tracks.clone(),
            playlists,
            selected_playlist_id: None,
            rename_input: String::new(),
            pending_delete: None,
            tracks,
            current_index,
            view: View::Home,
            filter: LibraryFilter::All,
            show_queue: true,
            dragging_queue_idx: None,
            drag_hover_queue_idx: None,
            offline_strict: app_settings.offline_strict,
            performance_mode: false,
            consent_accepted: app_settings.consent_accepted,
            repeat_mode: RepeatMode::Off,
            seek_secs: 0.0,
            volume: 0.75,
            prev_volume: 0.75,
            search_query: String::new(),
            scan_root: app_settings
                .library_roots
                .last()
                .cloned()
                .unwrap_or_default(),
            playlist_name_input: String::new(),
            url_input: String::new(),
            import_playlist_name: String::new(),
            import_output_dir: app_settings.download_dir,
            yt_dlp_path,
            yt_dlp_version,
            is_updating_yt_dlp: false,
            is_importing: false,
            import_log: Vec::new(),
            import_progress: None,
            import_items: Vec::new(),
            download_queue,
            active_download_id: None,
            downloads_paused: false,
            manual_import_path: String::new(),
            library_roots: app_settings.library_roots,
            last_playback_error: None,
            last_completed_count: 0,
            // Poll briefly at startup so hardware-audio initialization errors
            // are surfaced even before the first play command.
            playback_watch_ticks: 40,
            status_message,
            url_validation_status: None,
            available_update: None,
            update_banner_dismissed: false,
            update_check_in_flight: false,
            has_checked_update_this_session: false,
            is_updating_app: false,
            app_update_error: None,
            setup_completed: app_settings.setup_completed,
            show_install_wizard,
            install_dir_input: effective_install_dir.to_string_lossy().into_owned(),
            create_desktop_shortcut: true,
            create_start_menu_shortcut: true,
            install_error: None,
            show_uninstall_view: false,
            uninstall_remove_data: false,
            uninstall_status: None,
            active_lyrics: None,
            lyrics_loading_track_id: None,
            lyrics_error: None,
            last_lyrics_line_idx: None,
            lyrics_scroll_id: iced::widget::Id::new("lyrics_scroll"),
            tray_state: TrayState::default(),
            selected_group: None,
            selected_tag_track_ids: HashSet::new(),
            bulk_artist_input: String::new(),
            bulk_album_input: String::new(),
            bulk_genre_input: String::new(),
            m3u8_path_input: m3u8_default,
            backup_path_input: backup_default,
            cookie_input: String::new(),
            yt_music_session_active,
            yt_music_sync_status: None,
        }
    }

    /// Boots the GUI and triggers a background update check when Online.
    pub fn boot() -> (Self, Task<Message>) {
        let mut app = Self::new();
        if !app.offline_strict {
            app.update_check_in_flight = true;
            let task = app.spawn_update_check_task();
            return (app, task);
        }
        (app, Task::none())
    }

    /// Boots directly into the Uninstaller view (used by `--uninstall`).
    pub fn boot_uninstall() -> (Self, Task<Message>) {
        let mut app = Self::new();
        app.show_install_wizard = false;
        app.show_uninstall_view = true;
        (app, Task::none())
    }

    fn spawn_update_check_task(&self) -> Task<Message> {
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

    fn sync_lyrics_for_current_track(&mut self, force_refresh: bool) -> Task<Message> {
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

    pub fn title(&self) -> String {
        match self.current_track() {
            Some(t) => format!("Rustune: {} by {}", t.title, t.artist),
            None => "Rustune".to_string(),
        }
    }

    pub fn theme(&self) -> Theme {
        Theme::Dark
    }

    fn settings_snapshot(&self) -> AppSettings {
        let download_dir = self.import_output_dir.trim();
        AppSettings {
            library_roots: self.library_roots.clone(),
            download_dir: if download_dir.is_empty() {
                self.paths.downloads_dir.to_string_lossy().into_owned()
            } else {
                download_dir.to_string()
            },
            offline_strict: self.offline_strict,
            consent_accepted: self.consent_accepted,
            setup_completed: self.setup_completed,
            install_dir: self.install_dir_input.trim().to_string(),
        }
    }

    fn persist_settings(&self) {
        if let Err(err) = settings::save(&self.paths.settings_path, &self.settings_snapshot()) {
            tracing::warn!(error = %err, path = %self.paths.settings_path.display(), "could not persist settings");
        }
    }

    fn remember_library_root(&mut self, root: &Path) {
        let normalized = settings::normalize_root(root);
        let text = normalized.to_string_lossy().into_owned();
        if !self.library_roots.iter().any(|existing| existing == &text) {
            self.library_roots.push(text);
        }
    }

    fn resolve_track_path(&self, file_path: &str) -> Option<PathBuf> {
        let mut roots = settings::collect_roots(&self.settings_snapshot());
        if !roots.contains(&self.paths.downloads_dir) {
            roots.push(self.paths.downloads_dir.clone());
        }
        settings::resolve_track_path(file_path, &roots)
    }

    fn play_track_file(&mut self, file_path: &str, title: &str) -> bool {
        let Some(resolved) = self.resolve_track_path(file_path) else {
            let message = format!("Could not find audio file for \"{title}\": {file_path}");
            tracing::warn!(file_path, title, "track file missing on disk");
            self.last_playback_error = Some(message.clone());
            self.status_message = message;
            return false;
        };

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
                tracing::error!(error = %err, path = %resolved.display(), "failed to start playback");
                self.last_playback_error = Some(message.clone());
                self.status_message = message;
                false
            }
        }
    }

    /// Polls live playback progress (250ms) and optionally `rustune_theme.json` (500ms).
    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = Vec::new();
        if self.hot_reload_enabled {
            subs.push(
                iced::time::every(Duration::from_millis(500)).map(|_| Message::HotReloadTick),
            );
        }
        if self.player.state() != PlaybackState::Stopped || self.playback_watch_ticks > 0 {
            subs.push(iced::time::every(Duration::from_millis(250)).map(|_| Message::PlaybackTick));
        }
        if self.is_importing {
            subs.push(
                iced::time::every(Duration::from_millis(150)).map(|_| Message::ImportProgressTick),
            );
        }
        if self.dragging_queue_idx.is_some() {
            subs.push(event::listen_with(|ev, _, _| match ev {
                event::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::QueueDrop)
                }
                _ => None,
            }));
        }
        subs.push(event::listen_with(|ev, _, _| match ev {
            event::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(named),
                ..
            }) => match named {
                keyboard::key::Named::MediaPlayPause => Some(Message::TogglePlayPause),
                keyboard::key::Named::MediaTrackNext => Some(Message::NextTrack),
                keyboard::key::Named::MediaTrackPrevious => Some(Message::PreviousTrack),
                _ => None,
            },
            _ => None,
        }));
        Subscription::batch(subs)
    }

    fn current_track(&self) -> Option<&Track> {
        self.current_index.and_then(|i| self.tracks.get(i))
    }

    fn sleeve_color(&self, idx: usize) -> Color {
        let len = self.palette.sleeve_palette.len();
        if len == 0 {
            return Color::from_rgb8(36, 56, 80);
        }
        let hex = &self.palette.sleeve_palette[idx % len];
        let (r, g, b) = parse_hex_rgb(hex).unwrap_or((36, 56, 80));
        Color::from_rgb8(r, g, b)
    }

    fn ambient_color(&self) -> Color {
        self.sleeve_color(self.current_index.unwrap_or(0))
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Navigate(view) => {
                self.view = view;
                if view == View::Search {
                    self.refresh_search();
                }
            }
            Message::SetFilter(filter) => {
                self.filter = filter;
            }
            Message::DragWindow => {
                return window::oldest().and_then(window::drag);
            }
            Message::MinimizeWindow => {
                return window::oldest().and_then(|id| window::minimize(id, true));
            }
            Message::ToggleMaximizeWindow => {
                return window::oldest().and_then(window::toggle_maximize);
            }
            Message::CloseWindow => {
                return window::oldest().and_then(window::close);
            }
            Message::ToggleOfflineStrict => {
                self.offline_strict = !self.offline_strict;
                self.status_message = if self.offline_strict {
                    "Offline strict enabled. Outbound network requests are blocked.".to_string()
                } else {
                    "Offline strict disabled. Link validation is available.".to_string()
                };
                self.persist_settings();
                if !self.offline_strict
                    && !self.has_checked_update_this_session
                    && !self.update_check_in_flight
                {
                    self.update_check_in_flight = true;
                    let update_task = self.spawn_update_check_task();
                    let lyrics_task = self.sync_lyrics_for_current_track(false);
                    return Task::batch([update_task, lyrics_task]);
                }
                if !self.offline_strict {
                    return self.sync_lyrics_for_current_track(false);
                }
            }
            Message::CheckForAppUpdate => {
                if !self.offline_strict && !self.update_check_in_flight {
                    self.update_check_in_flight = true;
                    return self.spawn_update_check_task();
                }
            }
            Message::AppUpdateChecked(result) => {
                self.update_check_in_flight = false;
                self.has_checked_update_this_session = true;
                match result {
                    Ok(Some(info)) => {
                        self.update_banner_dismissed = false;
                        self.status_message = format!(
                            "Update available: v{} (current v{}). Please update immediately.",
                            info.latest_version, info.current_version
                        );
                        self.available_update = Some(info);
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::debug!(error = %err, "app update check did not complete");
                    }
                }
            }
            Message::StartSelfUpdate => {
                if self.is_updating_app || self.offline_strict {
                    return Task::none();
                }
                let Some(info) = self.available_update.clone() else {
                    return Task::none();
                };
                self.is_updating_app = true;
                self.app_update_error = None;
                self.status_message = format!(
                    "Downloading & verifying Rustune v{} (SHA-256)...",
                    info.latest_version
                );
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            updater::download_and_apply_update(&info, false)
                        })
                        .await
                        .unwrap_or_else(|err| Err(format!("Update task failed: {err}")))
                    },
                    Message::SelfUpdateFinished,
                );
            }
            Message::SelfUpdateFinished(result) => {
                self.is_updating_app = false;
                match result {
                    Ok(updated_exe) => {
                        if let Err(err) = std::process::Command::new(&updated_exe).spawn() {
                            self.app_update_error = Some(format!(
                                "Updated binary installed at {}, but could not relaunch: {err}",
                                updated_exe.display()
                            ));
                        } else {
                            return window::oldest().and_then(window::close);
                        }
                    }
                    Err(err) => {
                        self.app_update_error = Some(err.clone());
                        self.status_message = err;
                    }
                }
            }
            Message::OpenUpdateReleaseUrl(url) => {
                if let Err(err) = updater::open_release_page(&url) {
                    self.status_message = err;
                }
            }
            Message::DismissUpdateBanner => {
                self.update_banner_dismissed = true;
            }
            Message::InstallDirChanged(val) => {
                self.install_dir_input = val;
            }
            Message::ToggleDesktopShortcut => {
                self.create_desktop_shortcut = !self.create_desktop_shortcut;
            }
            Message::ToggleStartMenuShortcut => {
                self.create_start_menu_shortcut = !self.create_start_menu_shortcut;
            }
            Message::RunUserInstall => {
                let target_dir = if self.install_dir_input.trim().is_empty() {
                    installer::default_user_install_dir()
                } else {
                    PathBuf::from(self.install_dir_input.trim())
                };
                self.install_dir_input = target_dir.to_string_lossy().into_owned();
                let opts = InstallOptions {
                    install_dir: target_dir.clone(),
                    create_desktop_shortcut: self.create_desktop_shortcut,
                    create_start_menu_shortcut: self.create_start_menu_shortcut,
                };
                match installer::install_to_user_dir(&opts) {
                    Ok(report) => {
                        self.setup_completed = true;
                        self.show_install_wizard = false;
                        self.install_error = None;
                        self.persist_settings();
                        if !installer::is_running_from_install_dir(&report.install_dir)
                            && report.gui_exe.is_file()
                            && std::process::Command::new(&report.gui_exe).spawn().is_ok()
                        {
                            return window::oldest().and_then(window::close);
                        }
                        self.status_message = format!(
                            "Installed to {} ({} shortcut(s) created).",
                            report.install_dir.display(),
                            report.shortcuts_created
                        );
                    }
                    Err(err) => {
                        self.install_error = Some(err.clone());
                        self.status_message = err;
                    }
                }
            }
            Message::SkipInstallWizard => {
                self.setup_completed = true;
                self.show_install_wizard = false;
                self.persist_settings();
                self.status_message = "Running in portable mode.".to_string();
            }
            Message::OpenUninstallView => {
                self.show_uninstall_view = true;
                self.uninstall_status = None;
            }
            Message::CancelUninstall => {
                self.show_uninstall_view = false;
                self.uninstall_status = None;
            }
            Message::ToggleUninstallRemoveData => {
                self.uninstall_remove_data = !self.uninstall_remove_data;
            }
            Message::RunUninstall => {
                let install_dir = if self.install_dir_input.trim().is_empty() {
                    installer::default_user_install_dir()
                } else {
                    PathBuf::from(self.install_dir_input.trim())
                };
                let opts = UninstallOptions {
                    install_dir,
                    data_dir: self.paths.data_dir.clone(),
                    remove_user_data: self.uninstall_remove_data,
                };
                match installer::uninstall_rustune(&opts) {
                    Ok(_) => {
                        return window::oldest().and_then(window::close);
                    }
                    Err(err) => {
                        self.uninstall_status = Some(err);
                    }
                }
            }
            Message::TogglePerformanceMode => {
                self.performance_mode = !self.performance_mode;
                self.status_message = if self.performance_mode {
                    "Reduced blur enabled for lower GPU usage.".to_string()
                } else {
                    "Ambient gradients enabled.".to_string()
                };
            }
            Message::ToggleHotReload => {
                self.hot_reload_enabled = !self.hot_reload_enabled;
                if self.hot_reload_enabled {
                    match self.theme_watcher.ensure_template_file() {
                        Ok(created) => {
                            if let ReloadOutcome::Updated(next) = self.theme_watcher.poll() {
                                self.palette = *next;
                            }
                            self.status_message = if created {
                                format!(
                                    "Hot reload on. Created {DEFAULT_THEME_FILE}; save to preview live."
                                )
                            } else {
                                format!("Hot reload on. Watching {DEFAULT_THEME_FILE}.")
                            };
                        }
                        Err(err) => {
                            self.hot_reload_enabled = false;
                            self.status_message = err;
                        }
                    }
                } else {
                    self.status_message = "Hot reload off.".to_string();
                }
            }
            Message::HotReloadTick => match self.theme_watcher.poll() {
                ReloadOutcome::Updated(next) => {
                    self.palette = *next;
                    self.status_message = format!("Theme reloaded from {DEFAULT_THEME_FILE}.");
                }
                ReloadOutcome::Error(err) => {
                    self.status_message = err;
                }
                ReloadOutcome::Unchanged => {}
            },
            Message::PlaybackTick => {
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
                        return self.sync_lyrics_for_current_track(false);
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
            Message::ImportProgressTick => {
                if let Some(handle) = &self.import_progress {
                    self.import_items = handle.snapshot();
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
            Message::LyricsFetched(track_id, result) => {
                if self.lyrics_loading_track_id.as_deref() == Some(track_id.as_str()) {
                    self.lyrics_loading_track_id = None;
                }
                match result {
                    Ok(Some(fetched)) => {
                        let _ = self.db.upsert_track_lyrics(
                            &track_id,
                            fetched.synced_lrc.as_deref(),
                            fetched.plain_lyrics.as_deref(),
                            &fetched.source,
                            now_epoch_ms(),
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
                        if self.current_track().is_some_and(|t| t.id == track_id) {
                            self.active_lyrics = None;
                            self.lyrics_error =
                                Some("No lyrics found for this track on LRCLIB.".to_string());
                        }
                    }
                    Err(err) => {
                        if self.current_track().is_some_and(|t| t.id == track_id) {
                            self.lyrics_error = Some(err);
                        }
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
            Message::AcceptConsent => {
                self.consent_accepted = true;
                self.status_message = "Personal archiving notice accepted.".to_string();
                self.persist_settings();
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
                return self.sync_lyrics_for_current_track(false);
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
                return self.sync_lyrics_for_current_track(false);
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
                return self.sync_lyrics_for_current_track(false);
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
                self.seek_secs = secs;
                let _ = self
                    .player
                    .send(PlaybackCommand::SeekMs((secs * 1000.0) as u64));
            }
            Message::VolumeChanged(vol) => {
                self.volume = vol;
                if vol > 0.001 {
                    self.prev_volume = vol;
                }
                let _ = self.player.send(PlaybackCommand::SetVolume(vol));
            }
            Message::SearchQueryChanged(query) => {
                self.search_query = query;
                if self.view != View::Search && !self.search_query.is_empty() {
                    self.view = View::Search;
                }
                self.refresh_search();
            }
            Message::ScanRootChanged(path) => {
                self.scan_root = path;
            }
            Message::RunScan => {
                if self.scan_root.trim().is_empty() {
                    self.status_message =
                        "Enter a folder path to scan for audio files.".to_string();
                } else {
                    let path = settings::normalize_root(Path::new(self.scan_root.trim()));
                    match scan_directory(&self.db, &path) {
                        Ok(summary) => {
                            self.scan_root = path.to_string_lossy().into_owned();
                            self.remember_library_root(&path);
                            self.persist_settings();
                            self.tracks = self.db.list_tracks(0, 500).unwrap_or_default();
                            self.refresh_search();
                            self.status_message = format!(
                                "Scanned {} files: {} added, {} skipped.",
                                summary.discovered, summary.indexed, summary.skipped
                            );
                        }
                        Err(err) => {
                            self.status_message = format!("Could not scan folder: {err}");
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
                        "Blocked while offline strict is enabled. Toggle it in the top bar."
                            .to_string(),
                    ));
                } else if !self.consent_accepted {
                    self.url_validation_status = Some((
                        false,
                        "Accept the personal archiving notice above first.".to_string(),
                    ));
                } else {
                    match validate_youtube_url(self.url_input.trim()) {
                        Ok(url) => {
                            let safe = sanitize_filename(url.as_str());
                            let kind = if importer::is_playlist_url(url.as_str()) {
                                "playlist"
                            } else {
                                "track"
                            };
                            self.url_validation_status = Some((
                                true,
                                format!(
                                    "Valid {kind} link from {}. Safe key: {safe}",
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
            Message::ImportPlaylistNameChanged(name) => {
                self.import_playlist_name = name;
            }
            Message::ImportDirChanged(dir) => {
                self.import_output_dir = dir;
                if !self.import_output_dir.trim().is_empty() {
                    self.persist_settings();
                }
            }
            Message::RefreshYtDlp => {
                self.yt_dlp_path = importer::find_yt_dlp_in(&self.paths.bin_dir);
                self.yt_dlp_version = self
                    .yt_dlp_path
                    .as_deref()
                    .and_then(importer::get_yt_dlp_version);
                self.status_message = match (&self.yt_dlp_path, &self.yt_dlp_version) {
                    (Some(p), Some(v)) => format!("Found yt-dlp {v} at {}.", p.display()),
                    (Some(p), None) => format!("Found yt-dlp at {}.", p.display()),
                    (None, _) => {
                        "yt-dlp not found. Click Install yt-dlp to download it.".to_string()
                    }
                };
            }
            Message::InstallOrUpdateYtDlp => {
                if self.is_updating_yt_dlp {
                    return Task::none();
                }
                if self.offline_strict {
                    self.url_validation_status = Some((
                        false,
                        "Turn off Offline strict in the top bar before installing or updating yt-dlp."
                            .to_string(),
                    ));
                    return Task::none();
                }
                if !self.consent_accepted {
                    self.url_validation_status = Some((
                        false,
                        "Accept the personal archiving notice first.".to_string(),
                    ));
                    return Task::none();
                }
                let offline_strict = self.offline_strict;
                let consent_accepted = self.consent_accepted;
                let bin_dir = self.paths.bin_dir.clone();
                self.is_updating_yt_dlp = true;
                let action = if self.yt_dlp_path.is_some() {
                    "Updating yt-dlp (SHA-256 verified)..."
                } else {
                    "Downloading yt-dlp from official GitHub Releases (SHA-256 verified)..."
                };
                self.status_message = action.to_string();
                self.url_validation_status = Some((true, action.to_string()));
                return Task::perform(
                    async move {
                        let res = tokio::task::spawn_blocking(move || {
                            importer::install_or_update_yt_dlp_in(
                                &bin_dir,
                                offline_strict,
                                consent_accepted,
                            )
                        })
                        .await;
                        match res {
                            Ok(inner) => inner,
                            Err(e) => Err(format!("yt-dlp install task failed: {e}")),
                        }
                    },
                    Message::SidecarFinished,
                );
            }
            Message::SidecarFinished(result) => {
                self.is_updating_yt_dlp = false;
                match result {
                    Ok(report) => {
                        self.yt_dlp_path = Some(report.binary_path.clone());
                        self.yt_dlp_version = report.version.clone();
                        let verb = if report.was_update {
                            "Updated"
                        } else {
                            "Installed"
                        };
                        let ver_txt = report
                            .version
                            .as_deref()
                            .map(|v| format!(" ({v})"))
                            .unwrap_or_default();
                        let msg = format!(
                            "{verb} verified yt-dlp{ver_txt} at {}.",
                            report.binary_path.display()
                        );
                        self.import_log.insert(0, msg.clone());
                        self.url_validation_status = Some((true, msg.clone()));
                        self.status_message = msg;
                    }
                    Err(err) => {
                        self.import_log.insert(0, err.clone());
                        self.url_validation_status = Some((false, err.clone()));
                        self.status_message = err;
                    }
                }
            }
            Message::ToggleDownloadQueuePause => {
                self.downloads_paused = !self.downloads_paused;
                self.status_message = if self.downloads_paused {
                    "Download queue paused. New URLs will wait in persistent queue.".to_string()
                } else {
                    "Download queue resumed.".to_string()
                };
            }
            Message::RetryDownloadItem(item_id) => {
                if let Some(mut item) = self
                    .download_queue
                    .iter()
                    .find(|i| i.id == item_id)
                    .cloned()
                {
                    item.attempts = item.attempts.saturating_add(1);
                    item.updated_at_ms = now_epoch_ms();
                    item.status = DownloadStatus::Queued;
                    let _ = self.db.enqueue_download(&item);
                    self.download_queue = self.db.list_download_queue().unwrap_or_default();
                    self.url_input = item.url;
                    self.downloads_paused = false;
                    return self.update(Message::StartImport);
                }
            }
            Message::ClearCompletedDownloads => {
                let _ = self.db.clear_completed_downloads();
                self.download_queue = self.db.list_download_queue().unwrap_or_default();
                self.status_message = "Cleared completed download history.".to_string();
            }
            Message::ManualImportPathChanged(val) => {
                self.manual_import_path = val;
            }
            Message::RunManualFileImport => {
                let raw = self.manual_import_path.trim().trim_matches('"').to_string();
                if raw.is_empty() {
                    self.url_validation_status = Some((
                        false,
                        "Enter a local audio file path (.mp3, .flac, .m4a, .opus, .ogg)."
                            .to_string(),
                    ));
                    return Task::none();
                }
                let dest_dir = self.paths.downloads_dir.clone();
                match importer::manual_import_audio_file(Path::new(&raw), &dest_dir) {
                    Ok(copied_path) => {
                        let _ = scan_directory(&self.db, &dest_dir);
                        self.tracks = self.db.list_tracks(0, 500).unwrap_or_default();
                        self.refresh_search();
                        self.manual_import_path.clear();
                        let msg = format!(
                            "Imported local file into library: {}",
                            copied_path.display()
                        );
                        self.status_message = msg.clone();
                        self.url_validation_status = Some((true, msg));
                    }
                    Err(err) => {
                        self.url_validation_status = Some((false, err.clone()));
                        self.status_message = err;
                    }
                }
            }
            Message::StartImport => {
                if self.downloads_paused {
                    let now_ms = now_epoch_ms();
                    let raw_url = self.url_input.trim().to_string();
                    if let Err(err) = validate_youtube_url(&raw_url) {
                        self.url_validation_status = Some((false, format!("Rejected: {err}")));
                        return Task::none();
                    }
                    let item = DownloadItem {
                        id: format!("dl-{now_ms}"),
                        url: raw_url,
                        target_filename: self.import_playlist_name.trim().to_string(),
                        status: DownloadStatus::Queued,
                        attempts: 0,
                        progress: 0.0,
                        created_at_ms: now_ms,
                        updated_at_ms: now_ms,
                    };
                    let _ = self.db.enqueue_download(&item);
                    self.download_queue = self.db.list_download_queue().unwrap_or_default();
                    self.url_validation_status = Some((
                        true,
                        "Queue is paused — added URL to persistent queue.".to_string(),
                    ));
                    return Task::none();
                }
                if self.is_importing || self.is_updating_yt_dlp {
                    return Task::none();
                }
                if self.offline_strict {
                    self.url_validation_status = Some((
                        false,
                        "Turn off Offline strict in the top bar before importing from YouTube."
                            .to_string(),
                    ));
                    return Task::none();
                }
                if !self.consent_accepted {
                    self.url_validation_status = Some((
                        false,
                        "Accept the personal archiving notice first.".to_string(),
                    ));
                    return Task::none();
                }
                let raw_url = self.url_input.trim().to_string();
                if let Err(err) = validate_youtube_url(&raw_url) {
                    self.url_validation_status = Some((false, format!("Rejected: {err}")));
                    return Task::none();
                }
                let pl_name = {
                    let trimmed = self.import_playlist_name.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                };
                if !importer::is_playlist_url(&raw_url) {
                    if let Ok(video_id) = rustune_downloader::extract_yt_video_id(&raw_url) {
                        if let Ok(Some(existing)) = self.db.find_track_by_yt_video_id(&video_id) {
                            if let Some(name) = &pl_name {
                                let target_pl = self
                                    .playlists
                                    .iter()
                                    .find(|p| p.name.eq_ignore_ascii_case(name))
                                    .map(|p| p.id.clone())
                                    .unwrap_or_else(|| {
                                        let now_ms = now_epoch_ms();
                                        let pl_id = format!("pl-yt-{now_ms}");
                                        let pl = Playlist {
                                            id: pl_id.clone(),
                                            name: name.clone(),
                                            description: Some("Imported from YouTube".to_string()),
                                            source: PlaylistSource::Local,
                                            track_ids: Vec::new(),
                                            created_at_ms: now_ms,
                                            updated_at_ms: now_ms,
                                        };
                                        let _ = self.db.create_playlist(&pl);
                                        pl_id
                                    });
                                let _ = self.db.add_track_to_playlist(&target_pl, &existing.id);
                                self.playlists = self.db.list_playlists().unwrap_or_default();
                            }
                            let msg = format!(
                                "Already in library: {} (skipped re-download via yt_video_id).",
                                existing.title
                            );
                            self.status_message = msg.clone();
                            self.url_validation_status = Some((true, msg));
                            return Task::none();
                        }
                    }
                }
                let out_dir = if self.import_output_dir.trim().is_empty() {
                    self.paths.downloads_dir.clone()
                } else {
                    settings::normalize_root(Path::new(self.import_output_dir.trim()))
                };
                self.import_output_dir = out_dir.to_string_lossy().into_owned();
                self.remember_library_root(&out_dir);
                self.persist_settings();
                let existing_bin = self
                    .yt_dlp_path
                    .clone()
                    .or_else(|| importer::find_yt_dlp_in(&self.paths.bin_dir));
                let bin_dir = self.paths.bin_dir.clone();
                let offline_strict = self.offline_strict;
                let consent_accepted = self.consent_accepted;
                let progress = ImportProgressHandle::new();
                self.import_progress = Some(progress.clone());
                self.import_items.clear();
                self.is_importing = true;
                let now_ms = now_epoch_ms();
                let dl_id = format!("dl-{now_ms}");
                let dl_item = DownloadItem {
                    id: dl_id.clone(),
                    url: raw_url.clone(),
                    target_filename: pl_name.clone().unwrap_or_else(|| "single".to_string()),
                    status: DownloadStatus::Downloading,
                    attempts: 1,
                    progress: 0.0,
                    created_at_ms: now_ms,
                    updated_at_ms: now_ms,
                };
                let _ = self.db.enqueue_download(&dl_item);
                self.download_queue = self.db.list_download_queue().unwrap_or_default();
                self.active_download_id = Some(dl_id);
                self.status_message = if existing_bin.is_some() {
                    "Downloading from YouTube in the background...".to_string()
                } else {
                    "Downloading yt-dlp first, then importing from YouTube...".to_string()
                };
                self.url_validation_status = Some((true, self.status_message.clone()));
                return Task::perform(
                    async move {
                        let res = tokio::task::spawn_blocking(move || {
                            let binary = match existing_bin {
                                Some(path) => path,
                                None => match importer::install_or_update_yt_dlp_in(
                                    &bin_dir,
                                    offline_strict,
                                    consent_accepted,
                                ) {
                                    Ok(report) => report.binary_path,
                                    Err(err) => {
                                        let msg = format!("Could not install yt-dlp: {err}");
                                        progress.record_error(None, &msg);
                                        return Err(err);
                                    }
                                },
                            };
                            importer::run_import(binary, raw_url, out_dir, pl_name, progress)
                        })
                        .await;
                        match res {
                            Ok(inner) => inner,
                            Err(e) => Err(format!("Import task failed: {e}")),
                        }
                    },
                    Message::ImportFinished,
                );
            }
            Message::ImportFinished(result) => {
                let finished_handle = self.import_progress.take();
                let active_dl_id = self.active_download_id.take();
                self.is_importing = false;
                if let Some(handle) = &finished_handle {
                    self.import_items = handle.snapshot();
                }
                if let Some(dl_id) = active_dl_id {
                    if let Some(mut item) =
                        self.download_queue.iter().find(|i| i.id == dl_id).cloned()
                    {
                        item.updated_at_ms = now_epoch_ms();
                        match &result {
                            Ok(_) => {
                                item.status = DownloadStatus::Completed;
                                item.progress = 1.0;
                            }
                            Err(err) => {
                                item.status = DownloadStatus::Failed {
                                    reason: err.clone(),
                                };
                            }
                        }
                        let _ = self.db.enqueue_download(&item);
                        self.download_queue = self.db.list_download_queue().unwrap_or_default();
                    }
                }
                match result {
                    Ok(report) => {
                        self.remember_library_root(&report.output_dir);
                        self.persist_settings();
                        let before_ids: std::collections::HashSet<String> =
                            self.tracks.iter().map(|t| t.id.clone()).collect();
                        let scan_msg = match scan_directory(&self.db, &report.output_dir) {
                            Ok(summary) => {
                                let scanned = self.db.list_tracks(0, 500).unwrap_or_default();
                                for mut track in scanned {
                                    let Some(audio_path) = settings::resolve_track_path(
                                        &track.file_path,
                                        std::slice::from_ref(&report.output_dir),
                                    ) else {
                                        continue;
                                    };
                                    if !audio_path.starts_with(&report.output_dir) {
                                        continue;
                                    }
                                    if let Some(meta) =
                                        rustune_library::read_yt_dlp_sidecar_metadata(&audio_path)
                                    {
                                        if let Some(title) = meta.title {
                                            track.title = title;
                                        }
                                        if let Some(artist) = meta.artist {
                                            track.artists = vec![artist.clone()];
                                            track.artist = artist;
                                        }
                                        if let Some(album) = meta.album {
                                            track.album = Some(album);
                                        }
                                        if let Some(dur) = meta.duration_ms {
                                            track.duration_ms = dur;
                                        }
                                        let _ = self.db.upsert_track(&track);
                                        if let Some(stem) =
                                            audio_path.file_stem().and_then(|s| s.to_str())
                                        {
                                            let _ = self.db.set_track_yt_video_id(&track.id, stem);
                                        }
                                    }
                                }
                                self.tracks = self.db.list_tracks(0, 500).unwrap_or_default();
                                self.refresh_search();
                                if let Some(name) = report.playlist_name.clone() {
                                    let now_ms = now_epoch_ms();
                                    let pl_id = format!("pl-yt-{now_ms}");
                                    let pl = Playlist {
                                        id: pl_id.clone(),
                                        name: name.clone(),
                                        description: None,
                                        source: PlaylistSource::YouTubeMusic {
                                            external_id: pl_id.clone(),
                                        },
                                        track_ids: Vec::new(),
                                        created_at_ms: now_ms,
                                        updated_at_ms: now_ms,
                                    };
                                    if self.db.create_playlist(&pl).is_ok() {
                                        for track in &self.tracks {
                                            if !before_ids.contains(&track.id) {
                                                let _ = self
                                                    .db
                                                    .add_track_to_playlist(&pl_id, &track.id);
                                            }
                                        }
                                        self.playlists =
                                            self.db.list_playlists().unwrap_or_default();
                                    }
                                }
                                format!(
                                    "Indexed {} new track(s) from {}.",
                                    summary.indexed,
                                    report.output_dir.display()
                                )
                            }
                            Err(e) => format!("Downloaded, but folder scan failed: {e}"),
                        };
                        let kind = if report.is_playlist {
                            "Playlist"
                        } else {
                            "Track"
                        };
                        let line = if report.failed > 0 {
                            format!(
                                "{kind} imported with {} failed ({} succeeded). {scan_msg}",
                                report.failed, report.succeeded
                            )
                        } else {
                            format!("{kind} imported. {scan_msg}")
                        };
                        self.import_log.insert(0, line.clone());
                        self.url_validation_status = Some((true, line.clone()));
                        self.status_message = line;
                        self.url_input.clear();
                    }
                    Err(err) => {
                        if let Some(handle) = &finished_handle {
                            if self.import_items.is_empty() {
                                handle.record_error(None, &err);
                                self.import_items = handle.snapshot();
                            }
                        }
                        self.import_log.insert(0, err.clone());
                        self.url_validation_status = Some((false, err.clone()));
                        self.status_message = err;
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
                            self.status_message = format!("Created playlist \"{name}\".");
                        }
                        Err(err) => {
                            self.status_message = format!("Could not create playlist: {err}");
                        }
                    }
                }
            }
            Message::AddCurrentToPlaylist(playlist_id) => {
                if let Some(track) = self.current_track().cloned() {
                    match self.db.add_track_to_playlist(&playlist_id, &track.id) {
                        Ok(()) => {
                            self.playlists = self.db.list_playlists().unwrap_or_default();
                            self.status_message = format!("Added \"{}\" to playlist.", track.title);
                        }
                        Err(err) => {
                            self.status_message = format!("Could not add track: {err}");
                        }
                    }
                } else {
                    self.status_message = "Select a track first.".to_string();
                }
            }
            Message::OpenPlaylist(playlist_id) => {
                self.rename_input = self
                    .playlists
                    .iter()
                    .find(|pl| pl.id == playlist_id)
                    .map(|pl| pl.name.clone())
                    .unwrap_or_default();
                self.pending_delete = None;
                self.selected_playlist_id = Some(playlist_id);
                self.view = View::Playlists;
            }
            Message::RequestDelete(key) => {
                self.pending_delete = Some(key);
            }
            Message::SelectGroup(group) => {
                if let Some((by_artist, _)) = &group {
                    self.view = if *by_artist {
                        View::Artists
                    } else {
                        View::Formats
                    };
                }
                self.selected_group = group;
            }
            Message::ToggleTagSelectTrack(id) => {
                if !self.selected_tag_track_ids.remove(&id) {
                    self.selected_tag_track_ids.insert(id);
                }
            }
            Message::SelectAllTagTracks => {
                self.selected_tag_track_ids = self.tracks.iter().map(|t| t.id.clone()).collect();
            }
            Message::ClearTagTrackSelection => {
                self.selected_tag_track_ids.clear();
            }
            Message::BulkArtistChanged(val) => {
                self.bulk_artist_input = val;
            }
            Message::BulkAlbumChanged(val) => {
                self.bulk_album_input = val;
            }
            Message::BulkGenreChanged(val) => {
                self.bulk_genre_input = val;
            }
            Message::ApplyBulkTags => {
                if self.selected_tag_track_ids.is_empty() {
                    self.status_message = "Select at least one track to edit tags.".to_string();
                    return Task::none();
                }
                let artist_in = self.bulk_artist_input.trim().to_string();
                let album_in = self.bulk_album_input.trim().to_string();
                let genre_in = self.bulk_genre_input.trim().to_string();
                if artist_in.is_empty() && album_in.is_empty() && genre_in.is_empty() {
                    self.status_message =
                        "Enter at least one field (Artist, Album, or Genre) to apply.".to_string();
                    return Task::none();
                }
                let mut updated = 0usize;
                let mut tagged_files = 0usize;
                let ids = self.selected_tag_track_ids.clone();
                for mut track in self.tracks.clone() {
                    if !ids.contains(&track.id) {
                        continue;
                    }
                    if !artist_in.is_empty() {
                        track.artists = split_artists(&artist_in);
                        track.artist = artist_in.clone();
                    }
                    if !album_in.is_empty() {
                        track.album = Some(album_in.clone());
                    }
                    if !genre_in.is_empty() {
                        track.genre = Some(genre_in.clone());
                    }
                    if self.db.upsert_track(&track).is_ok() {
                        updated += 1;
                    }
                    if let Some(audio_path) = self.resolve_track_path(&track.file_path) {
                        let existing = read_audio_metadata(&audio_path);
                        let meta = AudioMetadata {
                            title: existing.title.or_else(|| Some(track.title.clone())),
                            artist: if artist_in.is_empty() {
                                existing.artist
                            } else {
                                Some(artist_in.clone())
                            },
                            album: if album_in.is_empty() {
                                existing.album
                            } else {
                                Some(album_in.clone())
                            },
                            genre: if genre_in.is_empty() {
                                existing.genre
                            } else {
                                Some(genre_in.clone())
                            },
                            duration_ms: existing.duration_ms,
                            has_cover_art: existing.has_cover_art,
                        };
                        if write_audio_metadata(&audio_path, &meta).is_ok() {
                            tagged_files += 1;
                        }
                    }
                }
                self.tracks = self.db.list_tracks(0, 500).unwrap_or_default();
                self.refresh_search();
                self.status_message = format!(
                    "Updated tags for {updated} track(s) in library ({tagged_files} audio file(s) tagged)."
                );
            }
            Message::M3u8PathChanged(val) => {
                self.m3u8_path_input = val;
            }
            Message::ExportSelectedPlaylistM3u8 => {
                let out_path = PathBuf::from(self.m3u8_path_input.trim().trim_matches('"'));
                let Some(pl) = self
                    .selected_playlist_id
                    .as_deref()
                    .and_then(|id| self.playlists.iter().find(|p| p.id == id))
                    .or_else(|| self.playlists.first())
                else {
                    self.status_message = "Create or select a playlist to export.".to_string();
                    return Task::none();
                };
                let pl_tracks = self.tracks_for_playlist(&pl.id);
                let content = export_m3u8(&pl.name, &pl_tracks);
                match std::fs::write(&out_path, content) {
                    Ok(()) => {
                        self.status_message = format!(
                            "Exported {} track(s) to {}.",
                            pl_tracks.len(),
                            out_path.display()
                        );
                    }
                    Err(err) => {
                        self.status_message = format!("M3U8 export failed: {err}");
                    }
                }
            }
            Message::ImportM3u8IntoPlaylist => {
                let file_path = PathBuf::from(self.m3u8_path_input.trim().trim_matches('"'));
                let raw = match std::fs::read_to_string(&file_path) {
                    Ok(raw) => raw,
                    Err(err) => {
                        self.status_message = format!("Could not read M3U8: {err}");
                        return Task::none();
                    }
                };
                let entries = parse_m3u8(&raw);
                let report = match_m3u8_to_library(&entries, &self.tracks);
                let now_ms = now_epoch_ms();
                let name = file_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Imported Playlist")
                    .to_string();
                let pl_id = format!("pl-m3u8-{now_ms}");
                let pl = Playlist {
                    id: pl_id.clone(),
                    name: name.clone(),
                    description: Some("Imported from .m3u8".to_string()),
                    source: PlaylistSource::Imported {
                        source_path: Some(file_path.to_string_lossy().into_owned()),
                    },
                    track_ids: Vec::new(),
                    created_at_ms: now_ms,
                    updated_at_ms: now_ms,
                };
                if let Err(err) = self.db.create_playlist(&pl) {
                    self.status_message = format!("Could not create playlist: {err}");
                    return Task::none();
                }
                for track_id in &report.matched_track_ids {
                    let _ = self.db.add_track_to_playlist(&pl_id, track_id);
                }
                self.playlists = self.db.list_playlists().unwrap_or_default();
                self.status_message = format!(
                    "Imported '{name}': {} matched, {} unmatched.",
                    report.matched_track_ids.len(),
                    report.unmatched_entries.len()
                );
            }
            Message::BackupPathChanged(val) => {
                self.backup_path_input = val;
            }
            Message::ExportMusicbakBackup => {
                let out_path = PathBuf::from(self.backup_path_input.trim().trim_matches('"'));
                match export_musicbak(&self.db, &out_path, &AppConfig::default()) {
                    Ok(manifest) => {
                        self.status_message = format!(
                            "Backup exported (schema v{}) to {}.",
                            manifest.schema_version,
                            out_path.display()
                        );
                    }
                    Err(err) => {
                        self.status_message = format!("Backup export failed: {err}");
                    }
                }
            }
            Message::RestoreMusicbakBackup => {
                let bundle_path = PathBuf::from(self.backup_path_input.trim().trim_matches('"'));
                match import_musicbak(&bundle_path, &self.paths.db_path) {
                    Ok((manifest, _, restored_path)) => {
                        if let Ok(new_db) = LibraryDb::open(&restored_path) {
                            self.db = new_db;
                            self.tracks = self.db.list_tracks(0, 500).unwrap_or_default();
                            self.playlists = self.db.list_playlists().unwrap_or_default();
                            self.refresh_search();
                        }
                        self.status_message = format!(
                            "Restored backup (schema v{}) from {}.",
                            manifest.schema_version,
                            bundle_path.display()
                        );
                    }
                    Err(err) => {
                        self.status_message = format!("Backup restore failed: {err}");
                    }
                }
            }
            Message::CookieInputChanged(val) => {
                self.cookie_input = val;
            }
            Message::SaveYtMusicCookies => {
                let raw = self.cookie_input.trim().to_string();
                let sync = YtMusicSync::new(Box::new(SystemKeyringStore::default()));
                match sync.store_session_cookies(&raw) {
                    Ok(()) => {
                        self.cookie_input.clear();
                        self.yt_music_session_active = true;
                        let msg =
                            "Stored scoped YT Music session cookies in OS Keyring.".to_string();
                        self.yt_music_sync_status = Some(msg.clone());
                        self.status_message = msg;
                    }
                    Err(err) => {
                        let msg = format!("Could not store cookies in OS Keyring: {err}");
                        self.yt_music_sync_status = Some(msg.clone());
                        self.status_message = msg;
                    }
                }
            }
            Message::ClearYtMusicCookies => {
                let sync = YtMusicSync::new(Box::new(SystemKeyringStore::default()));
                match sync.clear_session() {
                    Ok(()) => {
                        self.yt_music_session_active = false;
                        let msg = "Cleared YT Music session from OS Keyring.".to_string();
                        self.yt_music_sync_status = Some(msg.clone());
                        self.status_message = msg;
                    }
                    Err(err) => {
                        let msg = format!("Could not clear OS Keyring session: {err}");
                        self.yt_music_sync_status = Some(msg.clone());
                        self.status_message = msg;
                    }
                }
            }
            Message::SyncYtMusicWithSession => {
                if self.is_importing || self.offline_strict || !self.consent_accepted {
                    self.yt_music_sync_status = Some(
                        "Turn off Offline strict and accept notice before syncing.".to_string(),
                    );
                    return Task::none();
                }
                let raw_url = self.url_input.trim().to_string();
                if let Err(err) = validate_youtube_url(&raw_url) {
                    self.yt_music_sync_status =
                        Some(format!("Enter a valid YT Music playlist URL first: {err}"));
                    return Task::none();
                }
                let keyring = SystemKeyringStore::default();
                let Ok(Some(cookies)) =
                    rustune_core::SecretStore::get_secret(&keyring, SESSION_COOKIES_KEY)
                else {
                    self.yt_music_sync_status =
                        Some("No YT Music session found in OS Keyring.".to_string());
                    return Task::none();
                };

                let out_dir = if self.import_output_dir.trim().is_empty() {
                    self.paths.downloads_dir.clone()
                } else {
                    settings::normalize_root(Path::new(self.import_output_dir.trim()))
                };
                let pl_name = {
                    let trimmed = self.import_playlist_name.trim();
                    if trimmed.is_empty() {
                        Some("YT Music Sync".to_string())
                    } else {
                        Some(trimmed.to_string())
                    }
                };
                let existing_bin = self
                    .yt_dlp_path
                    .clone()
                    .or_else(|| importer::find_yt_dlp_in(&self.paths.bin_dir));
                let bin_dir = self.paths.bin_dir.clone();
                let progress = ImportProgressHandle::new();
                self.import_progress = Some(progress.clone());
                self.import_items.clear();
                self.is_importing = true;
                self.yt_music_sync_status =
                    Some("Syncing YT Music playlist with OS Keyring session...".to_string());

                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let binary = match existing_bin {
                                Some(path) => path,
                                None => {
                                    importer::install_or_update_yt_dlp_in(&bin_dir, false, true)?
                                        .binary_path
                                }
                            };
                            let temp_cookie = std::env::temp_dir()
                                .join(format!("rustune-ytm-{}.txt", now_epoch_ms()));
                            std::fs::write(&temp_cookie, cookies)
                                .map_err(|e| format!("Failed to stage session cookie: {e}"))?;
                            let res = importer::run_import_with_cookies(
                                binary,
                                raw_url,
                                out_dir,
                                pl_name,
                                Some(&temp_cookie),
                                progress,
                            );
                            let _ = std::fs::remove_file(&temp_cookie);
                            res
                        })
                        .await
                        .unwrap_or_else(|e| Err(format!("Sync task failed: {e}")))
                    },
                    Message::ImportFinished,
                );
            }
            Message::CancelDelete => {
                self.pending_delete = None;
            }
            Message::RenameInputChanged(value) => {
                self.rename_input = value;
            }
            Message::RenamePlaylist(playlist_id) => {
                match self.db.rename_playlist(&playlist_id, &self.rename_input) {
                    Ok(()) => {
                        self.playlists = self.db.list_playlists().unwrap_or_default();
                        if let Some(pl) = self.playlists.iter().find(|pl| pl.id == playlist_id) {
                            self.rename_input = pl.name.clone();
                        }
                        self.status_message = "Renamed playlist.".to_string();
                    }
                    Err(_) => {
                        self.status_message = "Enter a playlist name first.".to_string();
                    }
                }
            }
            Message::DeletePlaylist(playlist_id) => {
                self.pending_delete = None;
                match self.db.delete_playlist(&playlist_id) {
                    Ok(()) => {
                        self.playlists = self.db.list_playlists().unwrap_or_default();
                        if self.selected_playlist_id.as_deref() == Some(playlist_id.as_str()) {
                            self.selected_playlist_id = None;
                        }
                        self.status_message =
                            "Deleted playlist. Your tracks are still in the library.".to_string();
                    }
                    Err(err) => {
                        self.status_message = format!("Could not delete playlist: {err}");
                    }
                }
            }
            Message::RemoveFromPlaylist(playlist_id, track_id) => {
                match self.db.remove_track_from_playlist(&playlist_id, &track_id) {
                    Ok(()) => {
                        self.playlists = self.db.list_playlists().unwrap_or_default();
                        self.status_message = "Removed track from playlist.".to_string();
                    }
                    Err(err) => {
                        self.status_message = format!("Could not remove track: {err}");
                    }
                }
            }
            Message::DeleteTrack(track_id) => {
                self.pending_delete = None;
                match self.db.delete_track(&track_id) {
                    Ok(()) => {
                        if let Some(pos) = self.tracks.iter().position(|t| t.id == track_id) {
                            self.tracks.remove(pos);
                            match self.current_index {
                                Some(cur) if cur == pos => {
                                    let _ = self.player.send(PlaybackCommand::Stop);
                                    self.active_started_at_ms = None;
                                    self.seek_secs = 0.0;
                                    self.current_index = if self.tracks.is_empty() {
                                        None
                                    } else {
                                        Some(pos.min(self.tracks.len() - 1))
                                    };
                                }
                                Some(cur) if pos < cur => {
                                    self.current_index = Some(cur - 1);
                                }
                                _ => {}
                            }
                        }
                        self.search_results.retain(|t| t.id != track_id);
                        self.playlists = self.db.list_playlists().unwrap_or_default();
                        self.status_message =
                            "Deleted track from the library. The audio file stays on disk."
                                .to_string();
                    }
                    Err(err) => {
                        self.status_message = format!("Could not delete track: {err}");
                    }
                }
            }
            Message::ClosePlaylist => {
                self.selected_playlist_id = None;
            }
            Message::PlayPlaylist(playlist_id) => {
                let pl_tracks = self.tracks_for_playlist(&playlist_id);
                if pl_tracks.is_empty() {
                    self.status_message = "This playlist has no tracks yet.".to_string();
                } else {
                    self.record_active_play_event(false);
                    let first_title = pl_tracks[0].title.clone();
                    let first_artist = pl_tracks[0].artist.clone();
                    let first_path = pl_tracks[0].file_path.clone();
                    self.tracks = pl_tracks;
                    self.search_results = self.tracks.clone();
                    self.current_index = Some(0);
                    self.seek_secs = 0.0;
                    if self.play_track_file(&first_path, &first_title) {
                        self.active_started_at_ms = Some(now_epoch_ms());
                        self.status_message = format!("Playing {first_title} by {first_artist}");
                    }
                }
            }
            Message::PlayTrackFromPlaylist(playlist_id, index) => {
                let pl_tracks = self.tracks_for_playlist(&playlist_id);
                if let Some(track) = pl_tracks.get(index) {
                    self.record_active_play_event(false);
                    let title = track.title.clone();
                    let artist = track.artist.clone();
                    let path = track.file_path.clone();
                    self.tracks = pl_tracks;
                    self.search_results = self.tracks.clone();
                    self.current_index = Some(index);
                    self.seek_secs = 0.0;
                    if self.play_track_file(&path, &title) {
                        self.active_started_at_ms = Some(now_epoch_ms());
                        self.status_message = format!("Playing {title} by {artist}");
                    }
                }
            }
        }
        Task::none()
    }

    fn remap_index_after_move(&self, from: usize, to: usize) -> Option<usize> {
        self.current_index.map(|cur| {
            if cur == from {
                to
            } else if from < cur && cur <= to {
                cur - 1
            } else if to <= cur && cur < from {
                cur + 1
            } else {
                cur
            }
        })
    }

    fn advance_track(&mut self, from_end_of_track: bool) {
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

    fn tracks_for_playlist(&self, playlist_id: &str) -> Vec<Track> {
        let Some(pl) = self.playlists.iter().find(|p| p.id == playlist_id) else {
            return Vec::new();
        };
        let all = self.db.list_tracks(0, 500).unwrap_or_default();
        pl.track_ids
            .iter()
            .filter_map(|id| all.iter().find(|t| &t.id == id).cloned())
            .collect()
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
        let p = &self.palette;
        let alpha = if self.performance_mode {
            1.0
        } else {
            p.glass_alpha
        };
        let ambient = self.ambient_color();

        let top_bar = self.view_top_bar();
        let mut root_col = column![top_bar];

        if self.show_uninstall_view {
            root_col = root_col.push(self.view_uninstall(alpha));
        } else if self.show_install_wizard {
            root_col = root_col.push(self.view_install_wizard(alpha));
        } else {
            let mut middle = Row::new().spacing(8).height(Length::Fill);
            middle = middle
                .push(self.view_library_sidebar(alpha))
                .push(self.view_stage(ambient));
            if self.show_queue {
                middle = middle.push(self.view_queue(alpha));
            }
            let player_bar = self.view_player_bar(alpha);

            if let Some(update) = &self.available_update {
                if !self.update_banner_dismissed {
                    root_col = root_col.push(self.view_update_banner(update));
                }
            }
            root_col = root_col.push(middle).push(player_bar);
        }

        let root = root_col
            .spacing(12)
            .padding(Padding {
                top: 10.0,
                right: 12.0,
                bottom: 12.0,
                left: 12.0,
            })
            .width(Length::Fill)
            .height(Length::Fill);

        container(root)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| style::ambient_backdrop(p, ambient, self.performance_mode))
            .into()
    }

    fn view_install_wizard(&self, alpha: f32) -> Element<'_, Message> {
        let p = &self.palette;
        let desktop_label = if self.create_desktop_shortcut {
            "[x] Create Desktop shortcut"
        } else {
            "[ ] Create Desktop shortcut"
        };
        let start_menu_label = if self.create_start_menu_shortcut {
            "[x] Create Start Menu shortcut"
        } else {
            "[ ] Create Start Menu shortcut"
        };

        let mut card = column![
            text("Welcome to Rustune").size(26).color(p.text_primary),
            text("Install Rustune into your user folder so future in-app updates, shortcuts, and uninstallation work seamlessly without admin rights.")
                .size(13)
                .color(p.text_secondary),
            Space::new().height(6),
            text("User Install Location").size(12).color(p.text_secondary),
            text_input("Install directory", &self.install_dir_input)
                .on_input(Message::InstallDirChanged)
                .padding([10, 12])
                .style(move |_, status| style::text_field(p, status)),
            text(format!(
                "Library, downloads & stats are stored safely in: {}",
                self.paths.data_dir.display()
            ))
            .size(11)
            .color(p.text_tertiary),
            Space::new().height(4),
            row![
                button(text(start_menu_label).size(12))
                    .padding([8, 12])
                    .style(move |_, status| style::chip_button(p, self.create_start_menu_shortcut, status))
                    .on_press(Message::ToggleStartMenuShortcut),
                button(text(desktop_label).size(12))
                    .padding([8, 12])
                    .style(move |_, status| style::chip_button(p, self.create_desktop_shortcut, status))
                    .on_press(Message::ToggleDesktopShortcut),
            ]
            .spacing(8),
        ]
        .spacing(10)
        .max_width(560.0);

        if let Some(err) = &self.install_error {
            card = card.push(text(err).size(12).color(style::STATUS_ERR));
        }

        card = card.push(Space::new().height(6)).push(
            row![
                button(text("Install & Launch").size(13))
                    .padding([10, 20])
                    .style(|_, status| style::white_pill_button(status))
                    .on_press(Message::RunUserInstall),
                button(text("Use Portable (Skip)").size(13).color(p.text_secondary))
                    .padding([10, 16])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::SkipInstallWizard),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );

        container(
            container(card)
                .padding(28)
                .style(move |_| style::side_panel(p, alpha)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into()
    }

    fn view_uninstall(&self, alpha: f32) -> Element<'_, Message> {
        let p = &self.palette;
        let remove_data_label = if self.uninstall_remove_data {
            "[x] Also remove library database, downloaded music & stats"
        } else {
            "[ ] Keep my music downloads, playlists & listening stats"
        };

        let mut card = column![
            text("Uninstall Rustune").size(24).color(p.text_primary),
            text(format!(
                "This will remove Rustune shortcuts, the Windows Uninstall entry, and binaries in {}.",
                self.install_dir_input
            ))
            .size(13)
            .color(p.text_secondary),
            button(text(remove_data_label).size(12))
                .padding([8, 12])
                .style(move |_, status| style::chip_button(p, self.uninstall_remove_data, status))
                .on_press(Message::ToggleUninstallRemoveData),
        ]
        .spacing(12)
        .max_width(540.0);

        if let Some(err) = &self.uninstall_status {
            card = card.push(text(err).size(12).color(style::STATUS_ERR));
        }

        card = card.push(
            row![
                button(text("Confirm Uninstall").size(13))
                    .padding([10, 20])
                    .style(|_, status| style::white_pill_button(status))
                    .on_press(Message::RunUninstall),
                button(text("Cancel").size(13).color(p.text_secondary))
                    .padding([10, 16])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::CancelUninstall),
            ]
            .spacing(10),
        );

        container(
            container(card)
                .padding(28)
                .style(move |_| style::side_panel(p, alpha)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into()
    }

    fn view_update_banner<'a>(&'a self, update: &'a AppUpdateInfo) -> Element<'a, Message> {
        let p = &self.palette;
        let warning_text = if self.is_updating_app {
            format!(
                "Downloading & verifying Rustune v{} (SHA-256)...",
                update.latest_version
            )
        } else if let Some(err) = &self.app_update_error {
            format!("Auto-update failed: {err}")
        } else {
            format!(
                "Update required: Rustune v{} is out (you are on v{}). Please update immediately.",
                update.latest_version, update.current_version
            )
        };

        let mut update_btn = button(
            text(if self.is_updating_app {
                "Updating..."
            } else {
                "Update Now"
            })
            .size(12),
        )
        .padding([5, 14])
        .style(move |_, status| style::white_pill_button(status));
        if !self.is_updating_app {
            update_btn = update_btn.on_press(Message::StartSelfUpdate);
        }

        let mut actions = row![update_btn].spacing(8).align_y(Alignment::Center);
        if self.app_update_error.is_some() {
            actions = actions.push(
                button(text("Open GitHub").size(12).color(p.text_primary))
                    .padding([5, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::OpenUpdateReleaseUrl(update.release_url.clone())),
            );
        }

        let dismiss_btn = button(text("Dismiss").size(12).color(p.text_secondary))
            .padding([5, 10])
            .style(move |_, status| style::icon_button(p, false, status))
            .on_press(Message::DismissUpdateBanner);
        actions = actions.push(dismiss_btn);

        container(
            row![
                text("UPDATE")
                    .size(11)
                    .color(Color::from_rgb(1.0, 0.78, 0.28)),
                text(warning_text).size(13).color(p.text_primary),
                Space::new().width(Length::Fill),
                actions,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([8, 14])
        .width(Length::Fill)
        .style(move |_| style::update_warning_banner(p))
        .into()
    }

    fn view_top_bar(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let home_active = self.view == View::Home;

        let brand_btn = button(text("Rustune").size(15).color(p.text_primary))
            .padding([4, 8])
            .style(move |_, status| style::icon_button(p, false, status))
            .on_press(Message::Navigate(View::Home));

        let home_btn = button(icons::home(
            20.0,
            if home_active {
                Color::WHITE
            } else {
                p.text_secondary
            },
            home_active,
        ))
        .width(Length::Fixed(42.0))
        .height(Length::Fixed(42.0))
        .style(move |_, status| style::circle_surface_button(p, home_active, status))
        .on_press(Message::Navigate(View::Home));

        let search_pill = container(
            row![
                container(icons::search(18.0, p.text_secondary))
                    .width(Length::Fixed(22.0))
                    .height(Length::Fixed(22.0))
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
                text_input("What do you want to play?", &self.search_query)
                    .on_input(Message::SearchQueryChanged)
                    .size(13)
                    .padding([8, 4])
                    .style(move |_, status| style::bare_search_input(p, status))
                    .width(Length::Fill),
                button(
                    container(icons::download(
                        18.0,
                        if self.view == View::Downloads {
                            p.accent
                        } else {
                            p.text_secondary
                        },
                    ))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
                )
                .width(Length::Fixed(30.0))
                .height(Length::Fixed(30.0))
                .padding(0)
                .style(move |_, status| style::icon_button(p, self.view == View::Downloads, status))
                .on_press(Message::Navigate(View::Downloads)),
            ]
            .spacing(8)
            .padding([0, 12])
            .align_y(Alignment::Center)
            .height(Length::Fill),
        )
        .width(Length::FillPortion(2))
        .height(Length::Fixed(42.0))
        .align_y(Vertical::Center)
        .style(move |_| style::search_bar_container(p));

        let center = row![home_btn, search_pill]
            .spacing(8)
            .align_y(Alignment::Center)
            .width(Length::Fixed(470.0));

        let offline_label = if self.offline_strict {
            "Offline strict"
        } else {
            "Online"
        };
        let offline_btn = button(
            row![
                icons::shield(
                    14.0,
                    if self.offline_strict {
                        Color::BLACK
                    } else {
                        p.text_primary
                    }
                ),
                text(offline_label).size(12),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([7, 14])
        .style(move |_, status| {
            if self.offline_strict {
                style::white_pill_button(status)
            } else {
                style::create_pill_button(p, status)
            }
        })
        .on_press(Message::ToggleOfflineStrict);

        let stats_active = self.view == View::Stats;
        let stats_btn = button(icons::chart(
            18.0,
            if stats_active {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, stats_active, status))
        .on_press(Message::Navigate(View::Stats));

        let blur_btn = button(icons::layers(
            18.0,
            if self.performance_mode {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, self.performance_mode, status))
        .on_press(Message::TogglePerformanceMode);

        let hot_btn = button(icons::refresh(
            17.0,
            if self.hot_reload_enabled {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, self.hot_reload_enabled, status))
        .on_press(Message::ToggleHotReload);

        let tags_btn = button(icons::music(
            17.0,
            if self.view == View::TagEditor {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, self.view == View::TagEditor, status))
        .on_press(Message::Navigate(View::TagEditor));

        let uninstall_btn = button(icons::trash(
            16.0,
            if self.show_uninstall_view {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, self.show_uninstall_view, status))
        .on_press(Message::OpenUninstallView);

        let win_controls = row![
            button(
                container(icons::minimize(18.0, p.text_secondary))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fixed(36.0))
            .height(Length::Fixed(34.0))
            .padding(0)
            .style(move |_, status| style::icon_button(p, false, status))
            .on_press(Message::MinimizeWindow),
            button(
                container(icons::maximize(15.0, p.text_secondary))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fixed(36.0))
            .height(Length::Fixed(34.0))
            .padding(0)
            .style(move |_, status| style::icon_button(p, false, status))
            .on_press(Message::ToggleMaximizeWindow),
            button(
                container(icons::close(17.0, p.text_primary))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fixed(36.0))
            .height(Length::Fixed(34.0))
            .padding(0)
            .style(|_, status| style::window_close_button(status))
            .on_press(Message::CloseWindow),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let right = row![
            offline_btn,
            stats_btn,
            tags_btn,
            blur_btn,
            hot_btn,
            uninstall_btn,
            Space::new().width(6),
            win_controls,
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let drag_left = mouse_area(container(
            Space::new().width(Length::Fill).height(Length::Fill),
        ))
        .on_press(Message::DragWindow);
        let drag_right = mouse_area(container(
            Space::new().width(Length::Fill).height(Length::Fill),
        ))
        .on_press(Message::DragWindow);

        row![brand_btn, drag_left, center, drag_right, right,]
            .padding([2, 6])
            .align_y(Alignment::Center)
            .height(Length::Fixed(46.0))
            .into()
    }

    fn view_library_sidebar(&self, alpha: f32) -> Element<'_, Message> {
        let p = &self.palette;

        let header = row![
            icons::library(20.0, p.text_secondary),
            text("Your Library").size(15).color(p.text_primary),
            Space::new().width(Length::Fill),
            button(
                row![
                    icons::plus(14.0, p.text_primary),
                    text("Create").size(12).color(p.text_primary),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(move |_, status| style::create_pill_button(p, status))
            .on_press(Message::Navigate(View::Playlists)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let chip = |label: &'static str, target: LibraryFilter| {
            let active = self.filter == target;
            button(text(label).size(12))
                .padding([5, 11])
                .style(move |_, status| style::chip_button(p, active, status))
                .on_press(Message::SetFilter(target))
        };

        let chips = row![
            chip("Playlists", LibraryFilter::Playlists),
            chip("Artists", LibraryFilter::Artists),
            chip("Genres", LibraryFilter::Genres),
        ]
        .spacing(6);

        let mut list = Column::new().spacing(2);

        // Pinned All Tracks entry.
        if self.filter == LibraryFilter::All || self.filter == LibraryFilter::Playlists {
            let count = self.tracks.len();
            let sub = if count == 1 {
                "Library, 1 song".to_string()
            } else {
                format!("Library, {count} songs")
            };
            list = list.push(sidebar_item(
                p,
                SidebarItem {
                    title: "All Tracks".to_string(),
                    subtitle: sub,
                    tint: Color::from_rgb8(69, 44, 179),
                    radius: 6.0,
                    art: icons::music(18.0, Color::WHITE).into(),
                    active: self.view == View::Home,
                    on_press: Message::Navigate(View::Home),
                },
            ));
        }

        // Real playlists from SQLite.
        if self.filter == LibraryFilter::All || self.filter == LibraryFilter::Playlists {
            for (i, pl) in self.playlists.iter().enumerate() {
                let real_count = self.tracks_for_playlist(&pl.id).len();
                let sub = if real_count == 1 {
                    "Playlist, 1 track".to_string()
                } else {
                    format!("Playlist, {real_count} tracks")
                };
                list = list.push(sidebar_item(
                    p,
                    SidebarItem {
                        title: pl.name.clone(),
                        subtitle: sub,
                        tint: self.sleeve_color(i + 1),
                        radius: 6.0,
                        art: text(monogram(&pl.name)).size(13).color(Color::WHITE).into(),
                        active: self.view == View::Playlists
                            && self.selected_playlist_id.as_deref() == Some(pl.id.as_str()),
                        on_press: Message::OpenPlaylist(pl.id.clone()),
                    },
                ));
            }
        }

        // Grouped artists (collaboration-aware F-21).
        if self.filter == LibraryFilter::All || self.filter == LibraryFilter::Artists {
            let mut artists: BTreeMap<String, usize> = BTreeMap::new();
            for t in &self.tracks {
                for artist in track_artists_list(t) {
                    *artists.entry(artist).or_insert(0) += 1;
                }
            }
            for (i, (name, count)) in artists.into_iter().enumerate() {
                let sub = if count == 1 {
                    "Artist, 1 song".to_string()
                } else {
                    format!("Artist, {count} songs")
                };
                let art = text(monogram(&name)).size(13).color(Color::WHITE).into();
                let active = self
                    .selected_group
                    .as_ref()
                    .is_some_and(|(by_a, g)| *by_a && g == &name);
                list = list.push(sidebar_item(
                    p,
                    SidebarItem {
                        title: name.clone(),
                        subtitle: sub,
                        tint: self.sleeve_color(i + 2),
                        radius: style::RADIUS_PILL,
                        art,
                        active,
                        on_press: Message::SelectGroup(Some((true, name))),
                    },
                ));
            }
        }

        // Grouped genres (F-22).
        if self.filter == LibraryFilter::Genres {
            let mut genres: BTreeMap<String, usize> = BTreeMap::new();
            for t in &self.tracks {
                let key = t.genre.clone().unwrap_or_else(|| "Untagged".to_string());
                *genres.entry(key).or_insert(0) += 1;
            }
            for (i, (name, count)) in genres.into_iter().enumerate() {
                let sub = if count == 1 {
                    "Genre, 1 song".to_string()
                } else {
                    format!("Genre, {count} songs")
                };
                let active = self
                    .selected_group
                    .as_ref()
                    .is_some_and(|(by_a, g)| !*by_a && g == &name);
                list = list.push(sidebar_item(
                    p,
                    SidebarItem {
                        title: name.clone(),
                        subtitle: sub,
                        tint: self.sleeve_color(i),
                        radius: 6.0,
                        art: icons::folder(18.0, p.text_secondary).into(),
                        active,
                        on_press: Message::SelectGroup(Some((false, name))),
                    },
                ));
            }
        }

        container(
            column![
                header,
                chips,
                scrollable(list)
                    .height(Length::Fill)
                    .style(move |_, status| style::quiet_scrollable(p, status)),
            ]
            .spacing(12)
            .padding([14, 12]),
        )
        .width(Length::Fixed(262.0))
        .height(Length::Fill)
        .style(move |_| style::side_panel(p, alpha))
        .into()
    }

    fn view_stage(&self, ambient: Color) -> Element<'_, Message> {
        let p = &self.palette;
        let body: Element<'_, Message> = match self.view {
            View::Home => self.view_home(),
            View::Search => self.view_search(),
            View::Playlists => self.view_playlists(),
            View::Stats => self.view_stats(),
            View::Downloads => self.view_downloads(),
            View::Artists => self.view_grouped(true),
            View::Formats => self.view_grouped(false),
            View::Lyrics => self.view_lyrics(),
            View::TagEditor => self.view_tag_editor(),
        };

        let status = text(&self.status_message).size(11).color(p.text_tertiary);

        container(
            column![
                container(body).height(Length::Fill).width(Length::Fill),
                status,
            ]
            .spacing(8)
            .padding(Padding {
                top: 16.0,
                right: 20.0,
                bottom: 8.0,
                left: 20.0,
            }),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| style::stage_panel(p, ambient, self.performance_mode))
        .into()
    }

    fn view_lyrics(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let Some(track) = self.current_track() else {
            return container(
                column![
                    icons::lyrics(40.0, p.text_secondary),
                    text("No track selected").size(18).color(p.text_primary),
                    text("Play a track to view dynamic synced lyrics.")
                        .size(13)
                        .color(p.text_secondary),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .into();
        };

        let is_loading = self.lyrics_loading_track_id.as_deref() == Some(track.id.as_str());
        let source_badge = if let Some(lyrics) = &self.active_lyrics {
            if !lyrics.synced_lines.is_empty() {
                format!("Synced · {}", lyrics.source)
            } else {
                format!("Plain · {}", lyrics.source)
            }
        } else if is_loading {
            "Searching LRCLIB...".to_string()
        } else if self.offline_strict {
            "Offline strict".to_string()
        } else {
            "Lyrics".to_string()
        };

        let mut header_right = row![container(text(source_badge).size(11))
            .padding([4, 10])
            .style(move |_| style::format_tag(p))]
        .spacing(8)
        .align_y(Alignment::Center);

        if !self.offline_strict {
            let refresh_label = if is_loading { "Loading..." } else { "Refresh" };
            let mut refresh_btn = button(text(refresh_label).size(12))
                .padding([6, 12])
                .style(move |_, status| style::create_pill_button(p, status));
            if !is_loading {
                refresh_btn = refresh_btn.on_press(Message::RefreshLyrics);
            }
            header_right = header_right.push(refresh_btn);
        }

        header_right = header_right.push(
            button(icons::close(16.0, p.text_secondary))
                .padding(6)
                .style(move |_, status| style::icon_button(p, false, status))
                .on_press(Message::ToggleLyricsView),
        );

        let header = row![
            column![
                text(&track.title).size(22).color(p.text_primary),
                text(&track.artist).size(13).color(p.text_secondary),
            ]
            .spacing(2),
            Space::new().width(Length::Fill),
            header_right,
        ]
        .align_y(Alignment::Center);

        let body: Element<'_, Message> = if let Some(lyrics) = self
            .active_lyrics
            .as_ref()
            .filter(|l| l.track_id == track.id)
        {
            if !lyrics.synced_lines.is_empty() {
                let pos_ms = (self.seek_secs.max(0.0) * 1000.0) as u64;
                let active_idx = lyrics::active_lrc_index(&lyrics.synced_lines, pos_ms);

                let mut col = Column::new().spacing(8).padding([12, 8]);
                for (idx, line) in lyrics.synced_lines.iter().enumerate() {
                    let is_active = active_idx == Some(idx);
                    let is_past = active_idx.is_some_and(|a| idx < a);
                    let display_text = if line.text.is_empty() {
                        "•••"
                    } else {
                        line.text.as_str()
                    };
                    let text_color = if is_active {
                        p.text_primary
                    } else if is_past {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.42)
                    } else {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.72)
                    };
                    let text_size = if is_active { 22 } else { 17 };
                    let time_badge = lyrics::format_lrc_timestamp(line.time_ms);

                    let line_row = row![
                        text(display_text)
                            .size(text_size)
                            .color(text_color)
                            .width(Length::Fill),
                        text(time_badge).size(11).color(if is_active {
                            p.accent
                        } else {
                            p.text_tertiary
                        }),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center);

                    let btn = button(line_row)
                        .padding(if is_active { [14, 18] } else { [10, 18] })
                        .width(Length::Fill)
                        .style(move |_, status| style::lyric_line_button(p, is_active, status))
                        .on_press(Message::SeekChanged(line.time_ms as f32 / 1000.0));
                    col = col.push(btn);
                }

                scrollable(col)
                    .id(self.lyrics_scroll_id.clone())
                    .height(Length::Fill)
                    .width(Length::Fill)
                    .style(move |_, status| style::quiet_scrollable(p, status))
                    .into()
            } else {
                let mut col = Column::new().spacing(10).padding([12, 16]);
                for line in &lyrics.plain_lines {
                    let display = if line.is_empty() { " " } else { line.as_str() };
                    col = col.push(text(display).size(18).color(p.text_primary));
                }
                scrollable(col)
                    .height(Length::Fill)
                    .width(Length::Fill)
                    .style(move |_, status| style::quiet_scrollable(p, status))
                    .into()
            }
        } else if is_loading {
            container(
                column![
                    icons::lyrics(36.0, p.accent),
                    text("Fetching synced lyrics...")
                        .size(16)
                        .color(p.text_primary),
                    text("Caching locally for offline playback.")
                        .size(12)
                        .color(p.text_secondary),
                ]
                .spacing(8)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .into()
        } else {
            let msg = self
                .lyrics_error
                .as_deref()
                .unwrap_or("No lyrics cached for this track yet.");
            let mut empty_col = column![
                icons::lyrics(36.0, p.text_secondary),
                text(msg).size(14).color(p.text_secondary),
            ]
            .spacing(10)
            .align_x(Alignment::Center);

            if !self.offline_strict {
                empty_col = empty_col.push(
                    button(text("Fetch Lyrics").size(12))
                        .padding([8, 16])
                        .style(|_, status| style::white_pill_button(status))
                        .on_press(Message::RefreshLyrics),
                );
            }

            container(empty_col)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .into()
        };

        column![header, body]
            .spacing(16)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_home(&self) -> Element<'_, Message> {
        let p = &self.palette;

        let chip = |label: &'static str, target: LibraryFilter| {
            let active = self.filter == target;
            button(text(label).size(12))
                .padding([6, 13])
                .style(move |_, status| style::chip_button(p, active, status))
                .on_press(Message::SetFilter(target))
        };

        let filter_row = row![
            chip("All", LibraryFilter::All),
            chip("Playlists", LibraryFilter::Playlists),
            chip("Artists", LibraryFilter::Artists),
            chip("Genres", LibraryFilter::Genres),
        ]
        .spacing(8);

        // Quick-pick 2-column grid matching the reference screenshot.
        let mut quick_col = Column::new().spacing(8);
        let quick_tracks: Vec<(usize, &Track)> = self.tracks.iter().enumerate().take(6).collect();
        for pair in quick_tracks.chunks(2) {
            let mut r = Row::new().spacing(8);
            for (idx, t) in pair {
                let tint = self.sleeve_color(*idx);
                let tile = button(
                    row![
                        container(text(monogram(&t.title)).size(14).color(Color::WHITE))
                            .width(Length::Fixed(48.0))
                            .height(Length::Fixed(48.0))
                            .align_x(Horizontal::Center)
                            .align_y(Vertical::Center)
                            .style(move |_| style::cover_tile(tint, 4.0)),
                        text(&t.title).size(13).color(p.text_primary),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(0)
                .style(move |_, status| style::quick_tile_button(p, status))
                .on_press(Message::PlayTrack(*idx));
                r = r.push(tile);
            }
            if pair.len() == 1 {
                r = r.push(Space::new().width(Length::Fill));
            }
            quick_col = quick_col.push(r);
        }

        // Featured track row (mirrors "New release from ..." in the reference).
        let featured: Element<'_, Message> = if let Some(track) = self.current_track() {
            let feat_idx = self.current_index.unwrap_or(0);
            let tint = self.sleeve_color(feat_idx);
            let is_playing = self.player.state() == PlaybackState::Playing;
            let album = track.album.as_deref().unwrap_or("Single");

            let play_circle = button(if is_playing {
                icons::pause(18.0, Color::BLACK)
            } else {
                icons::play(18.0, Color::BLACK)
            })
            .width(Length::Fixed(40.0))
            .height(Length::Fixed(40.0))
            .style(|_, status| style::white_pill_button(status))
            .on_press(Message::TogglePlayPause);

            let add_btn = button(icons::plus_circle(24.0, p.text_secondary))
                .padding(4)
                .style(move |_, status| style::icon_button(p, false, status))
                .on_press(Message::Navigate(View::Playlists));

            column![
                row![
                    container(text(monogram(&track.artist)).size(12).color(Color::WHITE))
                        .width(Length::Fixed(28.0))
                        .height(Length::Fixed(28.0))
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .style(move |_| style::cover_tile(tint, style::RADIUS_PILL)),
                    column![
                        text("Now in focus").size(11).color(p.text_secondary),
                        text(&track.artist).size(15).color(p.text_primary),
                    ]
                    .spacing(1),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    container(text(monogram(&track.title)).size(38).color(Color::WHITE))
                        .width(Length::Fixed(132.0))
                        .height(Length::Fixed(132.0))
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .style(move |_| style::cover_tile(tint, 8.0)),
                    column![
                        text(format!("{album}, {}", track.artist))
                            .size(12)
                            .color(p.text_secondary),
                        text(&track.title).size(26).color(p.text_primary),
                        Space::new().height(8),
                        row![play_circle, add_btn]
                            .spacing(10)
                            .align_y(Alignment::Center),
                    ]
                    .spacing(4),
                ]
                .spacing(18)
                .align_y(Alignment::Center),
            ]
            .spacing(10)
            .into()
        } else {
            container(
                column![
                    text("Your library is empty.")
                        .size(16)
                        .color(p.text_primary),
                    text("Scan a local music folder below to start playing.")
                        .size(13)
                        .color(p.text_secondary),
                ]
                .spacing(4),
            )
            .padding(20)
            .width(Length::Fill)
            .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04)))
            .into()
        };

        // Uniform 5-column Recents shelf: equal card widths, rounded squares, truncated text.
        let mut shelf_row = Row::new().spacing(12);
        let shelf_count = self.tracks.len().min(5);
        for (idx, t) in self.tracks.iter().enumerate().take(shelf_count) {
            let tint = self.sleeve_color(idx);
            let card = button(
                column![
                    container(text(monogram(&t.title)).size(24).color(Color::WHITE))
                        .width(Length::Fill)
                        .height(Length::Fixed(108.0))
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .style(move |_| style::cover_tile(tint, 10.0)),
                    text(truncate_label(&t.title, 18))
                        .size(12)
                        .color(p.text_primary),
                    text(truncate_label(&t.artist, 20))
                        .size(11)
                        .color(p.text_secondary),
                ]
                .spacing(6)
                .width(Length::Fill),
            )
            .width(Length::Fill)
            .padding(10)
            .style(move |_, status| style::shelf_card_button(p, status))
            .on_press(Message::PlayTrack(idx));
            shelf_row = shelf_row.push(card);
        }
        for _ in shelf_count..5 {
            shelf_row = shelf_row.push(Space::new().width(Length::Fill));
        }

        let scan_bar = row![
            icons::folder(16.0, p.text_secondary),
            text_input("Add a local folder path to scan", &self.scan_root)
                .on_input(Message::ScanRootChanged)
                .padding([8, 12])
                .size(12)
                .style(move |_, status| style::text_field(p, status))
                .width(Length::Fill),
            button(text("Scan").size(12))
                .padding([8, 16])
                .style(move |_, status| style::create_pill_button(p, status))
                .on_press(Message::RunScan),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        // Route center content when user selects a specific filter chip.
        let body: Element<'_, Message> = match self.filter {
            LibraryFilter::Playlists => {
                return column![filter_row, self.view_playlists()]
                    .spacing(14)
                    .into()
            }
            LibraryFilter::Artists => {
                return column![filter_row, self.view_grouped(true)]
                    .spacing(14)
                    .into()
            }
            LibraryFilter::Genres => {
                return column![filter_row, self.view_grouped(false)]
                    .spacing(14)
                    .into()
            }
            LibraryFilter::All => column![
                quick_col,
                featured,
                row![
                    text("Recents").size(18).color(p.text_primary),
                    Space::new().width(Length::Fill),
                    button(text("Shuffle all").size(12).color(p.text_secondary))
                        .padding([4, 8])
                        .style(move |_, status| style::icon_button(p, false, status))
                        .on_press(Message::SmartShuffle),
                ]
                .align_y(Alignment::Center),
                shelf_row,
                rule::horizontal(1).style(move |_| style::hairline_rule(p)),
                scan_bar,
            ]
            .spacing(16)
            .into(),
        };

        let content = column![filter_row, body].spacing(16);

        scrollable(content)
            .height(Length::Fill)
            .style(move |_, status| style::quiet_scrollable(p, status))
            .into()
    }

    fn view_search(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let body: Element<'_, Message> = if self.search_results.is_empty() {
            container(
                column![
                    text(format!("No tracks match \"{}\".", self.search_query.trim()))
                        .size(15)
                        .color(p.text_primary),
                    text("Try another title, artist, or album.")
                        .size(12)
                        .color(p.text_secondary),
                ]
                .spacing(4),
            )
            .padding(24)
            .width(Length::Fill)
            .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04)))
            .into()
        } else {
            let list = self.search_results.iter().enumerate().fold(
                Column::new().spacing(2),
                |col, (display_idx, track)| {
                    let target_idx = self
                        .tracks
                        .iter()
                        .position(|t| t.id == track.id)
                        .unwrap_or(display_idx);
                    let active = self.current_index == Some(target_idx);
                    let tint = self.sleeve_color(target_idx);
                    let fmt = if track.format.is_empty() {
                        "FILE".to_string()
                    } else {
                        track.format.to_ascii_uppercase()
                    };
                    let inner = row![
                        container(text(monogram(&track.title)).size(12).color(Color::WHITE))
                            .width(Length::Fixed(40.0))
                            .height(Length::Fixed(40.0))
                            .align_x(Horizontal::Center)
                            .align_y(Vertical::Center)
                            .style(move |_| style::cover_tile(tint, 4.0)),
                        column![
                            text(&track.title).size(13).color(if active {
                                p.accent
                            } else {
                                p.text_primary
                            }),
                            text(&track.artist).size(11).color(p.text_secondary),
                        ]
                        .spacing(2)
                        .width(Length::FillPortion(5)),
                        text(track.album.as_deref().unwrap_or("Single"))
                            .size(12)
                            .color(p.text_secondary)
                            .width(Length::FillPortion(3)),
                        container(text(fmt).size(10).color(p.text_secondary))
                            .padding([2, 6])
                            .style(move |_| style::format_tag(p)),
                        text(format_duration_ms(track.duration_ms))
                            .size(12)
                            .color(p.text_secondary)
                            .width(Length::Fixed(46.0))
                            .align_x(Horizontal::Right),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center);

                    col.push(
                        row![
                            button(inner)
                                .width(Length::Fill)
                                .padding([6, 10])
                                .style(move |_, status| style::row_button(p, active, status))
                                .on_press(Message::PlayTrack(target_idx)),
                            delete_control(
                                p,
                                format!("tr:{}", track.id),
                                self.pending_delete.as_deref(),
                                Message::DeleteTrack(track.id.clone()),
                                "Delete",
                            ),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                },
            );
            scrollable(list)
                .height(Length::Fill)
                .style(move |_, status| style::quiet_scrollable(p, status))
                .into()
        };

        column![text("Search").size(24).color(p.text_primary), body]
            .spacing(14)
            .into()
    }

    fn view_playlists(&self) -> Element<'_, Message> {
        let p = &self.palette;

        // Detail view when a playlist is selected.
        if let Some(selected_id) = self.selected_playlist_id.as_deref() {
            if let Some(pl) = self.playlists.iter().find(|item| item.id == selected_id) {
                let pl_tracks = self.tracks_for_playlist(&pl.id);
                let count = if pl_tracks.len() == 1 {
                    "1 track".to_string()
                } else {
                    format!("{} tracks", pl_tracks.len())
                };
                let pid_play = pl.id.clone();
                let pid_add = pl.id.clone();
                let pid_rows = pl.id.clone();
                let tint = self.sleeve_color(1);

                let header = row![
                    container(text(monogram(&pl.name)).size(28).color(Color::WHITE))
                        .width(Length::Fixed(84.0))
                        .height(Length::Fixed(84.0))
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .style(move |_| style::cover_tile(tint, 10.0)),
                    column![
                        text("Playlist").size(11).color(p.text_secondary),
                        text(pl.name.clone()).size(26).color(p.text_primary),
                        text(count).size(12).color(p.text_secondary),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                    button(
                        row![icons::play(14.0, Color::BLACK), text("Play").size(12)]
                            .spacing(6)
                            .align_y(Alignment::Center),
                    )
                    .padding([9, 18])
                    .style(|_, status| style::white_pill_button(status))
                    .on_press(Message::PlayPlaylist(pid_play)),
                    button(text("Add current").size(12))
                        .padding([9, 14])
                        .style(move |_, status| style::create_pill_button(p, status))
                        .on_press(Message::AddCurrentToPlaylist(pid_add)),
                ]
                .spacing(16)
                .align_y(Alignment::Center);

                let rename_bar = row![
                    text_input("Playlist name", &self.rename_input)
                        .on_input(Message::RenameInputChanged)
                        .on_submit(Message::RenamePlaylist(pl.id.clone()))
                        .padding([8, 12])
                        .size(12)
                        .style(move |_, status| style::text_field(p, status))
                        .width(Length::Fill),
                    button(text("Rename").size(12))
                        .padding([8, 16])
                        .style(move |_, status| style::create_pill_button(p, status))
                        .on_press(Message::RenamePlaylist(pl.id.clone())),
                    delete_control(
                        p,
                        format!("pl:{}", pl.id),
                        self.pending_delete.as_deref(),
                        Message::DeletePlaylist(pl.id.clone()),
                        "Delete playlist",
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let tracks_view: Element<'_, Message> = if pl_tracks.is_empty() {
                    container(
                        column![
                            text("This playlist is empty.")
                                .size(14)
                                .color(p.text_primary),
                            text("Play a track from Home or Search, then click Add current.")
                                .size(12)
                                .color(p.text_secondary),
                        ]
                        .spacing(4),
                    )
                    .padding(20)
                    .width(Length::Fill)
                    .style(move |_| {
                        style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04))
                    })
                    .into()
                } else {
                    let list = pl_tracks.into_iter().enumerate().fold(
                        Column::new().spacing(2),
                        |col, (idx, track)| {
                            let is_active = self
                                .current_track()
                                .map(|c| c.id == track.id)
                                .unwrap_or(false);
                            let row_tint = self.sleeve_color(idx);
                            let fmt = if track.format.is_empty() {
                                "FILE".to_string()
                            } else {
                                track.format.to_ascii_uppercase()
                            };
                            let album_label = track.album.unwrap_or_else(|| "Single".to_string());
                            let mono = monogram(&track.title);
                            let remove_pl = pid_rows.clone();
                            let remove_track = track.id.clone();
                            col.push(
                                row![
                                    button(
                                        row![
                                            text(format!("{}", idx + 1))
                                                .size(12)
                                                .color(p.text_tertiary)
                                                .width(Length::Fixed(24.0))
                                                .align_x(Horizontal::Right),
                                            container(text(mono).size(12).color(Color::WHITE))
                                                .width(Length::Fixed(38.0))
                                                .height(Length::Fixed(38.0))
                                                .align_x(Horizontal::Center)
                                                .align_y(Vertical::Center)
                                                .style(move |_| style::cover_tile(row_tint, 6.0)),
                                            column![
                                                text(track.title).size(13).color(if is_active {
                                                    p.accent
                                                } else {
                                                    p.text_primary
                                                }),
                                                text(track.artist).size(11).color(p.text_secondary),
                                            ]
                                            .spacing(2)
                                            .width(Length::FillPortion(5)),
                                            text(album_label)
                                                .size(12)
                                                .color(p.text_secondary)
                                                .width(Length::FillPortion(3)),
                                            container(text(fmt).size(10).color(p.text_secondary))
                                                .padding([2, 6])
                                                .style(move |_| style::format_tag(p)),
                                            text(format_duration_ms(track.duration_ms))
                                                .size(12)
                                                .color(p.text_secondary)
                                                .width(Length::Fixed(46.0))
                                                .align_x(Horizontal::Right),
                                        ]
                                        .spacing(12)
                                        .align_y(Alignment::Center),
                                    )
                                    .width(Length::Fill)
                                    .padding([6, 10])
                                    .style(move |_, status| style::row_button(p, is_active, status))
                                    .on_press(
                                        Message::PlayTrackFromPlaylist(pid_rows.clone(), idx)
                                    ),
                                    button(
                                        container(icons::close(14.0, p.text_secondary))
                                            .width(Length::Fill)
                                            .height(Length::Fill)
                                            .align_x(Horizontal::Center)
                                            .align_y(Vertical::Center),
                                    )
                                    .width(Length::Fixed(30.0))
                                    .height(Length::Fixed(30.0))
                                    .padding(0)
                                    .style(move |_, status| style::icon_button(p, false, status))
                                    .on_press(Message::RemoveFromPlaylist(remove_pl, remove_track)),
                                ]
                                .spacing(6)
                                .align_y(Alignment::Center),
                            )
                        },
                    );
                    scrollable(list)
                        .height(Length::Fill)
                        .style(move |_, status| style::quiet_scrollable(p, status))
                        .into()
                };

                return column![
                    button(text("Back to playlists").size(12).color(p.text_secondary))
                        .padding([4, 8])
                        .style(move |_, status| style::icon_button(p, false, status))
                        .on_press(Message::ClosePlaylist),
                    header,
                    rename_bar,
                    rule::horizontal(1).style(move |_| style::hairline_rule(p)),
                    tracks_view,
                ]
                .spacing(14)
                .into();
            }
        }

        let create_bar = row![
            text_input("New playlist name", &self.playlist_name_input)
                .on_input(Message::PlaylistNameChanged)
                .padding([9, 12])
                .size(13)
                .style(move |_, status| style::text_field(p, status))
                .width(Length::Fill),
            button(text("Create").size(12))
                .padding([9, 18])
                .style(move |_, status| style::accent_button(p, status))
                .on_press(Message::CreatePlaylist),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let list: Element<'_, Message> = if self.playlists.is_empty() {
            container(
                column![
                    text("No playlists yet.").size(14).color(p.text_primary),
                    text("Create one above to group tracks without moving files on disk.")
                        .size(12)
                        .color(p.text_secondary),
                ]
                .spacing(4),
            )
            .padding(20)
            .width(Length::Fill)
            .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04)))
            .into()
        } else {
            let col =
                self.playlists
                    .iter()
                    .enumerate()
                    .fold(Column::new().spacing(2), |c, (i, pl)| {
                        let pid_open = pl.id.clone();
                        let pid_play = pl.id.clone();
                        let pid_add = pl.id.clone();
                        let tint = self.sleeve_color(i + 1);
                        let real_count = self.tracks_for_playlist(&pl.id).len();
                        let count = if real_count == 1 {
                            "1 track".to_string()
                        } else {
                            format!("{real_count} tracks")
                        };
                        c.push(
                            row![
                                button(
                                    row![
                                        container(
                                            text(monogram(&pl.name)).size(13).color(Color::WHITE),
                                        )
                                        .width(Length::Fixed(42.0))
                                        .height(Length::Fixed(42.0))
                                        .align_x(Horizontal::Center)
                                        .align_y(Vertical::Center)
                                        .style(move |_| style::cover_tile(tint, 6.0)),
                                        column![
                                            text(pl.name.clone()).size(14).color(p.text_primary),
                                            text(count).size(11).color(p.text_secondary),
                                        ]
                                        .spacing(2),
                                    ]
                                    .spacing(12)
                                    .align_y(Alignment::Center),
                                )
                                .width(Length::Fill)
                                .padding([6, 8])
                                .style(move |_, status| style::row_button(p, false, status))
                                .on_press(Message::OpenPlaylist(pid_open)),
                                button(
                                    row![icons::play(12.0, Color::BLACK), text("Play").size(12)]
                                        .spacing(5)
                                        .align_y(Alignment::Center),
                                )
                                .padding([6, 14])
                                .style(|_, status| style::white_pill_button(status))
                                .on_press(Message::PlayPlaylist(pid_play)),
                                button(text("Add current").size(12))
                                    .padding([6, 14])
                                    .style(move |_, status| style::create_pill_button(p, status))
                                    .on_press(Message::AddCurrentToPlaylist(pid_add)),
                                delete_control(
                                    p,
                                    format!("pl:{}", pl.id),
                                    self.pending_delete.as_deref(),
                                    Message::DeletePlaylist(pl.id.clone()),
                                    "Delete",
                                ),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        )
                    });
            scrollable(col)
                .height(Length::Fill)
                .style(move |_, status| style::quiet_scrollable(p, status))
                .into()
        };

        column![
            text("Playlists").size(24).color(p.text_primary),
            create_bar,
            list,
        ]
        .spacing(14)
        .into()
    }

    fn view_stats(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let events = self.db.list_play_events(500).unwrap_or_default();
        let now_ms = now_epoch_ms();
        let summary = compute_summary(&events, now_ms);
        let patterns = compute_patterns(&events, now_ms);
        let top_tr = top_tracks(&events, 5);
        let mut artist_totals: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for ev in &events {
            if is_valid_scrobble(ev.listened_ms, ev.duration_ms) {
                let entry = artist_totals.entry(ev.artist.clone()).or_insert((0, 0));
                entry.0 += 1;
                entry.1 += ev.listened_ms;
            }
        }
        let mut top_art: Vec<(String, u64, u64)> = artist_totals
            .into_iter()
            .map(|(name, (plays, ms))| (name, plays, ms))
            .collect();
        top_art.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
        top_art.truncate(5);

        let lead = container(
            column![
                text("All time listening").size(12).color(p.text_secondary),
                text(format_duration_ms(summary.all_time.listened_ms))
                    .size(40)
                    .color(p.text_primary),
                text(format!(
                    "{} valid plays recorded",
                    summary.all_time.play_count
                ))
                .size(13)
                .color(p.accent),
            ]
            .spacing(6),
        )
        .padding([20, 22])
        .width(Length::FillPortion(2))
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        let period_row = |label: &'static str, value: String| {
            column![
                row![
                    text(label).size(13).color(p.text_secondary),
                    Space::new().width(Length::Fill),
                    text(value).size(16).color(p.text_primary),
                ]
                .padding([12, 4])
                .align_y(Alignment::Center),
                rule::horizontal(1).style(move |_| style::hairline_rule(p)),
            ]
        };

        let breakdown = column![
            period_row("Today", format_duration_ms(summary.today.listened_ms)),
            period_row(
                "Last 7 days",
                format_duration_ms(summary.last_7d.listened_ms)
            ),
            period_row(
                "Last 30 days",
                format_duration_ms(summary.last_30d.listened_ms)
            ),
        ]
        .width(Length::FillPortion(3));

        let snap = self.player.snapshot();
        let src_rate = if snap.source_sample_rate > 0 {
            format!("{:.1} kHz", snap.source_sample_rate as f32 / 1000.0)
        } else {
            "Idle".to_string()
        };
        let out_rate = format!("{:.1} kHz", snap.output_sample_rate as f32 / 1000.0);
        let ch_label = match snap.channels {
            1 => "Mono".to_string(),
            2 => "Stereo".to_string(),
            n => format!("{n} ch"),
        };
        let mode_label = if snap.source_sample_rate == 0 {
            "Waiting for track"
        } else if snap.bit_matched {
            "Bit-matched passthrough"
        } else {
            "Hermite 4-point resampled"
        };
        let path_card = container(
            column![
                text("Audio path").size(14).color(p.text_primary),
                row![
                    column![
                        text("Source").size(11).color(p.text_tertiary),
                        text(src_rate).size(13).color(p.text_primary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    column![
                        text("Output").size(11).color(p.text_tertiary),
                        text(out_rate).size(13).color(p.text_primary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    column![
                        text("Channels").size(11).color(p.text_tertiary),
                        text(ch_label).size(13).color(p.text_primary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    column![
                        text("Resampler").size(11).color(p.text_tertiary),
                        text(mode_label).size(13).color(p.accent),
                    ]
                    .spacing(2)
                    .width(Length::FillPortion(2)),
                    column![
                        text("Underruns").size(11).color(p.text_tertiary),
                        text(format!("{}", snap.underruns)).size(13).color(
                            if snap.underruns == 0 {
                                style::STATUS_OK
                            } else {
                                style::STATUS_ERR
                            }
                        ),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                ]
                .spacing(12),
            ]
            .spacing(10),
        )
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        let streak_card = container(
            row![
                column![
                    text("Current Streak").size(11).color(p.text_tertiary),
                    text(format!("{} day(s)", patterns.current_streak_days))
                        .size(16)
                        .color(p.accent),
                ]
                .spacing(2)
                .width(Length::Fill),
                column![
                    text("Longest Streak").size(11).color(p.text_tertiary),
                    text(format!("{} day(s)", patterns.longest_streak_days))
                        .size(16)
                        .color(p.text_primary),
                ]
                .spacing(2)
                .width(Length::Fill),
                column![
                    text("Peak Listening Hour (UTC)")
                        .size(11)
                        .color(p.text_tertiary),
                    text(
                        patterns
                            .peak_hour_utc
                            .map(|h| format!("{h:02}:00 UTC"))
                            .unwrap_or_else(|| "—".to_string())
                    )
                    .size(16)
                    .color(p.text_primary),
                ]
                .spacing(2)
                .width(Length::Fill),
            ]
            .spacing(12),
        )
        .padding([14, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        let mut top_artists_col =
            column![text("Top Artists").size(14).color(p.text_primary)].spacing(6);
        if top_art.is_empty() {
            top_artists_col =
                top_artists_col.push(text("No plays yet.").size(12).color(p.text_tertiary));
        } else {
            for (idx, (name, play_count, listened_ms)) in top_art.iter().enumerate() {
                top_artists_col = top_artists_col.push(
                    row![
                        text(format!("{}. {}", idx + 1, name))
                            .size(12)
                            .color(p.text_primary)
                            .width(Length::Fill),
                        text(format!(
                            "{play_count} plays · {}",
                            format_duration_ms(*listened_ms)
                        ))
                        .size(11)
                        .color(p.text_secondary),
                    ]
                    .align_y(Alignment::Center),
                );
            }
        }

        let mut top_tracks_col =
            column![text("Top Tracks").size(14).color(p.text_primary)].spacing(6);
        if top_tr.is_empty() {
            top_tracks_col =
                top_tracks_col.push(text("No plays yet.").size(12).color(p.text_tertiary));
        } else {
            for (idx, t) in top_tr.iter().enumerate() {
                let title = self
                    .tracks
                    .iter()
                    .find(|tr| tr.id == t.track_id)
                    .map(|tr| tr.title.as_str())
                    .unwrap_or(t.track_id.as_str());
                top_tracks_col = top_tracks_col.push(
                    row![
                        text(format!("{}. {}", idx + 1, title))
                            .size(12)
                            .color(p.text_primary)
                            .width(Length::Fill),
                        text(format!(
                            "{} plays · {}",
                            t.play_count,
                            format_duration_ms(t.total_listened_ms)
                        ))
                        .size(11)
                        .color(p.text_secondary),
                    ]
                    .align_y(Alignment::Center),
                );
            }
        }

        let charts_row = row![
            container(top_artists_col)
                .padding([14, 16])
                .width(Length::Fill)
                .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04))),
            container(top_tracks_col)
                .padding([14, 16])
                .width(Length::Fill)
                .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04))),
        ]
        .spacing(12);

        scrollable(
            column![
                text("Listening").size(24).color(p.text_primary),
                row![lead, breakdown].spacing(28).align_y(Alignment::Start),
                streak_card,
                charts_row,
                path_card,
                text("Stored locally in your database. Zero telemetry.")
                    .size(12)
                    .color(p.text_tertiary),
            ]
            .spacing(16),
        )
        .height(Length::Fill)
        .style(move |_, status| style::quiet_scrollable(p, status))
        .into()
    }

    fn view_downloads(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let consent_block: Element<'_, Message> = if self.consent_accepted {
            container(
                text("Personal archiving notice accepted. Only verified HTTPS YouTube links are allowed.")
                    .size(12)
                    .color(style::STATUS_OK),
            )
            .padding([12, 14])
            .width(Length::Fill)
            .style(move |_| {
                style::callout_surface(p, Color::from_rgba(48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0, 0.10))
            })
            .into()
        } else {
            container(
                row![
                    column![
                        text("Personal archiving notice")
                            .size(13)
                            .color(p.text_primary),
                        text("Download only content you have the right to save.")
                            .size(12)
                            .color(p.text_secondary),
                    ]
                    .spacing(3)
                    .width(Length::Fill),
                    button(text("Accept").size(12))
                        .padding([8, 16])
                        .style(|_, status| style::white_pill_button(status))
                        .on_press(Message::AcceptConsent),
                ]
                .spacing(16)
                .align_y(Alignment::Center),
            )
            .padding([14, 16])
            .width(Length::Fill)
            .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.06)))
            .into()
        };

        let ytdlp_block = match &self.yt_dlp_path {
            Some(path) => {
                let ver_label = self
                    .yt_dlp_version
                    .as_deref()
                    .map(|v| format!(" ({v})"))
                    .unwrap_or_default();
                let update_label = if self.is_updating_yt_dlp {
                    "Updating..."
                } else {
                    "Update yt-dlp"
                };
                container(
                    row![
                        text(format!("yt-dlp ready{ver_label}: {}", path.display()))
                            .size(12)
                            .color(style::STATUS_OK)
                            .width(Length::Fill),
                        button(text(update_label).size(11))
                            .padding([6, 12])
                            .style(move |_, status| style::create_pill_button(p, status))
                            .on_press(Message::InstallOrUpdateYtDlp),
                        button(text("Recheck").size(11))
                            .padding([6, 12])
                            .style(move |_, status| style::create_pill_button(p, status))
                            .on_press(Message::RefreshYtDlp),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([10, 14])
                .width(Length::Fill)
                .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.05)))
            }
            None => {
                let install_label = if self.is_updating_yt_dlp {
                    "Installing..."
                } else {
                    "Install yt-dlp"
                };
                container(
                    row![
                        column![
                            text("yt-dlp not installed yet")
                                .size(13)
                                .color(p.text_primary),
                            text("Click Install yt-dlp to download the official SHA-256 verified binary, or it will auto-install on first import.")
                                .size(12)
                                .color(p.text_secondary),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        button(text(install_label).size(12))
                            .padding([8, 16])
                            .style(move |_, status| style::accent_button(p, status))
                            .on_press(Message::InstallOrUpdateYtDlp),
                        button(text("Check again").size(12))
                            .padding([8, 14])
                            .style(move |_, status| style::create_pill_button(p, status))
                            .on_press(Message::RefreshYtDlp),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([12, 14])
                .width(Length::Fill)
                .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.06)))
            }
        };

        let url_row = row![
            text_input(
                "https://music.youtube.com/playlist?list=... or watch?v=...",
                &self.url_input,
            )
            .on_input(Message::UrlInputChanged)
            .padding([10, 14])
            .size(13)
            .style(move |_, status| style::text_field(p, status))
            .width(Length::Fill),
            button(text("Validate").size(12))
                .padding([9, 16])
                .style(move |_, status| style::create_pill_button(p, status))
                .on_press(Message::ValidateUrl),
            button(
                text(if self.is_importing {
                    "Importing..."
                } else {
                    "Import & Download"
                })
                .size(12)
            )
            .padding([9, 18])
            .style(move |_, status| style::accent_button(p, status))
            .on_press(Message::StartImport),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let options_row = row![
            text_input(
                "Save to playlist name (optional)",
                &self.import_playlist_name,
            )
            .on_input(Message::ImportPlaylistNameChanged)
            .padding([8, 12])
            .size(12)
            .style(move |_, status| style::text_field(p, status))
            .width(Length::Fill),
            text_input(
                "Download folder (default: downloads)",
                &self.import_output_dir
            )
            .on_input(Message::ImportDirChanged)
            .padding([8, 12])
            .size(12)
            .style(move |_, status| style::text_field(p, status))
            .width(Length::Fill),
        ]
        .spacing(8);

        let feedback: Element<'_, Message> = match &self.url_validation_status {
            Some((true, msg)) => text(msg).size(12).color(style::STATUS_OK).into(),
            Some((false, msg)) => text(msg).size(12).color(style::STATUS_ERR).into(),
            None => {
                text("Paste a YouTube or YouTube Music track or playlist URL to import locally.")
                    .size(12)
                    .color(p.text_secondary)
                    .into()
            }
        };

        let mut content = column![
            text("YouTube Import").size(24).color(p.text_primary),
            consent_block,
            ytdlp_block,
            url_row,
            options_row,
            feedback,
        ]
        .spacing(12);

        if !self.import_items.is_empty() {
            let done_count = self
                .import_items
                .iter()
                .filter(|item| item.state == ImportItemState::Done)
                .count();
            let failed_count = self
                .import_items
                .iter()
                .filter(|item| item.state == ImportItemState::Failed)
                .count();
            let header = row![
                text("Download progress").size(14).color(p.text_primary),
                Space::new().width(Length::Fill),
                text(format!("{done_count} done · {failed_count} failed"))
                    .size(11)
                    .color(p.text_secondary),
            ]
            .align_y(Alignment::Center);
            content = content.push(rule::horizontal(1).style(move |_| style::hairline_rule(p)));
            content = content.push(header);

            for item in &self.import_items {
                let status_color = match item.state {
                    ImportItemState::Done => style::STATUS_OK,
                    ImportItemState::Failed => style::STATUS_ERR,
                    ImportItemState::Downloading => p.accent,
                };
                let percent_label = if item.state == ImportItemState::Failed {
                    "Failed".to_string()
                } else {
                    let pct = if item.state == ImportItemState::Done {
                        100.0
                    } else {
                        item.percent.unwrap_or(0.0)
                    };
                    format!("{:.0}%", pct.clamp(0.0, 100.0))
                };
                let mut title_row = row![text(truncate_label(&item.title, 56))
                    .size(13)
                    .color(p.text_primary),]
                .spacing(8)
                .align_y(Alignment::Center);
                if let (Some(idx), Some(count)) = (item.playlist_index, item.playlist_count) {
                    title_row = title_row.push(
                        text(format!("{idx}/{count}"))
                            .size(11)
                            .color(p.text_tertiary),
                    );
                }
                title_row = title_row.push(Space::new().width(Length::Fill));
                title_row = title_row.push(text(item.state.label()).size(11).color(status_color));
                title_row = title_row.push(text(percent_label).size(11).color(p.text_secondary));

                let bar = progress_bar(0.0..=1.0, item.progress_fraction())
                    .girth(Length::Fixed(6.0))
                    .style(move |_| style::download_progress_bar(p));
                let detail_color = if item.state == ImportItemState::Failed {
                    style::STATUS_ERR
                } else {
                    p.text_secondary
                };
                let detail = text(truncate_label(&item.detail_line(), 120))
                    .size(11)
                    .color(detail_color);
                let card = container(column![title_row, bar, detail].spacing(6))
                    .width(Length::Fill)
                    .padding([10, 12])
                    .style(move |_| {
                        style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045))
                    });
                content = content.push(card);
            }
        }

        if !self.import_log.is_empty() {
            content = content.push(rule::horizontal(1).style(move |_| style::hairline_rule(p)));
            content = content.push(text("Recent imports").size(14).color(p.text_primary));
            for entry in self.import_log.iter().take(6) {
                content = content.push(text(entry).size(12).color(p.text_secondary));
            }
        }

        // Manual local file import fallback (F-16).
        content = content.push(rule::horizontal(1).style(move |_| style::hairline_rule(p)));
        content = content.push(
            text("Manual file import fallback")
                .size(14)
                .color(p.text_primary),
        );
        content = content.push(
            row![
                text_input(
                    "Local audio file path (.mp3, .flac, .m4a, .opus, .ogg)...",
                    &self.manual_import_path,
                )
                .on_input(Message::ManualImportPathChanged)
                .padding([8, 12])
                .size(12)
                .style(move |_, status| style::text_field(p, status))
                .width(Length::Fill),
                button(text("Import Local File").size(12))
                    .padding([8, 14])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::RunManualFileImport),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );

        // Experimental YT Music Cookie Auth & Playlist Sync (F-17, F-18).
        content = content.push(rule::horizontal(1).style(move |_| style::hairline_rule(p)));
        let session_badge = if self.yt_music_session_active {
            "Session active (OS Keyring)"
        } else {
            "No session stored"
        };
        content = content.push(
            row![
                text("YT Music Sync (Experimental)")
                    .size(14)
                    .color(p.text_primary),
                Space::new().width(Length::Fill),
                text(session_badge)
                    .size(11)
                    .color(if self.yt_music_session_active {
                        style::STATUS_OK
                    } else {
                        p.text_tertiary
                    }),
            ]
            .align_y(Alignment::Center),
        );
        content = content.push(
            text(EXPERIMENTAL_COOKIE_AUTH_WARNING)
                .size(11)
                .color(p.text_secondary),
        );
        content = content.push(
            row![
                text_input(
                    "Paste Netscape cookies.txt or Cookie header (scoped to YouTube only)...",
                    &self.cookie_input,
                )
                .on_input(Message::CookieInputChanged)
                .padding([8, 12])
                .size(12)
                .style(move |_, status| style::text_field(p, status))
                .width(Length::Fill),
                button(text("Save to Keyring").size(11))
                    .padding([8, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::SaveYtMusicCookies),
                button(text("Sync Playlist").size(11))
                    .padding([8, 12])
                    .style(move |_, status| style::accent_button(p, status))
                    .on_press(Message::SyncYtMusicWithSession),
                button(text("Clear").size(11).color(p.text_secondary))
                    .padding([8, 12])
                    .style(move |_, status| style::icon_button(p, false, status))
                    .on_press(Message::ClearYtMusicCookies),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        if let Some(sync_msg) = &self.yt_music_sync_status {
            content = content.push(text(sync_msg).size(11).color(p.text_secondary));
        }

        // Persistent download queue (F-13).
        content = content.push(rule::horizontal(1).style(move |_| style::hairline_rule(p)));
        let pause_label = if self.downloads_paused {
            "Resume Queue"
        } else {
            "Pause Queue"
        };
        content = content.push(
            row![
                text("Persistent download queue")
                    .size(14)
                    .color(p.text_primary),
                Space::new().width(Length::Fill),
                button(text(pause_label).size(11))
                    .padding([6, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::ToggleDownloadQueuePause),
                button(text("Clear Completed").size(11).color(p.text_secondary))
                    .padding([6, 12])
                    .style(move |_, status| style::icon_button(p, false, status))
                    .on_press(Message::ClearCompletedDownloads),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );

        if self.download_queue.is_empty() {
            content = content.push(
                text("No queued or recent download jobs.")
                    .size(12)
                    .color(p.text_tertiary),
            );
        } else {
            for item in self.download_queue.iter().take(12) {
                let (status_label, status_color) = match &item.status {
                    DownloadStatus::Queued => ("Queued".to_string(), p.text_secondary),
                    DownloadStatus::Downloading => ("Downloading".to_string(), p.accent),
                    DownloadStatus::Completed => ("Completed".to_string(), style::STATUS_OK),
                    DownloadStatus::Failed { reason } => (
                        format!("Failed: {}", truncate_label(reason, 48)),
                        style::STATUS_ERR,
                    ),
                    DownloadStatus::Cancelled => ("Cancelled".to_string(), p.text_secondary),
                };
                let mut row_item = row![column![
                    text(truncate_label(&item.url, 72))
                        .size(12)
                        .color(p.text_primary),
                    text(format!("{status_label} · attempts: {}", item.attempts))
                        .size(11)
                        .color(status_color),
                ]
                .spacing(2)
                .width(Length::Fill),]
                .spacing(8)
                .align_y(Alignment::Center);

                if matches!(
                    item.status,
                    DownloadStatus::Failed { .. }
                        | DownloadStatus::Queued
                        | DownloadStatus::Cancelled
                ) {
                    row_item = row_item.push(
                        button(text("Retry").size(11))
                            .padding([5, 12])
                            .style(move |_, status| style::create_pill_button(p, status))
                            .on_press(Message::RetryDownloadItem(item.id.clone())),
                    );
                }

                content = content.push(
                    container(row_item)
                        .padding([8, 12])
                        .width(Length::Fill)
                        .style(move |_| {
                            style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04))
                        }),
                );
            }
        }

        scrollable(content)
            .height(Length::Fill)
            .style(move |_, status| style::quiet_scrollable(p, status))
            .into()
    }

    fn view_grouped(&self, by_artist: bool) -> Element<'_, Message> {
        let p = &self.palette;
        if let Some((group_is_artist, group_name)) = &self.selected_group {
            if *group_is_artist == by_artist {
                let matching: Vec<(usize, &Track)> = self
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        if by_artist {
                            track_artists_list(t)
                                .iter()
                                .any(|a| a.eq_ignore_ascii_case(group_name))
                        } else {
                            t.genre.as_deref().unwrap_or("Untagged") == group_name
                        }
                    })
                    .collect();

                let mut header = row![
                    button(text("<- Back").size(12).color(p.text_secondary))
                        .padding([6, 12])
                        .style(move |_, status| style::create_pill_button(p, status))
                        .on_press(Message::SelectGroup(None)),
                    text(group_name).size(24).color(p.text_primary),
                    Space::new().width(Length::Fill),
                ]
                .spacing(12)
                .align_y(Alignment::Center);

                if let Some((first_idx, _)) = matching.first() {
                    header = header.push(
                        button(text("Play").size(12))
                            .padding([7, 16])
                            .style(move |_, status| style::accent_button(p, status))
                            .on_press(Message::PlayTrack(*first_idx)),
                    );
                }

                let mut list = Column::new().spacing(4);
                for (idx, t) in matching {
                    let active = self.current_index == Some(idx);
                    let row_ui = button(
                        row![
                            text(&t.title)
                                .size(13)
                                .color(if active { p.accent } else { p.text_primary })
                                .width(Length::FillPortion(2)),
                            text(&t.artist)
                                .size(12)
                                .color(p.text_secondary)
                                .width(Length::FillPortion(2)),
                            text(format_duration_ms(t.duration_ms))
                                .size(11)
                                .color(p.text_tertiary),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12])
                    .width(Length::Fill)
                    .style(move |_, status| style::row_button(p, active, status))
                    .on_press(Message::PlayTrack(idx));
                    list = list.push(row_ui);
                }

                return column![
                    header,
                    scrollable(list)
                        .height(Length::Fill)
                        .style(move |_, status| style::quiet_scrollable(p, status)),
                ]
                .spacing(14)
                .into();
            }
        }

        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for t in &self.tracks {
            if by_artist {
                for artist in track_artists_list(t) {
                    *counts.entry(artist).or_insert(0) += 1;
                }
            } else {
                let key = t.genre.clone().unwrap_or_else(|| "Untagged".to_string());
                *counts.entry(key).or_insert(0) += 1;
            }
        }
        let heading = if by_artist { "Artists" } else { "Genres" };
        let radius = if by_artist { style::RADIUS_PILL } else { 8.0 };

        let mut grid = Column::new().spacing(12);
        let items: Vec<(String, usize)> = counts.into_iter().collect();
        for chunk in items.chunks(4) {
            let mut r = Row::new().spacing(12);
            for (offset, (name, count)) in chunk.iter().enumerate() {
                let tint = self.sleeve_color(offset + 2);
                let count_str = if *count == 1 {
                    "1 song".to_string()
                } else {
                    format!("{count} songs")
                };
                let card_btn = button(
                    column![
                        container(text(monogram(name)).size(24).color(Color::WHITE))
                            .width(Length::Fixed(104.0))
                            .height(Length::Fixed(104.0))
                            .align_x(Horizontal::Center)
                            .align_y(Vertical::Center)
                            .style(move |_| style::cover_tile(tint, radius)),
                        text(name.clone()).size(13).color(p.text_primary),
                        text(count_str).size(11).color(p.text_secondary),
                    ]
                    .spacing(6),
                )
                .padding(10)
                .width(Length::Fill)
                .style(move |_, status| style::row_button(p, false, status))
                .on_press(Message::SelectGroup(Some((by_artist, name.clone()))));
                r = r.push(card_btn);
            }
            for _ in chunk.len()..4 {
                r = r.push(Space::new().width(Length::Fill));
            }
            grid = grid.push(r);
        }

        column![
            text(heading).size(24).color(p.text_primary),
            scrollable(grid)
                .height(Length::Fill)
                .style(move |_, status| style::quiet_scrollable(p, status)),
        ]
        .spacing(14)
        .into()
    }

    fn view_tag_editor(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let selected_count = self.selected_tag_track_ids.len();

        let tag_controls = column![
            row![
                text("Bulk Tag Editor").size(22).color(p.text_primary),
                Space::new().width(Length::Fill),
                text(format!("{selected_count} selected"))
                    .size(12)
                    .color(p.text_secondary),
                button(text("Select All").size(11))
                    .padding([6, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::SelectAllTagTracks),
                button(text("Clear").size(11).color(p.text_secondary))
                    .padding([6, 12])
                    .style(move |_, status| style::icon_button(p, false, status))
                    .on_press(Message::ClearTagTrackSelection),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                text_input("Artist (splits collaborations)", &self.bulk_artist_input)
                    .on_input(Message::BulkArtistChanged)
                    .padding([8, 12])
                    .size(12)
                    .style(move |_, status| style::text_field(p, status))
                    .width(Length::Fill),
                text_input("Album", &self.bulk_album_input)
                    .on_input(Message::BulkAlbumChanged)
                    .padding([8, 12])
                    .size(12)
                    .style(move |_, status| style::text_field(p, status))
                    .width(Length::Fill),
                text_input("Genre", &self.bulk_genre_input)
                    .on_input(Message::BulkGenreChanged)
                    .padding([8, 12])
                    .size(12)
                    .style(move |_, status| style::text_field(p, status))
                    .width(Length::Fill),
                button(text("Apply Tags").size(12))
                    .padding([8, 16])
                    .style(move |_, status| style::accent_button(p, status))
                    .on_press(Message::ApplyBulkTags),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        let mut track_list = Column::new().spacing(4);
        for track in self.tracks.iter().take(150) {
            let is_selected = self.selected_tag_track_ids.contains(&track.id);
            let check = if is_selected { "[x]" } else { "[ ]" };
            let genre_label = track.genre.as_deref().unwrap_or("-");
            track_list = track_list.push(
                button(
                    row![
                        text(check).size(12).color(if is_selected {
                            p.accent
                        } else {
                            p.text_tertiary
                        }),
                        text(&track.title)
                            .size(12)
                            .color(p.text_primary)
                            .width(Length::FillPortion(2)),
                        text(&track.artist)
                            .size(12)
                            .color(p.text_secondary)
                            .width(Length::FillPortion(2)),
                        text(genre_label)
                            .size(11)
                            .color(p.text_tertiary)
                            .width(Length::FillPortion(1)),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(move |_, status| style::row_button(p, is_selected, status))
                .on_press(Message::ToggleTagSelectTrack(track.id.clone())),
            );
        }

        let portability = column![
            text("Portable Playlists (.m3u8) & Backups (.musicbak)")
                .size(15)
                .color(p.text_primary),
            row![
                text_input("Path to .m3u8 playlist file...", &self.m3u8_path_input)
                    .on_input(Message::M3u8PathChanged)
                    .padding([8, 12])
                    .size(12)
                    .style(move |_, status| style::text_field(p, status))
                    .width(Length::Fill),
                button(text("Export M3U8").size(11))
                    .padding([8, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::ExportSelectedPlaylistM3u8),
                button(text("Import M3U8").size(11))
                    .padding([8, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::ImportM3u8IntoPlaylist),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                text_input(
                    "Path to .musicbak backup bundle...",
                    &self.backup_path_input
                )
                .on_input(Message::BackupPathChanged)
                .padding([8, 12])
                .size(12)
                .style(move |_, status| style::text_field(p, status))
                .width(Length::Fill),
                button(text("Export Backup").size(11))
                    .padding([8, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::ExportMusicbakBackup),
                button(text("Restore Backup").size(11))
                    .padding([8, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::RestoreMusicbakBackup),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(8);

        column![
            tag_controls,
            scrollable(track_list)
                .height(Length::Fill)
                .style(move |_, status| style::quiet_scrollable(p, status)),
            rule::horizontal(1).style(move |_| style::hairline_rule(p)),
            portability,
        ]
        .spacing(12)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn view_queue(&self, alpha: f32) -> Element<'_, Message> {
        let p = &self.palette;
        let header = row![
            text("Queue").size(15).color(p.text_primary),
            Space::new().width(Length::Fill),
            button(icons::close(16.0, p.text_secondary))
                .padding(6)
                .style(move |_, status| style::icon_button(p, false, status))
                .on_press(Message::ToggleQueue),
        ]
        .align_y(Alignment::Center);

        let body: Element<'_, Message> = if self.tracks.is_empty() {
            container(
                column![
                    icons::queue(34.0, p.text_primary),
                    text("Add to your queue").size(16).color(p.text_primary),
                    text("Scan a local folder to populate your queue.")
                        .size(12)
                        .color(p.text_secondary),
                    Space::new().height(8),
                    button(text("Find something to play").size(12))
                        .padding([10, 18])
                        .style(|_, status| style::white_pill_button(status))
                        .on_press(Message::Navigate(View::Home)),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .into()
        } else {
            let mut list = Column::new().spacing(4);
            if let Some(idx) = self.current_index {
                if let Some(t) = self.tracks.get(idx) {
                    list = list.push(text("Now playing").size(13).color(p.text_primary));
                    list = list.push(queue_row(p, idx, t, self.sleeve_color(idx), true));
                    list = list.push(Space::new().height(8));
                }
            }
            list = list.push(text("Next up").size(13).color(p.text_primary));
            for (idx, t) in self.tracks.iter().enumerate() {
                if self.current_index == Some(idx) {
                    continue;
                }
                let is_dragging = self.dragging_queue_idx == Some(idx);
                let is_drop_target = self.dragging_queue_idx.is_some()
                    && self.dragging_queue_idx != Some(idx)
                    && self.drag_hover_queue_idx == Some(idx);
                list = list.push(queue_next_row(
                    p,
                    idx,
                    t,
                    self.sleeve_color(idx),
                    is_dragging,
                    is_drop_target,
                ));
            }
            scrollable(list)
                .height(Length::Fill)
                .style(move |_, status| style::quiet_scrollable(p, status))
                .into()
        };

        container(column![header, body].spacing(12).padding([14, 12]))
            .width(Length::Fixed(272.0))
            .height(Length::Fill)
            .style(move |_| style::side_panel(p, alpha))
            .into()
    }

    fn view_player_bar(&self, alpha: f32) -> Element<'_, Message> {
        let p = &self.palette;
        let (title, artist, max_secs, mono) = match self.current_track() {
            Some(t) => (
                t.title.as_str(),
                t.artist.as_str(),
                (t.duration_ms as f32 / 1000.0).max(1.0),
                monogram(&t.title),
            ),
            None => ("Nothing playing", "Select a track", 1.0, "R".to_string()),
        };
        let is_playing = self.player.state() == PlaybackState::Playing;
        let repeat_active = self.repeat_mode != RepeatMode::Off;
        let sleeve_bg = self.ambient_color();
        let muted = self.volume <= 0.001;

        let mut track_info = column![
            text(title).size(13).color(p.text_primary),
            text(artist).size(11).color(p.text_secondary),
        ]
        .spacing(1);
        if let Some(err) = &self.last_playback_error {
            track_info = track_info.push(
                text(truncate_label(err, 36))
                    .size(10)
                    .color(style::STATUS_ERR),
            );
        }

        let left = row![
            container(text(mono).size(15).color(Color::WHITE))
                .width(Length::Fixed(48.0))
                .height(Length::Fixed(48.0))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .style(move |_| style::cover_tile(sleeve_bg, 6.0)),
            track_info,
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fixed(260.0));

        let play_btn = button(if is_playing {
            icons::pause(16.0, Color::BLACK)
        } else {
            icons::play(16.0, Color::BLACK)
        })
        .width(Length::Fixed(34.0))
        .height(Length::Fixed(34.0))
        .style(|_, status| style::white_pill_button(status))
        .on_press(Message::TogglePlayPause);

        let controls = row![
            button(icons::shuffle(16.0, p.text_secondary))
                .padding(6)
                .style(move |_, status| style::icon_button(p, false, status))
                .on_press(Message::SmartShuffle),
            button(icons::prev(16.0, p.text_secondary))
                .padding(6)
                .style(move |_, status| style::icon_button(p, false, status))
                .on_press(Message::PreviousTrack),
            play_btn,
            button(icons::next(16.0, p.text_secondary))
                .padding(6)
                .style(move |_, status| style::icon_button(p, false, status))
                .on_press(Message::NextTrack),
            button(icons::repeat(
                16.0,
                if repeat_active {
                    p.accent
                } else {
                    p.text_secondary
                }
            ))
            .padding(6)
            .style(move |_, status| style::icon_button(p, repeat_active, status))
            .on_press(Message::CycleRepeat),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let seek_row = row![
            text(format_duration_ms((self.seek_secs * 1000.0) as u64))
                .size(11)
                .color(p.text_tertiary)
                .width(Length::Fixed(34.0))
                .align_x(Horizontal::Right),
            slider(0.0..=max_secs, self.seek_secs, Message::SeekChanged)
                .step(0.1_f32)
                .style(move |_, status| style::spotify_slider(p, status))
                .width(Length::Fill),
            text(format_duration_ms((max_secs * 1000.0) as u64))
                .size(11)
                .color(p.text_tertiary)
                .width(Length::Fixed(34.0)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        let center = column![controls, seek_row]
            .spacing(4)
            .align_x(Alignment::Center)
            .width(Length::Fill);

        let right = row![
            button(icons::lyrics(
                17.0,
                if self.view == View::Lyrics {
                    p.accent
                } else {
                    p.text_secondary
                }
            ))
            .padding(6)
            .style(move |_, status| style::icon_button(p, self.view == View::Lyrics, status))
            .on_press(Message::ToggleLyricsView),
            button(icons::queue(
                17.0,
                if self.show_queue {
                    p.accent
                } else {
                    p.text_secondary
                }
            ))
            .padding(6)
            .style(move |_, status| style::icon_button(p, self.show_queue, status))
            .on_press(Message::ToggleQueue),
            button(icons::volume(17.0, p.text_secondary, muted))
                .padding(6)
                .style(move |_, status| style::icon_button(p, false, status))
                .on_press(Message::ToggleMute),
            slider(0.0..=1.0, self.volume, Message::VolumeChanged)
                .step(0.01_f32)
                .style(move |_, status| style::spotify_slider(p, status))
                .width(Length::Fixed(96.0)),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .width(Length::Fixed(200.0));

        container(
            row![left, center, right]
                .spacing(20)
                .padding([6, 12])
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(68.0))
        .style(move |_| style::player_bar_panel(p, alpha))
        .into()
    }
}

struct SidebarItem<'a> {
    title: String,
    subtitle: String,
    tint: Color,
    radius: f32,
    art: Element<'a, Message>,
    active: bool,
    on_press: Message,
}

fn sidebar_item<'a>(p: &'a Palette, item: SidebarItem<'a>) -> Element<'a, Message> {
    let SidebarItem {
        title,
        subtitle,
        tint,
        radius,
        art,
        active,
        on_press,
    } = item;
    button(
        row![
            container(art)
                .width(Length::Fixed(42.0))
                .height(Length::Fixed(42.0))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .style(move |_| style::cover_tile(tint, radius)),
            column![
                text(title)
                    .size(13)
                    .color(if active { p.accent } else { p.text_primary }),
                text(subtitle).size(11).color(p.text_secondary),
            ]
            .spacing(2),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6, 6])
    .style(move |_, status| style::row_button(p, active, status))
    .on_press(on_press)
    .into()
}

/// Two-step destructive control: a trash icon first, then an explicit
/// confirm button (plus a cancel icon) so nothing is deleted by one stray click.
fn delete_control<'a>(
    p: &'a Palette,
    key: String,
    pending: Option<&str>,
    on_confirm: Message,
    confirm_label: &'static str,
) -> Element<'a, Message> {
    if pending == Some(key.as_str()) {
        row![
            button(text(confirm_label).size(12))
                .padding([6, 14])
                .style(|_, status| style::danger_button(status))
                .on_press(on_confirm),
            button(
                container(icons::close(14.0, p.text_secondary))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fixed(30.0))
            .height(Length::Fixed(30.0))
            .padding(0)
            .style(move |_, status| style::icon_button(p, false, status))
            .on_press(Message::CancelDelete),
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .into()
    } else {
        button(
            container(icons::trash(15.0, p.text_secondary))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center),
        )
        .width(Length::Fixed(30.0))
        .height(Length::Fixed(30.0))
        .padding(0)
        .style(move |_, status| style::icon_button(p, false, status))
        .on_press(Message::RequestDelete(key))
        .into()
    }
}

fn queue_row<'a>(
    p: &'a Palette,
    idx: usize,
    track: &'a Track,
    tint: Color,
    active: bool,
) -> Element<'a, Message> {
    button(
        row![
            container(text(monogram(&track.title)).size(12).color(Color::WHITE))
                .width(Length::Fixed(40.0))
                .height(Length::Fixed(40.0))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .style(move |_| style::cover_tile(tint, 5.0)),
            column![
                text(&track.title)
                    .size(13)
                    .color(if active { p.accent } else { p.text_primary }),
                text(&track.artist).size(11).color(p.text_secondary),
            ]
            .spacing(2),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6, 6])
    .style(move |_, status| style::row_button(p, active, status))
    .on_press(Message::PlayTrack(idx))
    .into()
}

fn queue_next_row<'a>(
    p: &'a Palette,
    idx: usize,
    track: &'a Track,
    tint: Color,
    is_dragging: bool,
    is_drop_target: bool,
) -> Element<'a, Message> {
    let grip_handle = mouse_area(
        container(icons::grip(
            15.0,
            if is_dragging {
                p.accent
            } else {
                p.text_tertiary
            },
        ))
        .width(Length::Fixed(20.0))
        .height(Length::Fixed(36.0))
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center),
    )
    .on_press(Message::QueueDragStart(idx))
    .interaction(if is_dragging {
        mouse::Interaction::Grabbing
    } else {
        mouse::Interaction::Grab
    });

    let play_area = button(
        row![
            container(text(monogram(&track.title)).size(11).color(Color::WHITE))
                .width(Length::Fixed(36.0))
                .height(Length::Fixed(36.0))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .style(move |_| style::cover_tile(tint, 6.0)),
            column![
                text(&track.title).size(12).color(if is_dragging {
                    p.accent
                } else {
                    p.text_primary
                }),
                text(&track.artist).size(11).color(p.text_secondary),
            ]
            .spacing(1),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([4, 4])
    .style(move |_, status| style::row_button(p, is_dragging, status))
    .on_press(Message::PlayTrack(idx));

    let remove_btn = button(
        container(icons::close(14.0, p.text_secondary))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center),
    )
    .width(Length::Fixed(26.0))
    .height(Length::Fixed(26.0))
    .padding(0)
    .style(move |_, status| style::icon_button(p, false, status))
    .on_press(Message::QueueRemove(idx));

    let content_row = container(
        row![grip_handle, play_area, remove_btn]
            .spacing(2)
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .style(move |_| {
        if is_dragging {
            container::Style {
                background: Some(iced::Background::Color(Color::from_rgba(
                    1.0, 1.0, 1.0, 0.08,
                ))),
                border: iced::Border {
                    radius: p.radius_control.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        } else {
            container::Style::default()
        }
    });

    let drop_line: Element<'a, Message> = if is_drop_target {
        container(Space::new().width(Length::Fill).height(Length::Fixed(2.0)))
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(p.accent)),
                border: iced::Border {
                    radius: style::RADIUS_PILL.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
    } else {
        Space::new().height(Length::Fixed(0.0)).into()
    };

    mouse_area(column![drop_line, content_row].spacing(2))
        .on_enter(Message::QueueDragEnter(idx))
        .on_release(Message::QueueDrop)
        .into()
}
