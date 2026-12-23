//! Native Iced 0.14 desktop GUI shell for Rustune.
//!
//! Four-region layout matching the Spotify desktop reference:
//! - Top global bar (brand, Home button, pill search bar, quick toggles)
//! - Left "Your Library" panel with filter chips and cover tiles
//! - Center main stage with ambient backdrop, quick-pick tiles,
//!   featured track card, and horizontal shelf
//! - Right "Queue" panel (toggleable)
//! - Flush bottom player bar with icon transport and slim seek/volume bars

pub mod message;
mod modals;
mod player_bar;
mod sidebars;
pub mod state;
mod top_bar;
mod update_downloads;
mod update_library;
mod update_playback;
mod update_window;
mod views_downloads;
mod views_library;
mod views_lyrics;
mod views_playlists;
mod views_settings;
mod views_stats;
mod workers;

use std::time::Duration;

use iced::widget::{column, container, Row};
use iced::{event, keyboard, mouse, window, Element, Length, Padding, Subscription, Task, Theme};
use rustune_audio::PlaybackState;

pub use message::{LibraryFilter, Message, View};
pub use state::RustuneApp;

use crate::style;

impl Default for RustuneApp {
    fn default() -> Self {
        Self::new()
    }
}

impl RustuneApp {
    /// Boots the GUI and triggers a background update check when Online.
    pub fn boot() -> (Self, Task<Message>) {
        let mut app = Self::new();
        let ambient_task = app.sync_ambient_color_for_current_track();
        if !app.offline_strict {
            app.update_check_in_flight = true;
            let update_task = app.spawn_update_check_task();
            return (app, Task::batch([update_task, ambient_task]));
        }
        (app, ambient_task)
    }

    /// Boots directly into the Uninstaller view (used by `--uninstall`).
    pub fn boot_uninstall() -> (Self, Task<Message>) {
        let mut app = Self::new();
        app.show_install_wizard = false;
        app.show_uninstall_view = true;
        (app, Task::none())
    }

    /// Returns the window title reflecting the currently selected track.
    pub fn title(&self) -> String {
        match self.current_track() {
            Some(t) => format!("Rustune: {} by {}", t.title, t.artist),
            None => "Rustune".to_string(),
        }
    }

    /// Returns the application theme.
    pub fn theme(&self) -> Theme {
        Theme::Dark
    }

    /// Polls live playback progress, frame cadence, ambient transitions, and optional hot reload.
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
        if !self.performance_mode && self.ambient_bg.is_animating() {
            subs.push(iced::time::every(Duration::from_millis(50)).map(|_| Message::AmbientTick));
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
        subs.push(window::frames().map(Message::FrameTick));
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

    /// Processes an incoming [`Message`] and dispatches to the owning domain handler.
    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Navigate(_)
            | Message::SetFilter(_)
            | Message::DragWindow
            | Message::MinimizeWindow
            | Message::ToggleMaximizeWindow
            | Message::CloseWindow
            | Message::ToggleOfflineStrict
            | Message::CheckForAppUpdate
            | Message::AppUpdateChecked(_)
            | Message::StartSelfUpdate
            | Message::SelfUpdateFinished(_)
            | Message::OpenUpdateReleaseUrl(_)
            | Message::DismissUpdateBanner
            | Message::InstallDirChanged(_)
            | Message::ToggleDesktopShortcut
            | Message::ToggleStartMenuShortcut
            | Message::RunUserInstall
            | Message::SkipInstallWizard
            | Message::OpenUninstallView
            | Message::CancelUninstall
            | Message::ToggleUninstallRemoveData
            | Message::RunUninstall
            | Message::TogglePerformanceMode
            | Message::ResetPerformanceAuto
            | Message::FrameTick(_)
            | Message::AmbientTick
            | Message::ToggleReplayGain
            | Message::ToggleHotReload
            | Message::HotReloadTick
            | Message::ImportProgressTick
            | Message::ExportRecapCard => self.handle_window_message(message),

            Message::PlaybackTick
            | Message::ToggleQueue
            | Message::ToggleLyricsView
            | Message::RefreshLyrics
            | Message::LyricsFetched(_, _)
            | Message::AmbientColorExtracted(_, _)
            | Message::QueueDragStart(_)
            | Message::QueueDragEnter(_)
            | Message::QueueDrop
            | Message::QueueRemove(_)
            | Message::ToggleMute
            | Message::PlayTrack(_)
            | Message::TogglePlayPause
            | Message::NextTrack
            | Message::PreviousTrack
            | Message::CycleRepeat
            | Message::SmartShuffle
            | Message::SeekChanged(_)
            | Message::VolumeChanged(_) => self.handle_playback_message(message),

            Message::SearchQueryChanged(_)
            | Message::ScanRootChanged(_)
            | Message::RunScan
            | Message::PlaylistNameChanged(_)
            | Message::CreatePlaylist
            | Message::OpenPlaylist(_)
            | Message::ClosePlaylist
            | Message::PlayPlaylist(_)
            | Message::PlayTrackFromPlaylist(_, _)
            | Message::RequestDelete(_)
            | Message::CancelDelete
            | Message::RenameInputChanged(_)
            | Message::RenamePlaylist(_)
            | Message::DeletePlaylist(_)
            | Message::RemoveFromPlaylist(_, _)
            | Message::DeleteTrack(_)
            | Message::AddCurrentToPlaylist(_)
            | Message::SelectGroup(_)
            | Message::ToggleTagSelectTrack(_)
            | Message::SelectAllTagTracks
            | Message::ClearTagTrackSelection
            | Message::BulkArtistChanged(_)
            | Message::BulkAlbumChanged(_)
            | Message::BulkGenreChanged(_)
            | Message::ApplyBulkTags
            | Message::M3u8PathChanged(_)
            | Message::ExportSelectedPlaylistM3u8
            | Message::ImportM3u8IntoPlaylist
            | Message::BackupPathChanged(_)
            | Message::ExportMusicbakBackup
            | Message::RestoreMusicbakBackup => self.handle_library_message(message),

            Message::AcceptConsent
            | Message::UrlInputChanged(_)
            | Message::ValidateUrl
            | Message::ImportPlaylistNameChanged(_)
            | Message::ImportDirChanged(_)
            | Message::RefreshYtDlp
            | Message::InstallOrUpdateYtDlp
            | Message::SidecarFinished(_)
            | Message::StartImport
            | Message::ImportFinished(_)
            | Message::ToggleDownloadQueuePause
            | Message::RetryDownloadItem(_)
            | Message::ClearCompletedDownloads
            | Message::ManualImportPathChanged(_)
            | Message::RunManualFileImport
            | Message::CookieInputChanged(_)
            | Message::SaveYtMusicCookies
            | Message::ClearYtMusicCookies
            | Message::SyncYtMusicWithSession => self.handle_downloads_message(message),
        }
    }

    /// Renders the root four-region Spotify-inspired desktop shell.
    pub fn view(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let alpha = if self.performance_mode {
            1.0
        } else {
            p.glass_alpha
        };
        let ambient = self.ambient_color();
        let scrim_alpha = self.ambient_bg.scrim_alpha();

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
            .style(move |_| style::ambient_backdrop(p, ambient, scrim_alpha, self.performance_mode))
            .into()
    }
}
