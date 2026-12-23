//! Update handlers for search, folder scanning, playlists, bulk tagging, and portability.

use std::path::{Path, PathBuf};

use iced::Task;
use rustune_audio::PlaybackCommand;
use rustune_core::normalizer::split_artists;
use rustune_core::{AppConfig, Playlist, PlaylistSource};
use rustune_library::{
    export_m3u8, export_musicbak, import_musicbak, match_m3u8_to_library, parse_m3u8,
    read_audio_metadata, scan_directory, write_audio_metadata, AudioMetadata, LibraryDb,
};

use crate::gui_helpers::now_epoch_ms;
use crate::net::is_symlink_or_reparse;
use crate::settings;

use super::state::load_all_tracks;
use super::{Message, RustuneApp, View};

impl RustuneApp {
    pub(super) fn handle_library_message(&mut self, message: Message) -> Task<Message> {
        match message {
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
                            self.tracks = load_all_tracks(&self.db);
                            self.sync_library_cache(&self.tracks.clone());
                            self.refresh_cached_lyrics_ids();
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
                self.tracks = load_all_tracks(&self.db);
                self.sync_library_cache(&self.tracks.clone());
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
                if is_symlink_or_reparse(&out_path) {
                    self.status_message = "Refusing to overwrite symlink file.".to_string();
                    return Task::none();
                }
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
                            self.tracks = load_all_tracks(&self.db);
                            self.playlists = self.db.list_playlists().unwrap_or_default();
                            self.sync_library_cache(&self.tracks.clone());
                            self.refresh_cached_lyrics_ids();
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
                        self.cached_lyrics_track_ids.remove(&track_id);
                        self.lyrics_fetching_track_ids.remove(&track_id);
                        self.failed_lyrics_track_ids.remove(&track_id);
                        self.remove_cached_ambient_color(&track_id);
                        self.selected_tag_track_ids.remove(&track_id);
                        self.library_tracks_by_id.remove(&track_id);
                        self.rebuild_group_counts();
                        self.invalidate_stats_cache();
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
                    self.rebuild_group_counts();
                    self.search_results = self.tracks.clone();
                    self.current_index = Some(0);
                    self.seek_secs = 0.0;
                    if self.play_track_file(&first_path, &first_title) {
                        self.active_started_at_ms = Some(now_epoch_ms());
                        self.status_message = format!("Playing {first_title} by {first_artist}");
                    }
                    return self.sync_ambient_color_for_current_track();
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
                    self.rebuild_group_counts();
                    self.search_results = self.tracks.clone();
                    self.current_index = Some(index);
                    self.seek_secs = 0.0;
                    if self.play_track_file(&path, &title) {
                        self.active_started_at_ms = Some(now_epoch_ms());
                        self.status_message = format!("Playing {title} by {artist}");
                    }
                    return self.sync_ambient_color_for_current_track();
                }
            }
            _ => {}
        }
        Task::none()
    }
}
