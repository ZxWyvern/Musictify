//! Install wizard, uninstaller, and app-update modal/banner views.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{button, column, container, row, text, text_input, Space};
use iced::{Alignment, Color, Element, Length};

use crate::style;
use crate::updater::AppUpdateInfo;

use super::{Message, RustuneApp};

impl RustuneApp {
    pub(super) fn view_install_wizard(&self, alpha: f32) -> Element<'_, Message> {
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

    pub(super) fn view_uninstall(&self, alpha: f32) -> Element<'_, Message> {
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

    pub(super) fn view_update_banner<'a>(
        &'a self,
        update: &'a AppUpdateInfo,
    ) -> Element<'a, Message> {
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
        .style(|_, status| style::white_pill_button(status));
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
}
