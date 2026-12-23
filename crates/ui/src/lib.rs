//! `rustune-ui` — glassmorphism theme engine, WCAG AA contrast helpers,
//! and Performance Mode monitor backing the `rustune` MVP binary.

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
pub mod lyrics;
#[cfg(feature = "gui")]
pub mod paths;
#[cfg(feature = "gui")]
pub mod settings;
#[cfg(feature = "gui")]
pub mod style;
pub mod theme;
pub mod updater;
#[cfg(feature = "gui")]
pub mod window_icon;

pub use theme::{
    contrast_ratio, default_theme_config, needs_dark_scrim, parse_hex_rgb, relative_luminance,
    PerformanceMonitor, GLASS_BG, GLASS_BORDER, MIN_CONTRAST_RATIO, PERFORMANCE_FPS_THRESHOLD,
    PERFORMANCE_WINDOW_SECS,
};
