//! `rustune-ui` — glassmorphism theme engine, WCAG AA contrast helpers,
//! and Performance Mode monitor backing the `rustune` MVP binary.

pub mod charts;
#[cfg(feature = "gui")]
pub mod gui;
#[cfg(feature = "gui")]
pub mod gui_helpers;
#[cfg(feature = "gui")]
pub mod hot_reload;
#[cfg(feature = "gui")]
pub mod icons;
#[cfg(feature = "gui")]
pub mod import_progress;
#[cfg(feature = "gui")]
pub mod importer;
pub mod installer;
pub mod lyrics;
mod net;
pub mod paths;
pub mod recap;
pub mod settings;
#[cfg(feature = "gui")]
pub mod style;
pub mod theme;
pub mod updater;
#[cfg(feature = "gui")]
pub mod window_blur;
#[cfg(feature = "gui")]
pub mod window_icon;

#[cfg(feature = "gui")]
pub use theme::extract_dominant_color_encoded;
pub use theme::{
    contrast_ratio, default_theme_config, extract_dominant_color_rgba, needs_dark_scrim,
    parse_hex_rgb, relative_luminance, wcag_scrim_alpha, AmbientBackground, PerformanceMonitor,
    GLASS_BG, GLASS_BORDER, MIN_CONTRAST_RATIO, PERFORMANCE_FPS_THRESHOLD, PERFORMANCE_WINDOW_SECS,
};
