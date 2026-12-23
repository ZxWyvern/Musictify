//! YouTube Import, yt-dlp sidecar management, YT Music sync, and persistent queue view.

use iced::widget::{
    button, column, container, progress_bar, row, rule, scrollable, text, text_input, Space,
};
use iced::{Alignment, Color, Element, Length};
use rustune_core::DownloadStatus;
use rustune_sync::EXPERIMENTAL_COOKIE_AUTH_WARNING;

use crate::gui_helpers::truncate_label;
use crate::import_progress::ImportItemState;
use crate::style;

use super::{Message, RustuneApp};

impl RustuneApp {
    pub(super) fn view_downloads(&self) -> Element<'_, Message> {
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
}
