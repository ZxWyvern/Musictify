//! Main stage router and Home, Search, Artist, and Genre library views.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    button, column, container, row, rule, scrollable, text, text_input, Column, Row, Space,
};
use iced::{Alignment, Color, Element, Length, Padding};
use rustune_audio::PlaybackState;
use rustune_core::Track;

use crate::gui_helpers::{format_duration_ms, monogram, track_artists_list, truncate_label};
use crate::icons;
use crate::style;

use super::sidebars::{delete_control, lyrics_download_button, lyrics_status_badge};
use super::{LibraryFilter, Message, RustuneApp, View};

impl RustuneApp {
    pub(super) fn view_stage(&self, ambient: Color) -> Element<'_, Message> {
        let p = &self.palette;
        let body: Element<'_, Message> = match self.view {
            View::Home => self.view_home(),
            View::Search => self.view_search(),
            View::Playlists => self.view_playlists(),
            View::Stats => self.view_stats(),
            View::Downloads => self.view_downloads(),
            View::Artists => self.view_grouped(true),
            View::Formats => self.view_grouped(false),
            View::Lyrics => self.view_lyrics(),
            View::TagEditor => self.view_tag_editor(),
            View::Settings => self.view_settings(),
        };

        let status = text(&self.status_message).size(11).color(p.text_tertiary);

        container(
            column![
                container(body).height(Length::Fill).width(Length::Fill),
                status,
            ]
            .spacing(8)
            .padding(Padding {
                top: 16.0,
                right: 20.0,
                bottom: 8.0,
                left: 20.0,
            }),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| style::stage_panel(p, ambient, self.performance_mode))
        .into()
    }

    pub(super) fn view_home(&self) -> Element<'_, Message> {
        let p = &self.palette;

        let chip = |label: &'static str, target: LibraryFilter| {
            let active = self.filter == target;
            button(text(label).size(12))
                .padding([6, 13])
                .style(move |_, status| style::chip_button(p, active, status))
                .on_press(Message::SetFilter(target))
        };

        let filter_row = row![
            chip("All", LibraryFilter::All),
            chip("Playlists", LibraryFilter::Playlists),
            chip("Artists", LibraryFilter::Artists),
            chip("Genres", LibraryFilter::Genres),
        ]
        .spacing(8);

        let mut quick_col = Column::new().spacing(8);
        let quick_tracks: Vec<(usize, &Track)> = self.tracks.iter().enumerate().take(6).collect();
        for pair in quick_tracks.chunks(2) {
            let mut r = Row::new().spacing(8);
            for (idx, t) in pair {
                let tint = self.sleeve_color(*idx);
                let tile = button(
                    row![
                        container(text(monogram(&t.title)).size(14).color(Color::WHITE))
                            .width(Length::Fixed(48.0))
                            .height(Length::Fixed(48.0))
                            .align_x(Horizontal::Center)
                            .align_y(Vertical::Center)
                            .style(move |_| style::cover_tile(tint, 4.0)),
                        text(&t.title).size(13).color(p.text_primary),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(0)
                .style(move |_, status| style::quick_tile_button(p, status))
                .on_press(Message::PlayTrack(*idx));
                r = r.push(tile);
            }
            if pair.len() == 1 {
                r = r.push(Space::new().width(Length::Fill));
            }
            quick_col = quick_col.push(r);
        }

        let featured: Element<'_, Message> = if let Some(track) = self.current_track() {
            let feat_idx = self.current_index.unwrap_or(0);
            let tint = self.sleeve_color(feat_idx);
            let is_playing = self.player.state() == PlaybackState::Playing;
            let album = track.album.as_deref().unwrap_or("Single");

            let play_circle = button(if is_playing {
                icons::pause(18.0, Color::BLACK)
            } else {
                icons::play(18.0, Color::BLACK)
            })
            .width(Length::Fixed(40.0))
            .height(Length::Fixed(40.0))
            .style(|_, status| style::white_pill_button(status))
            .on_press(Message::TogglePlayPause);

            let add_btn = button(icons::plus_circle(24.0, p.text_secondary))
                .padding(4)
                .style(move |_, status| style::icon_button(p, false, status))
                .on_press(Message::Navigate(View::Playlists));

            column![
                row![
                    container(text(monogram(&track.artist)).size(12).color(Color::WHITE))
                        .width(Length::Fixed(28.0))
                        .height(Length::Fixed(28.0))
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .style(move |_| style::cover_tile(tint, style::RADIUS_PILL)),
                    column![
                        text("Now in focus").size(11).color(p.text_secondary),
                        text(&track.artist).size(15).color(p.text_primary),
                    ]
                    .spacing(1),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    container(text(monogram(&track.title)).size(38).color(Color::WHITE))
                        .width(Length::Fixed(132.0))
                        .height(Length::Fixed(132.0))
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .style(move |_| style::cover_tile(tint, 8.0)),
                    column![
                        text(format!("{album}, {}", track.artist))
                            .size(12)
                            .color(p.text_secondary),
                        text(&track.title).size(26).color(p.text_primary),
                        Space::new().height(8),
                        row![play_circle, add_btn]
                            .spacing(10)
                            .align_y(Alignment::Center),
                    ]
                    .spacing(4),
                ]
                .spacing(18)
                .align_y(Alignment::Center),
            ]
            .spacing(10)
            .into()
        } else {
            container(
                column![
                    text("Your library is empty.")
                        .size(16)
                        .color(p.text_primary),
                    text("Scan a local music folder below to start playing.")
                        .size(13)
                        .color(p.text_secondary),
                ]
                .spacing(4),
            )
            .padding(20)
            .width(Length::Fill)
            .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04)))
            .into()
        };

        let mut shelf_row = Row::new().spacing(12);
        let shelf_count = self.tracks.len().min(5);
        for (idx, t) in self.tracks.iter().enumerate().take(shelf_count) {
            let tint = self.sleeve_color(idx);
            let card = button(
                column![
                    container(text(monogram(&t.title)).size(24).color(Color::WHITE))
                        .width(Length::Fill)
                        .height(Length::Fixed(108.0))
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .style(move |_| style::cover_tile(tint, 10.0)),
                    text(truncate_label(&t.title, 18))
                        .size(12)
                        .color(p.text_primary),
                    text(truncate_label(&t.artist, 20))
                        .size(11)
                        .color(p.text_secondary),
                ]
                .spacing(6)
                .width(Length::Fill),
            )
            .width(Length::Fill)
            .padding(10)
            .style(move |_, status| style::shelf_card_button(p, status))
            .on_press(Message::PlayTrack(idx));
            shelf_row = shelf_row.push(card);
        }
        for _ in shelf_count..5 {
            shelf_row = shelf_row.push(Space::new().width(Length::Fill));
        }

        let scan_bar = row![
            icons::folder(16.0, p.text_secondary),
            text_input("Add a local folder path to scan", &self.scan_root)
                .on_input(Message::ScanRootChanged)
                .padding([8, 12])
                .size(12)
                .style(move |_, status| style::text_field(p, status))
                .width(Length::Fill),
            button(text("Scan").size(12))
                .padding([8, 16])
                .style(move |_, status| style::create_pill_button(p, status))
                .on_press(Message::RunScan),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let body: Element<'_, Message> = match self.filter {
            LibraryFilter::Playlists => {
                return column![filter_row, self.view_playlists()]
                    .spacing(14)
                    .into()
            }
            LibraryFilter::Artists => {
                return column![filter_row, self.view_grouped(true)]
                    .spacing(14)
                    .into()
            }
            LibraryFilter::Genres => {
                return column![filter_row, self.view_grouped(false)]
                    .spacing(14)
                    .into()
            }
            LibraryFilter::All => column![
                quick_col,
                featured,
                row![
                    text("Recents").size(18).color(p.text_primary),
                    Space::new().width(Length::Fill),
                    button(text("Shuffle all").size(12).color(p.text_secondary))
                        .padding([4, 8])
                        .style(move |_, status| style::icon_button(p, false, status))
                        .on_press(Message::SmartShuffle),
                ]
                .align_y(Alignment::Center),
                shelf_row,
                rule::horizontal(1).style(move |_| style::hairline_rule(p)),
                scan_bar,
            ]
            .spacing(16)
            .into(),
        };

        let content = column![filter_row, body].spacing(16);

        scrollable(container(content).padding(Padding {
            right: 16.0,
            ..Default::default()
        }))
        .height(Length::Fill)
        .style(move |_, status| style::quiet_scrollable(p, status))
        .into()
    }

    pub(super) fn view_search(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let body: Element<'_, Message> = if self.search_results.is_empty() {
            container(
                column![
                    text(format!("No tracks match \"{}\".", self.search_query.trim()))
                        .size(15)
                        .color(p.text_primary),
                    text("Try another title, artist, or album.")
                        .size(12)
                        .color(p.text_secondary),
                ]
                .spacing(4),
            )
            .padding(24)
            .width(Length::Fill)
            .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04)))
            .into()
        } else {
            let total_matches = self.search_results.len();
            let mut list = self.search_results.iter().take(150).enumerate().fold(
                Column::new().spacing(2),
                |col, (display_idx, track)| {
                    let target_idx = self.tracks.iter().position(|t| t.id == track.id);
                    let active = target_idx.is_some_and(|idx| self.current_index == Some(idx));
                    let tint = self.sleeve_color(target_idx.unwrap_or(display_idx));
                    let on_play = match target_idx {
                        Some(idx) => Message::PlayTrack(idx),
                        None => Message::PlayLibraryTrack(track.id.clone()),
                    };
                    let lyrics_status = self.track_lyrics_status(&track.id);
                    let dl_lyrics_btn = lyrics_download_button(p, &track.id, lyrics_status);
                    let fmt = if track.format.is_empty() {
                        "FILE".to_string()
                    } else {
                        track.format.to_ascii_uppercase()
                    };
                    let inner = row![
                        container(text(monogram(&track.title)).size(12).color(Color::WHITE))
                            .width(Length::Fixed(40.0))
                            .height(Length::Fixed(40.0))
                            .align_x(Horizontal::Center)
                            .align_y(Vertical::Center)
                            .style(move |_| style::cover_tile(tint, 4.0)),
                        column![
                            text(&track.title).size(13).color(if active {
                                p.accent
                            } else {
                                p.text_primary
                            }),
                            text(&track.artist).size(11).color(p.text_secondary),
                        ]
                        .spacing(2)
                        .width(Length::FillPortion(5)),
                        text(track.album.as_deref().unwrap_or("Single"))
                            .size(12)
                            .color(p.text_secondary)
                            .width(Length::FillPortion(3)),
                        lyrics_status_badge(p, lyrics_status),
                        container(text(fmt).size(10).color(p.text_secondary))
                            .padding([2, 6])
                            .style(move |_| style::format_tag(p)),
                        text(format_duration_ms(track.duration_ms))
                            .size(12)
                            .color(p.text_secondary)
                            .width(Length::Fixed(46.0))
                            .align_x(Horizontal::Right),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center);

                    col.push(
                        row![
                            button(inner)
                                .width(Length::Fill)
                                .padding([6, 10])
                                .style(move |_, status| style::row_button(p, active, status))
                                .on_press(on_play),
                            dl_lyrics_btn,
                            delete_control(
                                p,
                                format!("tr:{}", track.id),
                                self.pending_delete.as_deref(),
                                Message::DeleteTrack(track.id.clone()),
                                "Delete",
                            ),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                },
            );
            if total_matches > 150 {
                list = list.push(
                    text(format!(
                        "Showing first 150 of {total_matches} tracks — type a query to narrow results."
                    ))
                    .size(11)
                    .color(p.text_tertiary),
                );
            }
            scrollable(container(list).padding(Padding {
                right: 16.0,
                ..Default::default()
            }))
            .height(Length::Fill)
            .style(move |_, status| style::quiet_scrollable(p, status))
            .into()
        };

        column![text("Search").size(24).color(p.text_primary), body]
            .spacing(14)
            .into()
    }

    pub(super) fn view_grouped(&self, by_artist: bool) -> Element<'_, Message> {
        let p = &self.palette;
        if let Some((group_is_artist, group_name)) = &self.selected_group {
            if *group_is_artist == by_artist {
                let matching: Vec<(usize, &Track)> = self
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        if by_artist {
                            track_artists_list(t)
                                .iter()
                                .any(|a| a.eq_ignore_ascii_case(group_name))
                        } else {
                            t.genre.as_deref().unwrap_or("Untagged") == group_name
                        }
                    })
                    .collect();

                let mut header = row![
                    button(text("<- Back").size(12).color(p.text_secondary))
                        .padding([6, 12])
                        .style(move |_, status| style::create_pill_button(p, status))
                        .on_press(Message::SelectGroup(None)),
                    text(group_name).size(24).color(p.text_primary),
                    Space::new().width(Length::Fill),
                ]
                .spacing(12)
                .align_y(Alignment::Center);

                if let Some((first_idx, _)) = matching.first() {
                    header = header.push(
                        button(text("Play").size(12))
                            .padding([7, 16])
                            .style(move |_, status| style::accent_button(p, status))
                            .on_press(Message::PlayTrack(*first_idx)),
                    );
                }

                let mut list = Column::new().spacing(4);
                for (idx, t) in matching {
                    let active = self.current_index == Some(idx);
                    let lyrics_status = self.track_lyrics_status(&t.id);
                    let dl_lyrics_btn = lyrics_download_button(p, &t.id, lyrics_status);
                    let row_ui = row![
                        button(
                            row![
                                text(&t.title)
                                    .size(13)
                                    .color(if active { p.accent } else { p.text_primary })
                                    .width(Length::FillPortion(2)),
                                text(&t.artist)
                                    .size(12)
                                    .color(p.text_secondary)
                                    .width(Length::FillPortion(2)),
                                lyrics_status_badge(p, lyrics_status),
                                text(format_duration_ms(t.duration_ms))
                                    .size(11)
                                    .color(p.text_tertiary),
                            ]
                            .spacing(10)
                            .align_y(Alignment::Center),
                        )
                        .padding([8, 12])
                        .width(Length::Fill)
                        .style(move |_, status| style::row_button(p, active, status))
                        .on_press(Message::PlayTrack(idx)),
                        dl_lyrics_btn,
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center);
                    list = list.push(row_ui);
                }

                return column![
                    header,
                    scrollable(container(list).padding(Padding {
                        right: 16.0,
                        ..Default::default()
                    }),)
                    .height(Length::Fill)
                    .style(move |_, status| style::quiet_scrollable(p, status)),
                ]
                .spacing(14)
                .into();
            }
        }

        let heading = if by_artist { "Artists" } else { "Genres" };
        let radius = if by_artist { style::RADIUS_PILL } else { 8.0 };

        let mut grid = Column::new().spacing(12);
        let items: &[(String, usize)] = if by_artist {
            &self.cached_artist_counts
        } else {
            &self.cached_genre_counts
        };
        for chunk in items.chunks(4) {
            let mut r = Row::new().spacing(12);
            for (offset, (name, count)) in chunk.iter().enumerate() {
                let tint = self.sleeve_color(offset + 2);
                let count_str = if *count == 1 {
                    "1 song".to_string()
                } else {
                    format!("{count} songs")
                };
                let card_btn = button(
                    column![
                        container(text(monogram(name)).size(24).color(Color::WHITE))
                            .width(Length::Fixed(104.0))
                            .height(Length::Fixed(104.0))
                            .align_x(Horizontal::Center)
                            .align_y(Vertical::Center)
                            .style(move |_| style::cover_tile(tint, radius)),
                        text(name.clone()).size(13).color(p.text_primary),
                        text(count_str).size(11).color(p.text_secondary),
                    ]
                    .spacing(6),
                )
                .padding(10)
                .width(Length::Fill)
                .style(move |_, status| style::row_button(p, false, status))
                .on_press(Message::SelectGroup(Some((by_artist, name.clone()))));
                r = r.push(card_btn);
            }
            for _ in chunk.len()..4 {
                r = r.push(Space::new().width(Length::Fill));
            }
            grid = grid.push(r);
        }

        column![
            text(heading).size(24).color(p.text_primary),
            scrollable(grid)
                .height(Length::Fill)
                .style(move |_, status| style::quiet_scrollable(p, status)),
        ]
        .spacing(14)
        .into()
    }
}
