//! Application state struct, initialization, and pure state accessors.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Instant;

use iced::{Color, Size};
use rustune_audio::{PlaybackCommand, PlaybackThread};
use rustune_core::{DownloadItem, Playlist, RepeatMode, Track};
use rustune_library::LibraryDb;
use rustune_platform::{SystemKeyringStore, TrayState};
use rustune_sync::YtMusicSync;

use crate::gui_helpers::{now_epoch_ms, track_artists_list};
use crate::hot_reload::{Palette, ReloadOutcome, ThemeWatcher, DEFAULT_THEME_FILE};
use crate::import_progress::{ImportItemProgress, ImportProgressHandle};
use crate::importer::{self, DEFAULT_DOWNLOAD_DIR};
use crate::installer;
use crate::lyrics::LyricsData;
use crate::paths::AppPaths;
use crate::settings::{self, AppSettings};
use crate::theme::{parse_hex_rgb, AmbientBackground, PerformanceMonitor};
use crate::updater::AppUpdateInfo;

use super::{LibraryFilter, View};

pub(super) type GroupCounts = Vec<(String, usize)>;

const TRACK_PAGE_SIZE: usize = 500;
const MAX_LOADED_TRACKS: usize = 100_000;
const MAX_AMBIENT_CACHE_ENTRIES: usize = 512;
const MAX_IMPORT_LOG_ENTRIES: usize = 50;
const MAX_FAILED_LYRICS_ENTRIES: usize = 2048;

/// Loads all tracks from `db` using paginated queries so libraries exceeding
/// 500 tracks are never silently truncated.
pub(super) fn load_all_tracks(db: &LibraryDb) -> Vec<Track> {
    let mut all = Vec::new();
    let mut offset = 0usize;
    while all.len() < MAX_LOADED_TRACKS {
        let limit = TRACK_PAGE_SIZE.min(MAX_LOADED_TRACKS - all.len());
        let Ok(page) = db.list_tracks(offset, limit) else {
            break;
        };
        let count = page.len();
        all.extend(page);
        if count < limit {
            break;
        }
        offset = offset.saturating_add(count);
    }
    all
}

/// Cached/fetch status of lyrics for a track row badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TrackLyricsStatus {
    Cached,
    Missing,
    Fetching,
    Failed,
}

