//! Update handlers for window chrome, navigation, settings, installer, performance mode, and recap export.

use std::path::PathBuf;

use iced::{window, Size, Task};

use crate::gui_helpers::{
    now_epoch_ms, record_frame_interval, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH,
};
use crate::hot_reload::{ReloadOutcome, DEFAULT_THEME_FILE};
use crate::installer::{self, InstallOptions, UninstallOptions};
use crate::recap;
use crate::updater;

use super::{Message, RustuneApp, View};

impl RustuneApp {
    pub(super) fn handle_window_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Navigate(view) => {
                self.view = view;
                if view == View::Search {
                    self.refresh_search();
                }
                self.refresh_stats_cache_if_needed();
            }
            Message::SetFilter(filter) => {
                self.filter = filter;
            }
            Message::DragWindow => {
                return window::oldest().and_then(window::drag);
            }
            Message::ResizeWindow(direction) => {
                return window::oldest().and_then(move |id| window::drag_resize(id, direction));
            }
            Message::WindowResized(size) => {
                if size.width.is_finite()
                    && size.height.is_finite()
                    && size.width > 0.0
                    && size.height > 0.0
                {
                    self.window_size = Size::new(
                        size.width.max(MIN_WINDOW_WIDTH),
                        size.height.max(MIN_WINDOW_HEIGHT),
                    );
                }
            }
            Message::WindowOpened(id) => {
                let enabled = !self.performance_mode;
                return window::run(id, move |win| {
                    crate::window_blur::set_window_glass_blur(win, enabled);
                })
                .map(|()| Message::NoOp);
            }
            Message::NoOp => {}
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
                let next = !self.performance_mode;
                self.perf_monitor.set_manual_override(next);
                self.performance_mode = next;
                self.status_message = if self.performance_mode {
                    "Performance Mode enabled manually (reduced blur).".to_string()
                } else {
                    "Frosted Acrylic glass enabled (manual override).".to_string()
                };
                return self.sync_window_glass_blur();
            }
            Message::ResetPerformanceAuto => {
                self.perf_monitor.reset();
                self.performance_mode = false;
                self.status_message =
                    "Performance Mode set to Auto (switches on below 45 FPS for 5s).".to_string();
                return self.sync_window_glass_blur();
            }
            Message::FrameTick(now) => {
                if let Some(prev) = self.last_frame_at.replace(now) {
                    let dt = now.saturating_duration_since(prev);
                    let ts_ms = now
                        .saturating_duration_since(self.app_started_at)
                        .as_millis() as u64;
                    if let Some(fps) = record_frame_interval(&mut self.perf_monitor, dt, ts_ms) {
                        self.last_fps = Some(fps);
                        let was_perf = self.performance_mode;
                        self.performance_mode = self.perf_monitor.is_performance_mode_enabled();
                        if !was_perf && self.performance_mode {
                            self.status_message =
                                "Performance Mode auto-enabled (FPS stayed below 45 for 5s)."
                                    .to_string();
                            return self.sync_window_glass_blur();
                        }
                    }
                }
            }
            Message::AmbientTick => {
                self.ambient_bg.step(0.18);
                if !self.ambient_bg.is_animating() {
                    self.last_frame_at = None;
                }
            }
            Message::ToggleReplayGain => {
                self.replay_gain_enabled = !self.replay_gain_enabled;
                let current_path = if self.replay_gain_enabled {
                    self.current_track()
                        .and_then(|t| self.resolve_track_path(&t.file_path))
                } else {
                    None
                };
                self.apply_replay_gain_for_path(current_path.as_deref());
                self.persist_settings();
                self.status_message = if self.replay_gain_enabled {
                    "ReplayGain loudness normalization enabled (saved).".to_string()
                } else {
                    "ReplayGain loudness normalization disabled (saved).".to_string()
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
            Message::ImportProgressTick => {
                if let Some(handle) = &self.import_progress {
                    self.import_items = handle.snapshot();
                }
            }
            Message::ExportRecapCard => {
                let events = self.db.list_play_events(10_000).unwrap_or_default();
                let now_ms = now_epoch_ms();
                let accent_hex = self.ambient_bg.current_hex();
                let data = recap::build_recap_data(&events, &self.tracks, now_ms, &accent_hex);
                let out_dir = recap::default_recap_export_dir(&self.paths.data_dir);
                match recap::export_recap_svg(&data, &out_dir, now_ms) {
                    Ok(path) => {
                        self.status_message = format!("Exported Recap Card to {}", path.display());
                        self.last_recap_export_path = Some(path);
                    }
                    Err(err) => {
                        self.status_message = err;
                    }
                }
            }
            _ => {}
        }
        Task::none()
    }
}
