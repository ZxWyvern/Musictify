//! Left "Your Library" sidebar, right "Queue" panel, and shared list row widgets.

use std::collections::BTreeMap;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{button, column, container, mouse_area, row, scrollable, text, Column, Space};
use iced::{mouse, Alignment, Color, Element, Length, Padding};
use rustune_core::Track;

use crate::gui_helpers::{monogram, track_artists_list};
use crate::hot_reload::Palette;
use crate::icons;
use crate::style;

use super::{LibraryFilter, Message, RustuneApp, TrackLyricsStatus, View};

impl RustuneApp {
    pub(super) fn view_library_sidebar(&self, alpha: f32, width: f32) -> Element<'_, Message> {
        let p = &self.palette;

        let header = row![
            icons::library(20.0, p.text_secondary),
            text("Your Library").size(15).color(p.text_primary),
            Space::new().width(Length::Fill),
            button(
                row![
                    icons::plus(14.0, p.text_primary),
                    text("Create").size(12).color(p.text_primary),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(move |_, status| style::create_pill_button(p, status))
            .on_press(Message::Navigate(View::Playlists)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let chip = |label: &'static str, target: LibraryFilter| {
            let active = self.filter == target;
            button(text(label).size(12))
                .padding([5, 11])
                .style(move |_, status| style::chip_button(p, active, status))
                .on_press(Message::SetFilter(target))
        };

        let chips = row![
            chip("Playlists", LibraryFilter::Playlists),
            chip("Artists", LibraryFilter::Artists),
            chip("Genres", LibraryFilter::Genres),
        ]
        .spacing(6);

        let mut list = Column::new().spacing(2);

        if self.filter == LibraryFilter::All || self.filter == LibraryFilter::Playlists {
            let count = self.tracks.len();
            let sub = if count == 1 {
                "Library, 1 song".to_string()
            } else {
                format!("Library, {count} songs")
            };
            list = list.push(sidebar_item(
                p,
                SidebarItem {
                    title: "All Tracks".to_string(),
                    subtitle: sub,
                    tint: Color::from_rgb8(69, 44, 179),
                    radius: 6.0,
                    art: icons::music(18.0, Color::WHITE).into(),
                    active: self.view == View::Home,
                    on_press: Message::Navigate(View::Home),
                },
            ));
        }

        if self.filter == LibraryFilter::All || self.filter == LibraryFilter::Playlists {
            for (i, pl) in self.playlists.iter().enumerate() {
                let real_count = self.tracks_for_playlist(&pl.id).len();
                let sub = if real_count == 1 {
                    "Playlist, 1 track".to_string()
                } else {
                    format!("Playlist, {real_count} tracks")
                };
                list = list.push(sidebar_item(
                    p,
                    SidebarItem {
                        title: pl.name.clone(),
                        subtitle: sub,
                        tint: self.sleeve_color(i + 1),
                        radius: 6.0,
                        art: text(monogram(&pl.name)).size(13).color(Color::WHITE).into(),
                        active: self.view == View::Playlists
                            && self.selected_playlist_id.as_deref() == Some(pl.id.as_str()),
                        on_press: Message::OpenPlaylist(pl.id.clone()),
                    },
                ));
            }
        }

        if self.filter == LibraryFilter::All || self.filter == LibraryFilter::Artists {
            let mut artists: BTreeMap<String, usize> = BTreeMap::new();
            for t in &self.tracks {
                for artist in track_artists_list(t) {
                    *artists.entry(artist).or_insert(0) += 1;
                }
            }
            for (i, (name, count)) in artists.into_iter().enumerate() {
                let sub = if count == 1 {
                    "Artist, 1 song".to_string()
                } else {
                    format!("Artist, {count} songs")
                };
                let art = text(monogram(&name)).size(13).color(Color::WHITE).into();
                let active = self
                    .selected_group
                    .as_ref()
                    .is_some_and(|(by_a, g)| *by_a && g == &name);
                list = list.push(sidebar_item(
                    p,
                    SidebarItem {
                        title: name.clone(),
                        subtitle: sub,
                        tint: self.sleeve_color(i + 2),
                        radius: style::RADIUS_PILL,
                        art,
                        active,
                        on_press: Message::SelectGroup(Some((true, name))),
                    },
                ));
            }
        }

        if self.filter == LibraryFilter::Genres {
            let mut genres: BTreeMap<String, usize> = BTreeMap::new();
            for t in &self.tracks {
                let key = t.genre.clone().unwrap_or_else(|| "Untagged".to_string());
                *genres.entry(key).or_insert(0) += 1;
            }
            for (i, (name, count)) in genres.into_iter().enumerate() {
                let sub = if count == 1 {
                    "Genre, 1 song".to_string()
                } else {
                    format!("Genre, {count} songs")
                };
                let active = self
                    .selected_group
                    .as_ref()
                    .is_some_and(|(by_a, g)| !*by_a && g == &name);
                list = list.push(sidebar_item(
                    p,
                    SidebarItem {
                        title: name.clone(),
                        subtitle: sub,
                        tint: self.sleeve_color(i),
                        radius: 6.0,
                        art: icons::folder(18.0, p.text_secondary).into(),
                        active,
                        on_press: Message::SelectGroup(Some((false, name))),
                    },
                ));
            }
        }

        container(
            column![
                header,
                chips,
                scrollable(container(list).padding(Padding {
                    right: 12.0,
                    ..Default::default()
                }),)
                .height(Length::Fill)
                .style(move |_, status| style::quiet_scrollable(p, status)),
            ]
            .spacing(12)
            .padding([14, 12]),
        )
        .width(Length::Fixed(width))
        .height(Length::Fill)
        .style(move |_| style::side_panel(p, alpha))
        .into()
    }

    pub(super) fn view_queue(&self, alpha: f32, width: Length) -> Element<'_, Message> {
        let p = &self.palette;
        let header = row![
            text("Queue").size(15).color(p.text_primary),
            Space::new().width(Length::Fill),
            button(icons::close(16.0, p.text_secondary))
                .padding(6)
                .style(move |_, status| style::icon_button(p, false, status))
                .on_press(Message::ToggleQueue),
        ]
        .align_y(Alignment::Center);

        let body: Element<'_, Message> = if self.tracks.is_empty() {
            container(
                column![
                    icons::queue(34.0, p.text_primary),
                    text("Add to your queue").size(16).color(p.text_primary),
                    text("Scan a local folder to populate your queue.")
                        .size(12)
                        .color(p.text_secondary),
                    Space::new().height(8),
                    button(text("Find something to play").size(12))
                        .padding([10, 18])
                        .style(|_, status| style::white_pill_button(status))
                        .on_press(Message::Navigate(View::Home)),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .into()
        } else {
            let mut list = Column::new().spacing(4);
            if let Some(idx) = self.current_index {
                if let Some(t) = self.tracks.get(idx) {
                    list = list.push(text("Now playing").size(13).color(p.text_primary));
                    list = list.push(queue_row(p, idx, t, self.sleeve_color(idx), true));
                    list = list.push(Space::new().height(8));
                }
            }
            list = list.push(text("Next up").size(13).color(p.text_primary));
            for (idx, t) in self.tracks.iter().enumerate() {
                if self.current_index == Some(idx) {
                    continue;
                }
                let is_dragging = self.dragging_queue_idx == Some(idx);
                let is_drop_target = self.dragging_queue_idx.is_some()
                    && self.dragging_queue_idx != Some(idx)
                    && self.drag_hover_queue_idx == Some(idx);
                list = list.push(queue_next_row(
                    p,
                    idx,
                    t,
                    self.sleeve_color(idx),
                    is_dragging,
                    is_drop_target,
                ));
            }
            scrollable(container(list).padding(Padding {
                right: 12.0,
                ..Default::default()
            }))
            .height(Length::Fill)
            .style(move |_, status| style::quiet_scrollable(p, status))
            .into()
        };

        container(column![header, body].spacing(12).padding([14, 12]))
            .width(width)
            .height(Length::Fill)
            .style(move |_| style::side_panel(p, alpha))
            .into()
    }
}

struct SidebarItem<'a> {
    title: String,
    subtitle: String,
    tint: Color,
    radius: f32,
    art: Element<'a, Message>,
    active: bool,
    on_press: Message,
}

fn sidebar_item<'a>(p: &'a Palette, item: SidebarItem<'a>) -> Element<'a, Message> {
    let SidebarItem {
        title,
        subtitle,
        tint,
        radius,
        art,
        active,
        on_press,
    } = item;
    button(
        row![
            container(art)
                .width(Length::Fixed(42.0))
                .height(Length::Fixed(42.0))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .style(move |_| style::cover_tile(tint, radius)),
            column![
                text(title)
                    .size(13)
                    .color(if active { p.accent } else { p.text_primary }),
                text(subtitle).size(11).color(p.text_secondary),
            ]
            .spacing(2),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6, 6])
    .style(move |_, status| style::row_button(p, active, status))
    .on_press(on_press)
    .into()
}

/// Two-step destructive control: a trash icon first, then an explicit
/// confirm button (plus a cancel icon) so nothing is deleted by one stray click.
pub(super) fn delete_control<'a>(
    p: &'a Palette,
    key: String,
    pending: Option<&str>,
    on_confirm: Message,
    confirm_label: &'static str,
) -> Element<'a, Message> {
    if pending == Some(key.as_str()) {
        row![
            button(text(confirm_label).size(12))
                .padding([6, 14])
                .style(|_, status| style::danger_button(status))
                .on_press(on_confirm),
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
            .on_press(Message::CancelDelete),
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .into()
    } else {
        button(
            container(icons::trash(15.0, p.text_secondary))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center),
        )
        .width(Length::Fixed(30.0))
        .height(Length::Fixed(30.0))
        .padding(0)
        .style(move |_, status| style::icon_button(p, false, status))
        .on_press(Message::RequestDelete(key))
        .into()
    }
}

