//! Dynamic synced and plain lyrics stage view.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{button, column, container, row, scrollable, text, Column, Space};
use iced::{Alignment, Color, Element, Length};

use crate::icons;
use crate::lyrics;
use crate::style;

use super::{Message, RustuneApp};

impl RustuneApp {
    pub(super) fn view_lyrics(&self) -> Element<'_, Message> {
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
}
