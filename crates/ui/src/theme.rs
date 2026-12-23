//! Glassmorphism design tokens, WCAG AA contrast utilities, and automatic
//! Performance Mode monitoring (PRD §5.2 & §5.3).

use std::collections::VecDeque;

use musictify_core::model::UiThemeConfig;

/// Default translucent glass panel background color.
pub const GLASS_BG: &str = "rgba(18, 18, 24, 0.65)";

/// Default translucent glass panel border color.
pub const GLASS_BORDER: &str = "rgba(255, 255, 255, 0.10)";

/// Minimum WCAG AA contrast ratio for normal text.
pub const MIN_CONTRAST_RATIO: f64 = 4.5;

/// Rolling FPS threshold below which Performance Mode auto-enables.
pub const PERFORMANCE_FPS_THRESHOLD: f32 = 45.0;

/// Window duration (in seconds) used to evaluate rolling FPS.
pub const PERFORMANCE_WINDOW_SECS: u64 = 5;

/// White text hex used for default dark glass UI legibility checks.
pub const DEFAULT_TEXT_HEX: &str = "#FFFFFF";

/// Returns the default theme config aligned with the glassmorphism tokens.
pub fn default_theme_config() -> UiThemeConfig {
    UiThemeConfig {
        glass_bg: GLASS_BG.to_string(),
        glass_border: GLASS_BORDER.to_string(),
        performance_mode_fps_threshold: PERFORMANCE_FPS_THRESHOLD,
        performance_mode_window_secs: PERFORMANCE_WINDOW_SECS,
        performance_mode_enabled: false,
    }
}

/// Parses a `#RRGGBB`, `RRGGBB`, `#RGB`, or `RGB` hex string into `(r, g, b)`.
pub fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let stripped = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    match stripped.len() {
        3 => {
            let mut chars = stripped.chars();
            let r = u8::from_str_radix(&chars.next()?.to_string().repeat(2), 16).ok()?;
            let g = u8::from_str_radix(&chars.next()?.to_string().repeat(2), 16).ok()?;
            let b = u8::from_str_radix(&chars.next()?.to_string().repeat(2), 16).ok()?;
            Some((r, g, b))
        }
        6 => {
            let r = u8::from_str_radix(&stripped[0..2], 16).ok()?;
            let g = u8::from_str_radix(&stripped[2..4], 16).ok()?;
            let b = u8::from_str_radix(&stripped[4..6], 16).ok()?;
            Some((r, g, b))
        }
        _ => None,
    }
}

