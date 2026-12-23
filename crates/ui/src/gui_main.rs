//! Entry point for the `rustune-gui` native desktop application (Iced 0.14).
//!
//! Marked as a Windows GUI-subsystem binary so double-clicking
//! `rustune-gui.exe` launches only the app window without an accompanying
//! console window. (The CLI binary `rustune.exe` remains a console app.)

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use rustune_ui::gui::RustuneApp;
use rustune_ui::window_icon;

fn main() -> iced::Result {
    let uninstall_mode = std::env::args().any(|arg| arg == "--uninstall");
    let boot_fn = if uninstall_mode {
        RustuneApp::boot_uninstall
    } else {
        RustuneApp::boot
    };
    iced::application(boot_fn, RustuneApp::update, RustuneApp::view)
        .title(RustuneApp::title)
        .theme(RustuneApp::theme)
        .style(RustuneApp::app_style)
        .subscription(RustuneApp::subscription)
        .window(iced::window::Settings {
            decorations: false,
            transparent: true,
            resizable: true,
            size: iced::Size::new(1200.0, 760.0),
            min_size: Some(iced::Size::new(420.0, 320.0)),
            icon: window_icon::taskbar_icon(),
            ..Default::default()
        })
        .run()
}
