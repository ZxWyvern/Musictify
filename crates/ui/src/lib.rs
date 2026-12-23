//! `musictify-ui` — glassmorphism theme engine, WCAG AA contrast helpers,
//! and Performance Mode monitor backing the `musictify` MVP binary.

#[cfg(feature = "gui")]
pub mod gui;
pub mod theme;

pub use theme::{
    contrast_ratio, default_theme_config, needs_dark_scrim, parse_hex_rgb, relative_luminance,
    PerformanceMonitor, GLASS_BG, GLASS_BORDER, MIN_CONTRAST_RATIO, PERFORMANCE_FPS_THRESHOLD,
    PERFORMANCE_WINDOW_SECS,
};
