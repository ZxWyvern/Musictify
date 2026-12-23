//! Entry point for the `rustune-gui` native desktop application (Iced 0.14).

use rustune_ui::gui::RustuneApp;

fn main() -> iced::Result {
    iced::application(RustuneApp::new, RustuneApp::update, RustuneApp::view)
        .title(RustuneApp::title)
        .theme(RustuneApp::theme)
        .subscription(RustuneApp::subscription)
        .window(iced::window::Settings {
            decorations: false,
            size: iced::Size::new(1200.0, 760.0),
            min_size: Some(iced::Size::new(860.0, 560.0)),
            ..Default::default()
        })
        .run()
}