pub(super) fn lyrics_status_badge<'a>(
    p: &'a Palette,
    status: TrackLyricsStatus,
) -> Element<'a, Message> {
    let (label, fg, bg) = match status {
        TrackLyricsStatus::Cached => (
            "Lyrics",
            style::STATUS_OK,
            Color::from_rgba(48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0, 0.14),
        ),
        TrackLyricsStatus::Missing => (
            "No lyrics",
            p.text_tertiary,
            Color::from_rgba(1.0, 1.0, 1.0, 0.07),
        ),
        TrackLyricsStatus::Fetching => (
            "Fetching...",
            p.accent,
            Color::from_rgba(30.0 / 255.0, 215.0 / 255.0, 96.0 / 255.0, 0.16),
        ),
        TrackLyricsStatus::Failed => (
            "Failed to fetch",
            style::STATUS_ERR,
            Color::from_rgba(1.0, 105.0 / 255.0, 97.0 / 255.0, 0.16),
        ),
    };

    container(text(label).size(10).color(fg))
        .padding([2, 7])
        .style(move |_| iced::widget::container::Style {
            background: Some(iced::Background::Color(bg)),
            border: iced::Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: p.radius_tag.into(),
            },
            text_color: Some(fg),
            ..Default::default()
        })
        .into()
}

