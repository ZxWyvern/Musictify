//! Settings view: ReplayGain normalization, Performance Mode, Offline Strict, and storage.

use iced::widget::{button, column, container, row, scrollable, text, Space};
use iced::{Alignment, Color, Element, Length};

use crate::style;

use super::{Message, RustuneApp};

impl RustuneApp {
    pub(super) fn view_settings(&self) -> Element<'_, Message> {
        let p = &self.palette;

        let replay_gain_label = if self.replay_gain_enabled {
            "On"
        } else {
            "Off"
        };
        let replay_gain_card = container(
            row![
                column![
                    text("ReplayGain Loudness Normalization")
                        .size(14)
                        .color(p.text_primary),
                    text("Normalizes track volume using ReplayGain metadata tags when supported by the audio engine.")
                        .size(12)
                        .color(p.text_secondary),
                ]
                .spacing(3)
                .width(Length::Fill),
                button(text(replay_gain_label).size(12))
                    .padding([8, 16])
                    .style(move |_, status| style::chip_button(p, self.replay_gain_enabled, status))
                    .on_press(Message::ToggleReplayGain),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        )
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        let perf_mode_status = match self.perf_monitor.manual_override() {
            Some(true) => "Manual: On",
            Some(false) => "Manual: Off",
            None if self.performance_mode => "Auto: On (< 45 FPS for 5s)",
            None => "Auto: Off",
        };
        let fps_readout = self
            .last_fps
            .map(|fps| format!("Last measured frame rate: {fps:.1} FPS"))
            .unwrap_or_else(|| "Frame rate monitoring active".to_string());

        let perf_card = container(
            column![
                row![
                    column![
                        text("Performance Mode (Reduce Blur)")
                            .size(14)
                            .color(p.text_primary),
                        text("Disables ambient gradients & translucency. Automatically engages if rolling FPS drops below 45 FPS for 5 seconds.")
                            .size(12)
                            .color(p.text_secondary),
                    ]
                    .spacing(3)
                    .width(Length::Fill),
                    button(
                        text(if self.performance_mode {
                            "Enabled"
                        } else {
                            "Disabled"
                        })
                        .size(12),
                    )
                    .padding([8, 16])
                    .style(move |_, status| style::chip_button(p, self.performance_mode, status))
                    .on_press(Message::TogglePerformanceMode),
                    button(text("Auto").size(12))
                        .padding([8, 14])
                        .style(move |_, status| style::create_pill_button(p, status))
                        .on_press(Message::ResetPerformanceAuto),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text(perf_mode_status).size(11).color(p.accent),
                    Space::new().width(Length::Fill),
                    text(fps_readout).size(11).color(p.text_tertiary),
                ]
                .align_y(Alignment::Center),
            ]
            .spacing(10),
        )
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        let offline_card = container(
            row![
                column![
                    text("Offline Strict Mode")
                        .size(14)
                        .color(p.text_primary),
                    text("Blocks all outbound network requests (update checks, lyrics fetch, YouTube downloads).")
                        .size(12)
                        .color(p.text_secondary),
                ]
                .spacing(3)
                .width(Length::Fill),
                button(
                    text(if self.offline_strict {
                        "Enabled"
                    } else {
                        "Disabled"
                    })
                    .size(12),
                )
                .padding([8, 16])
                .style(move |_, status| style::chip_button(p, self.offline_strict, status))
                .on_press(Message::ToggleOfflineStrict),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        )
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        let theme_card = container(
            row![
                column![
                    text("Live Theme Hot Reload").size(14).color(p.text_primary),
                    text(format!(
                        "Watches {} for live color and radius edits.",
                        self.paths.theme_path.display()
                    ))
                    .size(12)
                    .color(p.text_secondary),
                ]
                .spacing(3)
                .width(Length::Fill),
                button(
                    text(if self.hot_reload_enabled {
                        "Watching"
                    } else {
                        "Off"
                    })
                    .size(12),
                )
                .padding([8, 16])
                .style(move |_, status| style::chip_button(p, self.hot_reload_enabled, status))
                .on_press(Message::ToggleHotReload),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        )
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        let storage_card = container(
            column![
                text("Storage & Installation")
                    .size(14)
                    .color(p.text_primary),
                text(format!("User data: {}", self.paths.data_dir.display()))
                    .size(12)
                    .color(p.text_secondary),
                text(format!(
                    "Settings file: {}",
                    self.paths.settings_path.display()
                ))
                .size(12)
                .color(p.text_tertiary),
                row![
                    Space::new().width(Length::Fill),
                    button(text("Uninstall Rustune").size(12))
                        .padding([7, 14])
                        .style(move |_, status| style::create_pill_button(p, status))
                        .on_press(Message::OpenUninstallView),
                ],
            ]
            .spacing(6),
        )
        .padding([16, 18])
        .width(Length::Fill)
        .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.045)));

        scrollable(
            column![
                text("Settings").size(24).color(p.text_primary),
                replay_gain_card,
                perf_card,
                offline_card,
                theme_card,
                storage_card,
            ]
            .spacing(12),
        )
        .height(Length::Fill)
        .style(move |_, status| style::quiet_scrollable(p, status))
        .into()
    }
}
