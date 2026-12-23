//! Top global navigation, search pill, mode toggles, and frameless window controls.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{button, container, mouse_area, row, text, text_input, Space};
use iced::{Alignment, Color, Element, Length};

use crate::gui_helpers::ResponsiveLayout;
use crate::icons;
use crate::style;

use super::{Message, RustuneApp, View};

impl RustuneApp {
    pub(super) fn view_top_bar(&self, layout: &ResponsiveLayout) -> Element<'_, Message> {
        let p = &self.palette;
        let home_active = self.view == View::Home;

        let brand_btn = button(
            container(text("Rustune").size(15).color(p.text_primary))
                .width(Length::Fill)
                .align_x(Horizontal::Left)
                .align_y(Vertical::Center),
        )
        .width(Length::Fixed(76.0))
        .padding([4, 6])
        .style(move |_, status| style::icon_button(p, false, status))
        .on_press(Message::Navigate(View::Home));

        let home_btn = button(icons::home(
            20.0,
            if home_active {
                Color::WHITE
            } else {
                p.text_secondary
            },
            home_active,
        ))
        .width(Length::Fixed(42.0))
        .height(Length::Fixed(42.0))
        .style(move |_, status| style::circle_surface_button(p, home_active, status))
        .on_press(Message::Navigate(View::Home));

        let search_pill = container(
            row![
                container(icons::search(18.0, p.text_secondary))
                    .width(Length::Fixed(22.0))
                    .height(Length::Fixed(22.0))
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
                text_input("What do you want to play?", &self.search_query)
                    .on_input(Message::SearchQueryChanged)
                    .size(13)
                    .padding([8, 4])
                    .style(move |_, status| style::bare_search_input(p, status))
                    .width(Length::Fill),
                button(
                    container(icons::download(
                        18.0,
                        if self.view == View::Downloads {
                            p.accent
                        } else {
                            p.text_secondary
                        },
                    ))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
                )
                .width(Length::Fixed(30.0))
                .height(Length::Fixed(30.0))
                .padding(0)
                .style(move |_, status| {
                    style::icon_button(p, self.view == View::Downloads, status)
                })
                .on_press(Message::Navigate(View::Downloads)),
            ]
            .spacing(8)
            .padding([0, 12])
            .align_y(Alignment::Center)
            .height(Length::Fill),
        )
        .width(Length::Fixed(layout.search_bar_width))
        .height(Length::Fixed(42.0))
        .align_y(Vertical::Center)
        .style(move |_| style::search_bar_container(p));

        let mut left_anchor = row![].spacing(8).align_y(Alignment::Center);
        if layout.show_brand {
            left_anchor = left_anchor.push(brand_btn);
        }
        left_anchor = left_anchor.push(home_btn).push(search_pill);

        let offline_label = if self.offline_strict {
            "Offline strict"
        } else {
            "Online"
        };
        let offline_icon = icons::shield(
            14.0,
            if self.offline_strict {
                Color::BLACK
            } else {
                p.text_primary
            },
        );
        let offline_btn: Element<'_, Message> = if layout.show_offline_pill {
            button(
                container(
                    row![offline_icon, text(offline_label).size(12)]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center),
            )
            .width(Length::Fixed(114.0))
            .padding([7, 8])
            .style(move |_, status| {
                if self.offline_strict {
                    style::white_pill_button(status)
                } else {
                    style::create_pill_button(p, status)
                }
            })
            .on_press(Message::ToggleOfflineStrict)
            .into()
        } else {
            button(
                container(offline_icon)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fixed(32.0))
            .height(Length::Fixed(32.0))
            .padding(0)
            .style(move |_, status| {
                if self.offline_strict {
                    style::white_pill_button(status)
                } else {
                    style::create_pill_button(p, status)
                }
            })
            .on_press(Message::ToggleOfflineStrict)
            .into()
        };

        let stats_active = self.view == View::Stats;
        let stats_btn = button(icons::chart(
            18.0,
            if stats_active {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, stats_active, status))
        .on_press(Message::Navigate(View::Stats));

        let blur_btn = button(icons::layers(
            18.0,
            if self.performance_mode {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, self.performance_mode, status))
        .on_press(Message::TogglePerformanceMode);

        let hot_btn = button(icons::refresh(
            17.0,
            if self.hot_reload_enabled {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, self.hot_reload_enabled, status))
        .on_press(Message::ToggleHotReload);

        let tags_btn = button(icons::music(
            17.0,
            if self.view == View::TagEditor {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, self.view == View::TagEditor, status))
        .on_press(Message::Navigate(View::TagEditor));

        let settings_active = self.view == View::Settings;
        let settings_btn = button(icons::settings(
            17.0,
            if settings_active {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, settings_active, status))
        .on_press(Message::Navigate(View::Settings));

        let uninstall_btn = button(icons::trash(
            16.0,
            if self.show_uninstall_view {
                p.accent
            } else {
                p.text_secondary
            },
        ))
        .padding([8, 8])
        .style(move |_, status| style::icon_button(p, self.show_uninstall_view, status))
        .on_press(Message::OpenUninstallView);

        let win_controls = row![
            button(
                container(icons::minimize(18.0, p.text_secondary))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fixed(36.0))
            .height(Length::Fixed(34.0))
            .padding(0)
            .style(move |_, status| style::icon_button(p, false, status))
            .on_press(Message::MinimizeWindow),
            button(
                container(icons::maximize(15.0, p.text_secondary))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fixed(36.0))
            .height(Length::Fixed(34.0))
            .padding(0)
            .style(move |_, status| style::icon_button(p, false, status))
            .on_press(Message::ToggleMaximizeWindow),
            button(
                container(icons::close(17.0, p.text_primary))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fixed(36.0))
            .height(Length::Fixed(34.0))
            .padding(0)
            .style(|_, status| style::window_close_button(status))
            .on_press(Message::CloseWindow),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let mut right = row![offline_btn].spacing(4).align_y(Alignment::Center);
        if layout.show_primary_top_nav {
            right = right.push(stats_btn);
        }
        if layout.show_secondary_top_actions {
            right = right.push(tags_btn);
        }
        right = right.push(settings_btn);
        if layout.show_secondary_top_actions {
            right = right.push(blur_btn).push(hot_btn).push(uninstall_btn);
        }
        right = right.push(Space::new().width(4)).push(win_controls);

        let drag_space = mouse_area(container(
            Space::new().width(Length::Fill).height(Length::Fill),
        ))
        .on_press(Message::DragWindow);

        row![left_anchor, drag_space, right]
            .spacing(6)
            .padding([2, 6])
            .align_y(Alignment::Center)
            .height(Length::Fixed(46.0))
            .into()
    }
}