pub(super) fn lyrics_download_button<'a>(
    p: &'a Palette,
    track_id: &str,
    status: TrackLyricsStatus,
) -> Element<'a, Message> {
    let icon_color = match status {
        TrackLyricsStatus::Cached => style::STATUS_OK,
        TrackLyricsStatus::Missing => p.text_secondary,
        TrackLyricsStatus::Fetching => p.accent,
        TrackLyricsStatus::Failed => style::STATUS_ERR,
    };
    let icon: Element<'a, Message> = match status {
        TrackLyricsStatus::Fetching => icons::refresh(14.0, icon_color).into(),
        TrackLyricsStatus::Cached | TrackLyricsStatus::Missing | TrackLyricsStatus::Failed => {
            icons::download(14.0, icon_color).into()
        }
    };
    let mut btn = button(
        container(icon)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center),
    )
    .width(Length::Fixed(30.0))
    .height(Length::Fixed(30.0))
    .padding(0)
    .style(move |_, btn_status| {
        style::icon_button(p, status == TrackLyricsStatus::Fetching, btn_status)
    });

    if status != TrackLyricsStatus::Fetching {
        btn = btn.on_press(Message::FetchTrackLyrics(track_id.to_string()));
    }
    btn.into()
}

fn queue_row<'a>(
    p: &'a Palette,
    idx: usize,
    track: &'a Track,
    tint: Color,
    active: bool,
) -> Element<'a, Message> {
    button(
        row![
            container(text(monogram(&track.title)).size(12).color(Color::WHITE))
                .width(Length::Fixed(40.0))
                .height(Length::Fixed(40.0))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .style(move |_| style::cover_tile(tint, 5.0)),
            column![
                text(&track.title)
                    .size(13)
                    .color(if active { p.accent } else { p.text_primary }),
                text(&track.artist).size(11).color(p.text_secondary),
            ]
            .spacing(2),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6, 6])
    .style(move |_, status| style::row_button(p, active, status))
    .on_press(Message::PlayTrack(idx))
    .into()
}