fn srgb_to_linear(channel: u8) -> f64 {
    let c = channel as f64 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Computes WCAG 2.1 relative luminance in `[0.0, 1.0]` for a hex color.
pub fn relative_luminance(hex: &str) -> Option<f64> {
    let (r, g, b) = parse_hex_rgb(hex)?;
    let rl = srgb_to_linear(r);
    let gl = srgb_to_linear(g);
    let bl = srgb_to_linear(b);
    Some(0.2126 * rl + 0.7152 * gl + 0.0722 * bl)
}

/// Computes the WCAG 2.1 contrast ratio between two hex colors (`[1.0, 21.0]`).
pub fn contrast_ratio(fg_hex: &str, bg_hex: &str) -> Option<f64> {
    let l1 = relative_luminance(fg_hex)?;
    let l2 = relative_luminance(bg_hex)?;
    let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    Some((lighter + 0.05) / (darker + 0.05))
}

/// Returns `true` when white text (`#FFFFFF`) over `bg_hex` would fall below
/// WCAG AA contrast (`4.5:1`), indicating a dark scrim overlay is required.
///
/// Unparseable hex strings conservatively return `true`.
pub fn needs_dark_scrim(bg_hex: &str) -> bool {
    match contrast_ratio(DEFAULT_TEXT_HEX, bg_hex) {
        Some(ratio) => ratio < MIN_CONTRAST_RATIO,
        None => true,
    }
}

#[derive(Debug, Clone, Copy)]
struct FpsSample {
    timestamp_ms: u64,
    fps: f32,
}

/// Rolling-window frame-rate monitor that automatically enables Performance
/// Mode when average FPS stays below `fps_threshold` for `window_secs`.
#[derive(Debug, Clone)]
pub struct PerformanceMonitor {
    fps_threshold: f32,
    window_ms: u64,
    samples: VecDeque<FpsSample>,
    performance_mode: bool,
}

impl Default for PerformanceMonitor {
    fn default() -> Self {
        Self::new(PERFORMANCE_FPS_THRESHOLD, PERFORMANCE_WINDOW_SECS)
    }
}

impl PerformanceMonitor {
    /// Creates a new monitor with the given FPS threshold and window length.
    pub fn new(fps_threshold: f32, window_secs: u64) -> Self {
        Self {
            fps_threshold,
            window_ms: window_secs.saturating_mul(1_000),
            samples: VecDeque::new(),
            performance_mode: false,
        }
    }

    /// Records a frame-rate sample at `timestamp_ms` and updates Performance
    /// Mode if a full window of samples averages below the threshold.
    ///
    /// Returns `true` if Performance Mode is enabled after this sample.
    pub fn record_sample(&mut self, fps: f32, timestamp_ms: u64) -> bool {
        if !fps.is_finite() || fps < 0.0 {
            return self.performance_mode;
        }
        self.samples.push_back(FpsSample { timestamp_ms, fps });
        self.prune_old(timestamp_ms);

        if let (Some(oldest), Some(avg)) = (self.samples.front(), self.rolling_avg_internal()) {
            let elapsed = timestamp_ms.saturating_sub(oldest.timestamp_ms);
            if elapsed >= self.window_ms && avg < self.fps_threshold {
                self.performance_mode = true;
            }
        }
        self.performance_mode
    }

    fn prune_old(&mut self, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(self.window_ms);
        while let Some(front) = self.samples.front() {
            if front.timestamp_ms < cutoff {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }

    fn rolling_avg_internal(&self) -> Option<f32> {
        if self.samples.is_empty() {
            return None;
        }
        let sum: f32 = self.samples.iter().map(|s| s.fps).sum();
        Some(sum / self.samples.len() as f32)
    }

    /// Returns the rolling average FPS across samples currently inside the window.
    pub fn rolling_average_fps(&mut self, now_ms: u64) -> Option<f32> {
        self.prune_old(now_ms);
        self.rolling_avg_internal()
    }

    /// Returns `true` if Performance Mode is currently enabled.
    pub fn is_performance_mode_enabled(&self) -> bool {
        self.performance_mode
    }

    /// Clears collected samples and resets automatic Performance Mode state.
    pub fn reset(&mut self) {
        self.samples.clear();
        self.performance_mode = false;
    }

    /// Manually sets Performance Mode on or off (e.g. user toggle in Settings).
    pub fn set_manual_override(&mut self, enabled: bool) {
        self.performance_mode = enabled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_tokens_match_spec() {
        assert_eq!(GLASS_BG, "rgba(18, 18, 24, 0.65)");
        assert_eq!(GLASS_BORDER, "rgba(255, 255, 255, 0.10)");
        assert!((MIN_CONTRAST_RATIO - 4.5).abs() < f64::EPSILON);
        assert!((PERFORMANCE_FPS_THRESHOLD - 45.0).abs() < f32::EPSILON);
        assert_eq!(PERFORMANCE_WINDOW_SECS, 5);
    }

    #[test]
    fn luminance_and_contrast_ratio_match_wcag() {
        let black = relative_luminance("#000000").unwrap();
        let white = relative_luminance("#FFFFFF").unwrap();
        assert!(black.abs() < 1e-6);
        assert!((white - 1.0).abs() < 1e-6);

        let max_ratio = contrast_ratio("#FFFFFF", "#000000").unwrap();
        assert!((max_ratio - 21.0).abs() < 1e-3);

        let same = contrast_ratio("#121218", "#121218").unwrap();
        assert!((same - 1.0).abs() < 1e-6);
    }

    #[test]
    fn dark_scrim_triggered_for_bright_backgrounds() {
        assert!(!needs_dark_scrim("#121218")); // dark glass base
        assert!(needs_dark_scrim("#FFFFFF")); // bright cover
        assert!(needs_dark_scrim("#FFD54F")); // bright yellow cover
        assert!(needs_dark_scrim("invalid-hex")); // conservative fallback
    }

    #[test]
    fn performance_monitor_triggers_after_window_below_threshold() {
        let mut monitor = PerformanceMonitor::default();
        assert!(!monitor.is_performance_mode_enabled());

        // Under threshold but window not yet elapsed (< 5000ms).
        assert!(!monitor.record_sample(30.0, 0));
        assert!(!monitor.record_sample(35.0, 2_000));
        assert!(!monitor.record_sample(40.0, 4_999));

        // At 5000ms elapsed, average (35.0) < 45.0 => auto-enabled.
        assert!(monitor.record_sample(35.0, 5_000));
        assert!(monitor.is_performance_mode_enabled());
    }

    #[test]
    fn performance_monitor_stays_off_when_fps_healthy() {
        let mut monitor = PerformanceMonitor::default();
        for t in (0..=10_000).step_by(1_000) {
            assert!(!monitor.record_sample(60.0, t));
        }
        assert!(!monitor.is_performance_mode_enabled());
        assert_eq!(monitor.rolling_average_fps(10_000), Some(60.0));
    }
}