/// Root Iced application state.
pub struct RustuneApp {
    pub(super) paths: AppPaths,
    pub(super) db: LibraryDb,
    pub(super) player: PlaybackThread,
    pub(super) palette: Palette,
    pub(super) theme_watcher: ThemeWatcher,
    pub(super) hot_reload_enabled: bool,
    pub(super) active_started_at_ms: Option<i64>,
    pub(super) tracks: Vec<Track>,
    pub(super) search_results: Vec<Track>,
    pub(super) playlists: Vec<Playlist>,
    pub(super) selected_playlist_id: Option<String>,
    pub(super) rename_input: String,
    pub(super) pending_delete: Option<String>,
    pub(super) current_index: Option<usize>,
    pub(super) view: View,
    pub(super) filter: LibraryFilter,
    pub(super) show_queue: bool,
    pub(super) dragging_queue_idx: Option<usize>,
    pub(super) drag_hover_queue_idx: Option<usize>,
    pub(super) offline_strict: bool,
    pub(super) performance_mode: bool,
    pub(super) perf_monitor: PerformanceMonitor,
    pub(super) app_started_at: Instant,
    pub(super) last_frame_at: Option<Instant>,
    pub(super) last_fps: Option<f32>,
    pub(super) ambient_bg: AmbientBackground,
    pub(super) ambient_color_cache: HashMap<String, String>,
    pub(super) ambient_color_order: VecDeque<String>,
    pub(super) replay_gain_enabled: bool,
    pub(super) consent_accepted: bool,
    pub(super) repeat_mode: RepeatMode,
    pub(super) seek_secs: f32,
    pub(super) volume: f32,
    pub(super) prev_volume: f32,
    pub(super) search_query: String,
    pub(super) scan_root: String,
    pub(super) playlist_name_input: String,
    pub(super) url_input: String,
    pub(super) import_playlist_name: String,
    pub(super) import_output_dir: String,
    pub(super) yt_dlp_path: Option<PathBuf>,
    pub(super) yt_dlp_version: Option<String>,
    pub(super) is_updating_yt_dlp: bool,
    pub(super) is_importing: bool,
    pub(super) import_log: Vec<String>,
    pub(super) import_progress: Option<ImportProgressHandle>,
    pub(super) import_items: Vec<ImportItemProgress>,
    pub(super) download_queue: Vec<DownloadItem>,
    pub(super) active_download_id: Option<String>,
    pub(super) downloads_paused: bool,
    pub(super) manual_import_path: String,
    pub(super) library_roots: Vec<String>,
    pub(super) last_playback_error: Option<String>,
    pub(super) last_completed_count: u64,
    pub(super) playback_watch_ticks: u8,
    pub(super) status_message: String,
    pub(super) url_validation_status: Option<(bool, String)>,
    pub(super) available_update: Option<AppUpdateInfo>,
    pub(super) update_banner_dismissed: bool,
    pub(super) update_check_in_flight: bool,
    pub(super) has_checked_update_this_session: bool,
    pub(super) is_updating_app: bool,
    pub(super) app_update_error: Option<String>,
    pub(super) setup_completed: bool,
    pub(super) show_install_wizard: bool,
    pub(super) install_dir_input: String,
    pub(super) create_desktop_shortcut: bool,
    pub(super) create_start_menu_shortcut: bool,
    pub(super) install_error: Option<String>,
    pub(super) show_uninstall_view: bool,
    pub(super) uninstall_remove_data: bool,
    pub(super) uninstall_status: Option<String>,
    pub(super) active_lyrics: Option<LyricsData>,
    pub(super) cached_lyrics_track_ids: HashSet<String>,
    pub(super) lyrics_fetching_track_ids: HashSet<String>,
    pub(super) failed_lyrics_track_ids: HashSet<String>,
    pub(super) lyrics_error: Option<String>,
    pub(super) last_lyrics_line_idx: Option<usize>,
    pub(super) lyrics_scroll_id: iced::widget::Id,
    pub(super) tray_state: TrayState,
    pub(super) selected_group: Option<(bool, String)>,
    pub(super) selected_tag_track_ids: HashSet<String>,
    pub(super) bulk_artist_input: String,
    pub(super) bulk_album_input: String,
    pub(super) bulk_genre_input: String,
    pub(super) m3u8_path_input: String,
    pub(super) backup_path_input: String,
    pub(super) cookie_input: String,
    pub(super) yt_music_session_active: bool,
    pub(super) yt_music_sync_status: Option<String>,
    pub(super) last_recap_export_path: Option<PathBuf>,
    pub(super) window_size: Size,
    pub(super) library_tracks_by_id: HashMap<String, Track>,
    pub(super) cached_artist_counts: GroupCounts,
    pub(super) cached_genre_counts: GroupCounts,
    pub(super) stats_revision: u64,
    pub(super) stats_cache: Option<super::views_stats::StatsCacheSnapshot>,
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
                            tracing::warn!(
                                error = %err,
                                source = %legacy_db.display(),
                                "could not merge legacy stats"
                            );
                        }
                    }
                }
            }
        }

        let tracks: Vec<Track> = load_all_tracks(&db)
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

        let cached_lyrics_track_ids = db.list_cached_lyrics_track_ids().unwrap_or_default();
        let initial_hex = palette
            .sleeve_palette
            .first()
            .cloned()
            .unwrap_or_else(|| "#121218".to_string());
        let ambient_bg = AmbientBackground::with_hex(&initial_hex);
        let library_tracks_by_id: HashMap<String, Track> =
            tracks.iter().map(|t| (t.id.clone(), t.clone())).collect();
        let (cached_artist_counts, cached_genre_counts) = compute_group_counts(&tracks);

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
            perf_monitor: PerformanceMonitor::default(),
            app_started_at: Instant::now(),
            last_frame_at: None,
            last_fps: None,
            ambient_bg,
            ambient_color_cache: HashMap::new(),
            ambient_color_order: VecDeque::new(),
            replay_gain_enabled: app_settings.replay_gain_enabled,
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
            cached_lyrics_track_ids,
            lyrics_fetching_track_ids: HashSet::new(),
            failed_lyrics_track_ids: HashSet::new(),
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
            last_recap_export_path: None,
            window_size: Size::new(1200.0, 760.0),
            library_tracks_by_id,
            cached_artist_counts,
            cached_genre_counts,
            stats_revision: 0,
            stats_cache: None,
        }
    }

    pub(super) fn settings_snapshot(&self) -> AppSettings {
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
            replay_gain_enabled: self.replay_gain_enabled,
        }
    }

    pub(super) fn persist_settings(&self) {
        if let Err(err) = settings::save(&self.paths.settings_path, &self.settings_snapshot()) {
            tracing::warn!(
                error = %err,
                path = %self.paths.settings_path.display(),
                "could not persist settings"
            );
        }
    }

    pub(super) fn remember_library_root(&mut self, root: &Path) {
        let normalized = settings::normalize_root(root);
        let text = normalized.to_string_lossy().into_owned();
        if !self.library_roots.iter().any(|existing| existing == &text) {
            self.library_roots.push(text);
        }
    }

    pub(super) fn resolve_track_path(&self, file_path: &str) -> Option<PathBuf> {
        let mut roots = settings::collect_roots(&self.settings_snapshot());
        if !roots.contains(&self.paths.downloads_dir) {
            roots.push(self.paths.downloads_dir.clone());
        }
        settings::resolve_track_path(file_path, &roots)
    }

    pub(super) fn current_track(&self) -> Option<&Track> {
        self.current_index.and_then(|i| self.tracks.get(i))
    }

    pub(super) fn sleeve_color(&self, idx: usize) -> Color {
        let len = self.palette.sleeve_palette.len();
        if len == 0 {
            return Color::from_rgb8(36, 56, 80);
        }
        let hex = &self.palette.sleeve_palette[idx % len];
        let (r, g, b) = parse_hex_rgb(hex).unwrap_or((36, 56, 80));
        Color::from_rgb8(r, g, b)
    }

    pub(super) fn sleeve_hex(&self, idx: usize) -> String {
        let len = self.palette.sleeve_palette.len();
        if len == 0 {
            return "#243850".to_string();
        }
        self.palette.sleeve_palette[idx % len].clone()
    }

    pub(super) fn ambient_color(&self) -> Color {
        let (r, g, b) = self.ambient_bg.current_rgb();
        Color::from_rgb8(r, g, b)
    }

    pub(super) fn refresh_search(&mut self) {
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

    pub(super) fn sync_library_cache(&mut self, all_library: &[Track]) {
        self.library_tracks_by_id = all_library
            .iter()
            .map(|t| (t.id.clone(), t.clone()))
            .collect();
        self.rebuild_group_counts();
        self.invalidate_stats_cache();
    }

    pub(super) fn rebuild_group_counts(&mut self) {
        let (artists, genres) = compute_group_counts(&self.tracks);
        self.cached_artist_counts = artists;
        self.cached_genre_counts = genres;
    }

    pub(super) fn invalidate_stats_cache(&mut self) {
        self.stats_revision = self.stats_revision.wrapping_add(1);
        if self.view == View::Stats {
            self.refresh_stats_cache_if_needed();
        }
    }

    pub(super) fn refresh_stats_cache_if_needed(&mut self) {
        if self.view != View::Stats {
            self.stats_cache = None;
            return;
        }
        let now_ms = now_epoch_ms();
        let utc_day = now_ms.div_euclid(86_400_000);
        let accent_hex = self.ambient_bg.target_hex();
        let is_fresh = self.stats_cache.as_ref().is_some_and(|c| {
            c.revision == self.stats_revision && c.utc_day == utc_day && c.accent_hex == accent_hex
        });
        if is_fresh {
            return;
        }
        let events = self.db.list_play_events(10_000).unwrap_or_default();
        self.stats_cache = Some(super::views_stats::build_stats_snapshot(
            self.stats_revision,
            now_ms,
            utc_day,
            &accent_hex,
            &events,
            &self.tracks,
            &self.library_tracks_by_id,
        ));
    }

    pub(super) fn playlist_track_count(&self, playlist_id: &str) -> usize {
        let Some(pl) = self.playlists.iter().find(|p| p.id == playlist_id) else {
            return 0;
        };
        pl.track_ids
            .iter()
            .filter(|id| self.library_tracks_by_id.contains_key(*id))
            .count()
    }

    pub(super) fn tracks_for_playlist(&self, playlist_id: &str) -> Vec<Track> {
        let Some(pl) = self.playlists.iter().find(|p| p.id == playlist_id) else {
            return Vec::new();
        };
        pl.track_ids
            .iter()
            .filter_map(|id| self.library_tracks_by_id.get(id).cloned())
            .collect()
    }

    pub(super) fn track_lyrics_status(&self, track_id: &str) -> TrackLyricsStatus {
        resolve_track_lyrics_status(
            track_id,
            &self.cached_lyrics_track_ids,
            &self.lyrics_fetching_track_ids,
            &self.failed_lyrics_track_ids,
        )
    }

    pub(super) fn refresh_cached_lyrics_ids(&mut self) {
        self.cached_lyrics_track_ids = self.db.list_cached_lyrics_track_ids().unwrap_or_default();
        for cached_id in &self.cached_lyrics_track_ids {
            self.failed_lyrics_track_ids.remove(cached_id);
        }
    }

    pub(super) fn push_import_log(&mut self, entry: String) {
        self.import_log.insert(0, entry);
        self.import_log.truncate(MAX_IMPORT_LOG_ENTRIES);
    }

    pub(super) fn cache_ambient_color(&mut self, track_id: String, hex: String) {
        if !self.ambient_color_cache.contains_key(&track_id) {
            while self.ambient_color_cache.len() >= MAX_AMBIENT_CACHE_ENTRIES {
                let Some(oldest) = self.ambient_color_order.pop_front() else {
                    self.ambient_color_cache.clear();
                    break;
                };
                self.ambient_color_cache.remove(&oldest);
            }
            self.ambient_color_order.push_back(track_id.clone());
        }
        self.ambient_color_cache.insert(track_id, hex);
    }

    pub(super) fn remove_cached_ambient_color(&mut self, track_id: &str) {
        if self.ambient_color_cache.remove(track_id).is_some() {
            self.ambient_color_order.retain(|id| id != track_id);
        }
    }

    pub(super) fn record_failed_lyrics(&mut self, track_id: String) {
        if !self.failed_lyrics_track_ids.contains(&track_id)
            && self.failed_lyrics_track_ids.len() >= MAX_FAILED_LYRICS_ENTRIES
        {
            self.failed_lyrics_track_ids.clear();
        }
        self.failed_lyrics_track_ids.insert(track_id);
    }

    pub(super) fn remap_index_after_move(&self, from: usize, to: usize) -> Option<usize> {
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
}

pub(super) fn compute_group_counts(tracks: &[Track]) -> (GroupCounts, GroupCounts) {
    let mut artists: BTreeMap<String, usize> = BTreeMap::new();
    let mut genres: BTreeMap<String, usize> = BTreeMap::new();
    for t in tracks {
        for artist in track_artists_list(t) {
            *artists.entry(artist).or_insert(0) += 1;
        }
        let genre = t.genre.as_deref().unwrap_or("Untagged").to_string();
        *genres.entry(genre).or_insert(0) += 1;
    }
    (artists.into_iter().collect(), genres.into_iter().collect())
}

pub(super) fn resolve_track_lyrics_status(
    track_id: &str,
    cached_ids: &HashSet<String>,
    fetching_ids: &HashSet<String>,
    failed_ids: &HashSet<String>,
) -> TrackLyricsStatus {
    if fetching_ids.contains(track_id) {
        TrackLyricsStatus::Fetching
    } else if cached_ids.contains(track_id) {
        TrackLyricsStatus::Cached
    } else if failed_ids.contains(track_id) {
        TrackLyricsStatus::Failed
    } else {
        TrackLyricsStatus::Missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_lyrics_status_resolves_missing_fetching_cached_and_failed_precedence() {
        let mut cached = HashSet::new();
        let mut fetching = HashSet::new();
        let mut failed = HashSet::new();

        assert_eq!(
            resolve_track_lyrics_status("t1", &cached, &fetching, &failed),
            TrackLyricsStatus::Missing
        );

        failed.insert("t1".to_string());
        assert_eq!(
            resolve_track_lyrics_status("t1", &cached, &fetching, &failed),
            TrackLyricsStatus::Failed
        );

        cached.insert("t1".to_string());
        assert_eq!(
            resolve_track_lyrics_status("t1", &cached, &fetching, &failed),
            TrackLyricsStatus::Cached
        );

        fetching.insert("t1".to_string());
        assert_eq!(
            resolve_track_lyrics_status("t1", &cached, &fetching, &failed),
            TrackLyricsStatus::Fetching
        );
    }

    #[test]
    fn load_all_tracks_pages_beyond_500_tracks() {
        let db = LibraryDb::open_in_memory().expect("open in-memory db");
        for idx in 0..525 {
            let track = Track {
                id: format!("t-{idx:04}"),
                title: format!("Song {idx:04}"),
                artist: "Artist".to_string(),
                artists: vec!["Artist".to_string()],
                album: None,
                genre: None,
                file_path: format!("song-{idx:04}.mp3"),
                duration_ms: 180_000,
                file_size_bytes: 0,
                modified_at_ms: 0,
                format: "mp3".to_string(),
                content_hash: None,
                added_at_ms: 0,
            };
            db.upsert_track(&track).expect("insert track");
        }
        let loaded = load_all_tracks(&db);
        assert_eq!(loaded.len(), 525);
    }
}