fn queue_next_row<'a>(
    p: &'a Palette,
    idx: usize,
    track: &'a Track,
    tint: Color,
    is_dragging: bool,
    is_drop_target: bool,
) -> Element<'a, Message> {
    let grip_handle = mouse_area(
        container(icons::grip(
            15.0,
            if is_dragging {
                p.accent
            } else {
                p.text_tertiary
            },
        ))
        .width(Length::Fixed(20.0))
        .height(Length::Fixed(36.0))
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center),
    )
    .on_press(Message::QueueDragStart(idx))
    .interaction(if is_dragging {
        mouse::Interaction::Grabbing
    } else {
        mouse::Interaction::Grab
    });

    let play_area = button(
        row![
            container(text(monogram(&track.title)).size(11).color(Color::WHITE))
                .width(Length::Fixed(36.0))
                .height(Length::Fixed(36.0))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .style(move |_| style::cover_tile(tint, 6.0)),
            column![
                text(&track.title).size(12).color(if is_dragging {
                    p.accent
                } else {
                    p.text_primary
                }),
                text(&track.artist).size(11).color(p.text_secondary),
            ]
            .spacing(1),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([4, 4])
    .style(move |_, status| style::row_button(p, is_dragging, status))
    .on_press(Message::PlayTrack(idx));

    let remove_btn = button(
        container(icons::close(14.0, p.text_secondary))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center),
    )
    .width(Length::Fixed(26.0))
    .height(Length::Fixed(26.0))
    .padding(0)
    .style(move |_, status| style::icon_button(p, false, status))
    .on_press(Message::QueueRemove(idx));

    let content_row = container(
        row![grip_handle, play_area, remove_btn]
            .spacing(2)
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .style(move |_| {
        if is_dragging {
            container::Style {
                background: Some(iced::Background::Color(Color::from_rgba(
                    1.0, 1.0, 1.0, 0.08,
                ))),
                border: iced::Border {
                    radius: p.radius_control.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        } else {
            container::Style::default()
        }
    });

    let drop_line: Element<'a, Message> = if is_drop_target {
        container(Space::new().width(Length::Fill).height(Length::Fixed(2.0)))
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(p.accent)),
                border: iced::Border {
                    radius: style::RADIUS_PILL.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
    } else {
        Space::new().height(Length::Fixed(0.0)).into()
    };

    mouse_area(column![drop_line, content_row].spacing(2))
        .on_enter(Message::QueueDragEnter(idx))
        .on_release(Message::QueueDrop)
        .into()
}
