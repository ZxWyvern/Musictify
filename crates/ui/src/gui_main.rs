//! Entry point for the `rustune-gui` native desktop application (Iced 0.14).

use rustune_ui::gui::RustuneApp;

fn main() -> iced::Result {
    iced::application(RustuneApp::new, RustuneApp::update, RustuneApp::view)
        .title(RustuneApp::title)
        .theme(RustuneApp::theme)
        .window_size((1200.0, 760.0))
        .run()
}
