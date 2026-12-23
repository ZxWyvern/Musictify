//! Bottom Now Playing transport bar with seek, volume, lyrics, and queue toggles.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{button, column, container, row, slider, text};
use iced::{Alignment, Color, Element, Length};
use rustune_audio::PlaybackState;
use rustune_core::RepeatMode;

use crate::gui_helpers::{format_duration_ms, monogram, truncate_label, ResponsiveLayout};
use crate::icons;
use crate::style;

use super::{Message, RustuneApp, View};

impl RustuneApp {
    pub(super) fn view_player_bar(
        &self,
        alpha: f32,
        layout: &ResponsiveLayout,
    ) -> Element<'_, Message> {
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

        let cover_box = container(text(mono).size(15).color(Color::WHITE))
            .width(Length::Fixed(48.0))
            .height(Length::Fixed(48.0))
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .style(move |_| style::cover_tile(sleeve_bg, 6.0));

        let left = if layout.show_player_track_text {
            row![cover_box, track_info]
                .spacing(12)
                .align_y(Alignment::Center)
                .width(Length::Fixed(layout.player_left_width))
        } else {
            row![cover_box]
                .align_y(Alignment::Center)
                .width(Length::Fixed(layout.player_left_width))
        };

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

        let seek_secs = if self.seek_secs.is_finite() {
            self.seek_secs.clamp(0.0, max_secs)
        } else {
            0.0
        };
        let seek_row = row![
            text(format_duration_ms((seek_secs * 1000.0) as u64))
                .size(11)
                .color(p.text_tertiary)
                .width(Length::Fixed(34.0))
                .align_x(Horizontal::Right),
            slider(0.0..=max_secs, seek_secs, Message::SeekChanged)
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

        let mut right_row = row![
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
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .width(Length::Fixed(layout.player_right_width));

        if layout.show_player_volume_slider {
            let safe_vol = if self.volume.is_finite() {
                self.volume.clamp(0.0, 1.0)
            } else {
                0.75
            };
            right_row = right_row.push(
                slider(0.0..=1.0, safe_vol, Message::VolumeChanged)
                    .step(0.01_f32)
                    .style(move |_, status| style::spotify_slider(p, status))
                    .width(Length::Fixed(96.0)),
            );
        }

        let bar_spacing = if layout.show_player_volume_slider {
            14
        } else {
            8
        };

        container(
            row![left, center, right_row]
                .spacing(bar_spacing)
                .padding([6, 12])
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(68.0))
        .style(move |_| style::player_bar_panel(p, alpha))
        .into()
    }
}
