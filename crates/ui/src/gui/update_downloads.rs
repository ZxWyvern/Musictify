//! Update handlers for YouTube downloader, persistent queue, manual import, and YT Music sync.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use iced::Task;
use rustune_core::{DownloadItem, DownloadStatus, Playlist, PlaylistSource};
use rustune_downloader::{sanitize_filename, validate_youtube_url};
use rustune_library::scan_directory;
use rustune_platform::SystemKeyringStore;
use rustune_sync::{YtMusicSync, SESSION_COOKIES_KEY};

use crate::gui_helpers::now_epoch_ms;
use crate::import_progress::ImportProgressHandle;
use crate::importer;
use crate::settings;

use super::state::load_all_tracks;
use super::{Message, RustuneApp};

struct EphemeralCookieFile {
    path: PathBuf,
}

impl EphemeralCookieFile {
    fn create(private_dir: &Path, cookies: &str) -> Result<Self, String> {
        std::fs::create_dir_all(private_dir)
            .map_err(|e| format!("Failed to prepare private cookie directory: {e}"))?;
        let pid = std::process::id();
        let ts = now_epoch_ms();
        for attempt in 0..16u32 {
            let candidate = private_dir.join(format!(".rustune-ytm-{pid}-{ts}-{attempt}.tmp"));
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&candidate) {
                Ok(mut file) => {
                    if let Err(err) = file
                        .write_all(cookies.as_bytes())
                        .and_then(|()| file.flush())
                    {
                        let _ = std::fs::remove_file(&candidate);
                        return Err(format!("Failed to stage session cookie: {err}"));
                    }
                    return Ok(Self { path: candidate });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(format!("Failed to stage session cookie: {err}")),
            }
        }
        Err("Failed to allocate unique temporary cookie file.".to_string())
    }
}

impl Drop for EphemeralCookieFile {
    fn drop(&mut self) {
        if let Ok(meta) = std::fs::symlink_metadata(&self.path) {
            if meta.is_file() {
                let len = meta.len().min(1024 * 1024) as usize;
                if let Ok(mut file) = OpenOptions::new().write(true).open(&self.path) {
                    let zeros = vec![0u8; len];
                    let _ = file.write_all(&zeros);
                    let _ = file.flush();
                }
            }
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

impl RustuneApp {
    pub(super) fn handle_downloads_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::AcceptConsent => {
                self.consent_accepted = true;
                self.status_message = "Personal archiving notice accepted.".to_string();
                self.persist_settings();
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
                        self.push_import_log(msg.clone());
                        self.url_validation_status = Some((true, msg.clone()));
                        self.status_message = msg;
                    }
                    Err(err) => {
                        self.push_import_log(err.clone());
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
                        self.tracks = load_all_tracks(&self.db);
                        self.sync_library_cache(&self.tracks.clone());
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
                                let scanned = load_all_tracks(&self.db);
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
                                self.tracks = load_all_tracks(&self.db);
                                self.sync_library_cache(&self.tracks.clone());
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
                        self.push_import_log(line.clone());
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
                        self.push_import_log(err.clone());
                        self.url_validation_status = Some((false, err.clone()));
                        self.status_message = err;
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
                if self.is_importing
                    || self.is_updating_yt_dlp
                    || self.offline_strict
                    || !self.consent_accepted
                {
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
                let data_dir = self.paths.data_dir.clone();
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
                            let cookie_guard = EphemeralCookieFile::create(&data_dir, &cookies)?;
                            importer::run_import_with_cookies(
                                binary,
                                raw_url,
                                out_dir,
                                pl_name,
                                Some(&cookie_guard.path),
                                progress,
                            )
                        })
                        .await
                        .unwrap_or_else(|e| Err(format!("Sync task failed: {e}")))
                    },
                    Message::ImportFinished,
                );
            }
            _ => {}
        }
        Task::none()
    }
}
