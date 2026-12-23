//! Playlists management and Bulk Tag Editor / Portability views.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    button, column, container, row, rule, scrollable, text, text_input, Column, Space,
};
use iced::{Alignment, Color, Element, Length, Padding};

use crate::gui_helpers::{format_duration_ms, monogram};
use crate::icons;
use crate::style;

use super::sidebars::{delete_control, lyrics_download_button, lyrics_status_badge};
use super::{Message, RustuneApp};

impl RustuneApp {
    pub(super) fn view_playlists(&self) -> Element<'_, Message> {
        let p = &self.palette;

        if let Some(selected_id) = self.selected_playlist_id.as_deref() {
            if let Some(pl) = self.playlists.iter().find(|item| item.id == selected_id) {
                let pl_tracks = self.tracks_for_playlist(&pl.id);
                let count = if pl_tracks.len() == 1 {
                    "1 track".to_string()
                } else {
                    format!("{} tracks", pl_tracks.len())
                };
                let pid_play = pl.id.clone();
                let pid_add = pl.id.clone();
                let pid_rows = pl.id.clone();
                let tint = self.sleeve_color(1);

                let header = row![
                    container(text(monogram(&pl.name)).size(28).color(Color::WHITE))
                        .width(Length::Fixed(84.0))
                        .height(Length::Fixed(84.0))
                        .align_x(Horizontal::Center)
                        .align_y(Vertical::Center)
                        .style(move |_| style::cover_tile(tint, 10.0)),
                    column![
                        text("Playlist").size(11).color(p.text_secondary),
                        text(pl.name.clone()).size(26).color(p.text_primary),
                        text(count).size(12).color(p.text_secondary),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                    button(
                        row![icons::play(14.0, Color::BLACK), text("Play").size(12)]
                            .spacing(6)
                            .align_y(Alignment::Center),
                    )
                    .padding([9, 18])
                    .style(|_, status| style::white_pill_button(status))
                    .on_press(Message::PlayPlaylist(pid_play)),
                    button(text("Add current").size(12))
                        .padding([9, 14])
                        .style(move |_, status| style::create_pill_button(p, status))
                        .on_press(Message::AddCurrentToPlaylist(pid_add)),
                ]
                .spacing(16)
                .align_y(Alignment::Center);

                let rename_bar = row![
                    text_input("Playlist name", &self.rename_input)
                        .on_input(Message::RenameInputChanged)
                        .on_submit(Message::RenamePlaylist(pl.id.clone()))
                        .padding([8, 12])
                        .size(12)
                        .style(move |_, status| style::text_field(p, status))
                        .width(Length::Fill),
                    button(text("Rename").size(12))
                        .padding([8, 16])
                        .style(move |_, status| style::create_pill_button(p, status))
                        .on_press(Message::RenamePlaylist(pl.id.clone())),
                    delete_control(
                        p,
                        format!("pl:{}", pl.id),
                        self.pending_delete.as_deref(),
                        Message::DeletePlaylist(pl.id.clone()),
                        "Delete playlist",
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let tracks_view: Element<'_, Message> = if pl_tracks.is_empty() {
                    container(
                        column![
                            text("This playlist is empty.")
                                .size(14)
                                .color(p.text_primary),
                            text("Play a track from Home or Search, then click Add current.")
                                .size(12)
                                .color(p.text_secondary),
                        ]
                        .spacing(4),
                    )
                    .padding(20)
                    .width(Length::Fill)
                    .style(move |_| {
                        style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04))
                    })
                    .into()
                } else {
                    let list = pl_tracks.into_iter().enumerate().fold(
                        Column::new().spacing(2),
                        |col, (idx, track)| {
                            let is_active = self
                                .current_track()
                                .map(|c| c.id == track.id)
                                .unwrap_or(false);
                            let row_tint = self.sleeve_color(idx);
                            let fmt = if track.format.is_empty() {
                                "FILE".to_string()
                            } else {
                                track.format.to_ascii_uppercase()
                            };
                            let album_label = track.album.unwrap_or_else(|| "Single".to_string());
                            let mono = monogram(&track.title);
                            let remove_pl = pid_rows.clone();
                            let remove_track = track.id.clone();
                            let lyrics_status = self.track_lyrics_status(&track.id);
                            let dl_lyrics_btn = lyrics_download_button(p, &track.id, lyrics_status);
                            col.push(
                                row![
                                    button(
                                        row![
                                            text(format!("{}", idx + 1))
                                                .size(12)
                                                .color(p.text_tertiary)
                                                .width(Length::Fixed(24.0))
                                                .align_x(Horizontal::Right),
                                            container(text(mono).size(12).color(Color::WHITE))
                                                .width(Length::Fixed(38.0))
                                                .height(Length::Fixed(38.0))
                                                .align_x(Horizontal::Center)
                                                .align_y(Vertical::Center)
                                                .style(move |_| style::cover_tile(row_tint, 6.0)),
                                            column![
                                                text(track.title).size(13).color(if is_active {
                                                    p.accent
                                                } else {
                                                    p.text_primary
                                                }),
                                                text(track.artist).size(11).color(p.text_secondary),
                                            ]
                                            .spacing(2)
                                            .width(Length::FillPortion(5)),
                                            text(album_label)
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
                                        .align_y(Alignment::Center),
                                    )
                                    .width(Length::Fill)
                                    .padding([6, 10])
                                    .style(move |_, status| style::row_button(p, is_active, status))
                                    .on_press(
                                        Message::PlayTrackFromPlaylist(pid_rows.clone(), idx)
                                    ),
                                    dl_lyrics_btn,
                                    button(
                                        container(icons::close(14.0, p.text_secondary))
                                            .width(Length::Fill)
                                            .height(Length::Fill)
                                            .align_x(Horizontal::Center)
                                            .align_y(Vertical::Center),
                                    )
                                    .width(Length::Fixed(30.0))
                                    .height(Length::Fixed(30.0))
                                    .padding(0)
                                    .style(move |_, status| style::icon_button(p, false, status))
                                    .on_press(Message::RemoveFromPlaylist(remove_pl, remove_track)),
                                ]
                                .spacing(6)
                                .align_y(Alignment::Center),
                            )
                        },
                    );
                    scrollable(container(list).padding(Padding {
                        right: 16.0,
                        ..Default::default()
                    }))
                    .height(Length::Fill)
                    .style(move |_, status| style::quiet_scrollable(p, status))
                    .into()
                };

                return column![
                    button(text("Back to playlists").size(12).color(p.text_secondary))
                        .padding([4, 8])
                        .style(move |_, status| style::icon_button(p, false, status))
                        .on_press(Message::ClosePlaylist),
                    header,
                    rename_bar,
                    rule::horizontal(1).style(move |_| style::hairline_rule(p)),
                    tracks_view,
                ]
                .spacing(14)
                .into();
            }
        }

        let create_bar = row![
            text_input("New playlist name", &self.playlist_name_input)
                .on_input(Message::PlaylistNameChanged)
                .padding([9, 12])
                .size(13)
                .style(move |_, status| style::text_field(p, status))
                .width(Length::Fill),
            button(text("Create").size(12))
                .padding([9, 18])
                .style(move |_, status| style::accent_button(p, status))
                .on_press(Message::CreatePlaylist),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let list: Element<'_, Message> = if self.playlists.is_empty() {
            container(
                column![
                    text("No playlists yet.").size(14).color(p.text_primary),
                    text("Create one above to group tracks without moving files on disk.")
                        .size(12)
                        .color(p.text_secondary),
                ]
                .spacing(4),
            )
            .padding(20)
            .width(Length::Fill)
            .style(move |_| style::callout_surface(p, Color::from_rgba(1.0, 1.0, 1.0, 0.04)))
            .into()
        } else {
            let col =
                self.playlists
                    .iter()
                    .enumerate()
                    .fold(Column::new().spacing(2), |c, (i, pl)| {
                        let pid_open = pl.id.clone();
                        let pid_play = pl.id.clone();
                        let pid_add = pl.id.clone();
                        let tint = self.sleeve_color(i + 1);
                        let real_count = self.tracks_for_playlist(&pl.id).len();
                        let count = if real_count == 1 {
                            "1 track".to_string()
                        } else {
                            format!("{real_count} tracks")
                        };
                        c.push(
                            row![
                                button(
                                    row![
                                        container(
                                            text(monogram(&pl.name)).size(13).color(Color::WHITE),
                                        )
                                        .width(Length::Fixed(42.0))
                                        .height(Length::Fixed(42.0))
                                        .align_x(Horizontal::Center)
                                        .align_y(Vertical::Center)
                                        .style(move |_| style::cover_tile(tint, 6.0)),
                                        column![
                                            text(pl.name.clone()).size(14).color(p.text_primary),
                                            text(count).size(11).color(p.text_secondary),
                                        ]
                                        .spacing(2),
                                    ]
                                    .spacing(12)
                                    .align_y(Alignment::Center),
                                )
                                .width(Length::Fill)
                                .padding([6, 8])
                                .style(move |_, status| style::row_button(p, false, status))
                                .on_press(Message::OpenPlaylist(pid_open)),
                                button(
                                    row![icons::play(12.0, Color::BLACK), text("Play").size(12)]
                                        .spacing(5)
                                        .align_y(Alignment::Center),
                                )
                                .padding([6, 14])
                                .style(|_, status| style::white_pill_button(status))
                                .on_press(Message::PlayPlaylist(pid_play)),
                                button(text("Add current").size(12))
                                    .padding([6, 14])
                                    .style(move |_, status| style::create_pill_button(p, status))
                                    .on_press(Message::AddCurrentToPlaylist(pid_add)),
                                delete_control(
                                    p,
                                    format!("pl:{}", pl.id),
                                    self.pending_delete.as_deref(),
                                    Message::DeletePlaylist(pl.id.clone()),
                                    "Delete",
                                ),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        )
                    });
            scrollable(container(col).padding(Padding {
                right: 16.0,
                ..Default::default()
            }))
            .height(Length::Fill)
            .style(move |_, status| style::quiet_scrollable(p, status))
            .into()
        };

        column![
            text("Playlists").size(24).color(p.text_primary),
            create_bar,
            list,
        ]
        .spacing(14)
        .into()
    }

    pub(super) fn view_tag_editor(&self) -> Element<'_, Message> {
        let p = &self.palette;
        let selected_count = self.selected_tag_track_ids.len();

        let tag_controls = column![
            row![
                text("Bulk Tag Editor").size(22).color(p.text_primary),
                Space::new().width(Length::Fill),
                text(format!("{selected_count} selected"))
                    .size(12)
                    .color(p.text_secondary),
                button(text("Select All").size(11))
                    .padding([6, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::SelectAllTagTracks),
                button(text("Clear").size(11).color(p.text_secondary))
                    .padding([6, 12])
                    .style(move |_, status| style::icon_button(p, false, status))
                    .on_press(Message::ClearTagTrackSelection),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                text_input("Artist (splits collaborations)", &self.bulk_artist_input)
                    .on_input(Message::BulkArtistChanged)
                    .padding([8, 12])
                    .size(12)
                    .style(move |_, status| style::text_field(p, status))
                    .width(Length::Fill),
                text_input("Album", &self.bulk_album_input)
                    .on_input(Message::BulkAlbumChanged)
                    .padding([8, 12])
                    .size(12)
                    .style(move |_, status| style::text_field(p, status))
                    .width(Length::Fill),
                text_input("Genre", &self.bulk_genre_input)
                    .on_input(Message::BulkGenreChanged)
                    .padding([8, 12])
                    .size(12)
                    .style(move |_, status| style::text_field(p, status))
                    .width(Length::Fill),
                button(text("Apply Tags").size(12))
                    .padding([8, 16])
                    .style(move |_, status| style::accent_button(p, status))
                    .on_press(Message::ApplyBulkTags),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        let mut track_list = Column::new().spacing(4);
        for track in self.tracks.iter().take(150) {
            let is_selected = self.selected_tag_track_ids.contains(&track.id);
            let check = if is_selected { "[x]" } else { "[ ]" };
            let genre_label = track.genre.as_deref().unwrap_or("-");
            track_list = track_list.push(
                button(
                    row![
                        text(check).size(12).color(if is_selected {
                            p.accent
                        } else {
                            p.text_tertiary
                        }),
                        text(&track.title)
                            .size(12)
                            .color(p.text_primary)
                            .width(Length::FillPortion(2)),
                        text(&track.artist)
                            .size(12)
                            .color(p.text_secondary)
                            .width(Length::FillPortion(2)),
                        text(genre_label)
                            .size(11)
                            .color(p.text_tertiary)
                            .width(Length::FillPortion(1)),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(move |_, status| style::row_button(p, is_selected, status))
                .on_press(Message::ToggleTagSelectTrack(track.id.clone())),
            );
        }

        let portability = column![
            text("Portable Playlists (.m3u8) & Backups (.musicbak)")
                .size(15)
                .color(p.text_primary),
            row![
                text_input("Path to .m3u8 playlist file...", &self.m3u8_path_input)
                    .on_input(Message::M3u8PathChanged)
                    .padding([8, 12])
                    .size(12)
                    .style(move |_, status| style::text_field(p, status))
                    .width(Length::Fill),
                button(text("Export M3U8").size(11))
                    .padding([8, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::ExportSelectedPlaylistM3u8),
                button(text("Import M3U8").size(11))
                    .padding([8, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::ImportM3u8IntoPlaylist),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                text_input(
                    "Path to .musicbak backup bundle...",
                    &self.backup_path_input
                )
                .on_input(Message::BackupPathChanged)
                .padding([8, 12])
                .size(12)
                .style(move |_, status| style::text_field(p, status))
                .width(Length::Fill),
                button(text("Export Backup").size(11))
                    .padding([8, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::ExportMusicbakBackup),
                button(text("Restore Backup").size(11))
                    .padding([8, 12])
                    .style(move |_, status| style::create_pill_button(p, status))
                    .on_press(Message::RestoreMusicbakBackup),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(8);

        column![
            tag_controls,
            scrollable(track_list)
                .height(Length::Fill)
                .style(move |_, status| style::quiet_scrollable(p, status)),
            rule::horizontal(1).style(move |_| style::hairline_rule(p)),
            portability,
        ]
        .spacing(12)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}
