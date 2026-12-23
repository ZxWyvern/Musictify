//! Entry point for the `musictify-gui` native desktop application (Iced 0.14).

use musictify_ui::gui::MusictifyApp;

fn main() -> iced::Result {
    iced::application(MusictifyApp::new, MusictifyApp::update, MusictifyApp::view)
        .title(MusictifyApp::title)
        .theme(MusictifyApp::theme)
        .window_size((1200.0, 760.0))
        .run()
}
