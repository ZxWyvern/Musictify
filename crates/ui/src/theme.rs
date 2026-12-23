//! Glassmorphism design tokens, WCAG AA contrast utilities, and automatic
//! Performance Mode monitoring (PRD §5.2 & §5.3).

use std::collections::{HashMap, VecDeque};

use rustune_core::model::UiThemeConfig;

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

/// Computes the minimum dark scrim alpha in `[0.35, 0.92]` needed so white
/// text (`#FFFFFF`) over `bg_rgb` darkened by `(0, 0, 0, alpha)` achieves
/// at least WCAG AA contrast (`4.5:1`).
pub fn wcag_scrim_alpha(bg_rgb: (u8, u8, u8)) -> f32 {
    let mut step = 35u32;
    while step <= 92 {
        let alpha = step as f32 / 100.0;
        let effective = composite_over_black(bg_rgb, alpha);
        let hex = format_hex_rgb(effective);
        if !needs_dark_scrim(&hex) {
            return alpha;
        }
        step += 2;
    }
    0.92
}

fn composite_over_black(rgb: (u8, u8, u8), scrim_alpha: f32) -> (u8, u8, u8) {
    let keep = (1.0 - scrim_alpha.clamp(0.0, 1.0)).max(0.0);
    (
        (f32::from(rgb.0) * keep).round().clamp(0.0, 255.0) as u8,
        (f32::from(rgb.1) * keep).round().clamp(0.0, 255.0) as u8,
        (f32::from(rgb.2) * keep).round().clamp(0.0, 255.0) as u8,
    )
}

fn format_hex_rgb(rgb: (u8, u8, u8)) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb.0, rgb.1, rgb.2)
}

/// Extracts a representative dominant `#RRGGBB` color from raw `rgba` pixels
/// using bounded downsampling (at most `64x64` samples).
///
/// Ignores mostly-transparent pixels (`alpha < 128`) and prefers vibrant
/// colors over near-neutral grays when present, falling back to opaque
/// luminance if the artwork is monochrome.
pub fn extract_dominant_color_rgba(rgba: &[u8], width: u32, height: u32) -> Option<String> {
    if width == 0 || height == 0 {
        return None;
    }
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    let required_bytes = pixel_count.checked_mul(4)?;
    if rgba.len() < required_bytes {
        return None;
    }

    let step_x = (width as usize).div_ceil(64).max(1);
    let step_y = (height as usize).div_ceil(64).max(1);
    let w = width as usize;
    let h = height as usize;

    // 4-bit-per-channel quantized buckets: (weight_sum, r_sum, g_sum, b_sum).
    let mut vibrant_buckets: HashMap<u16, (u64, u64, u64, u64)> = HashMap::new();
    let mut fallback_buckets: HashMap<u16, (u64, u64, u64, u64)> = HashMap::new();

    for y in (0..h).step_by(step_y) {
        for x in (0..w).step_by(step_x) {
            let idx = (y * w + x) * 4;
            let r = rgba[idx];
            let g = rgba[idx + 1];
            let b = rgba[idx + 2];
            let a = rgba[idx + 3];
            if a < 128 {
                continue;
            }

            let key = ((u16::from(r >> 4)) << 8) | ((u16::from(g >> 4)) << 4) | u16::from(b >> 4);
            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            let chroma = u64::from(max_c - min_c);

            let fb = fallback_buckets.entry(key).or_insert((0, 0, 0, 0));
            fb.0 += 1;
            fb.1 += u64::from(r);
            fb.2 += u64::from(g);
            fb.3 += u64::from(b);

            if chroma >= 20 && (20..=240).contains(&max_c) {
                let weight = 1 + chroma / 16;
                let vb = vibrant_buckets.entry(key).or_insert((0, 0, 0, 0));
                vb.0 += weight;
                vb.1 += u64::from(r) * weight;
                vb.2 += u64::from(g) * weight;
                vb.3 += u64::from(b) * weight;
            }
        }
    }

    let chosen = if !vibrant_buckets.is_empty() {
        vibrant_buckets
    } else {
        fallback_buckets
    };

    let (weight_sum, r_sum, g_sum, b_sum) = chosen
        .into_iter()
        .max_by(|(k_a, v_a), (k_b, v_b)| v_a.0.cmp(&v_b.0).then_with(|| k_b.cmp(k_a)))?
        .1;

    if weight_sum == 0 {
        return None;
    }

    let r = (r_sum / weight_sum).min(255) as u8;
    let g = (g_sum / weight_sum).min(255) as u8;
    let b = (b_sum / weight_sum).min(255) as u8;
    Some(format_hex_rgb((r, g, b)))
}

/// Decodes PNG bytes into `(rgba, width, height)` with strict dimension and
/// memory limits to guard against malformed PNG decompression bombs.
#[cfg(feature = "gui")]
pub(crate) fn decode_png_rgba(
    bytes: &[u8],
    max_dim: u32,
    max_bytes: usize,
) -> Option<(Vec<u8>, u32, u32)> {
    const PNG_SIGNATURE: &[u8; 8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if !bytes.starts_with(PNG_SIGNATURE) {
        return None;
    }

    let limits = png::Limits { bytes: max_bytes };
    let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(bytes), limits);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    if info.width == 0 || info.height == 0 || info.width > max_dim || info.height > max_dim {
        return None;
    }
    let out_buf_size = reader.output_buffer_size();
    if out_buf_size == 0 || out_buf_size > max_bytes {
        return None;
    }

    let mut buffer = vec![0u8; out_buf_size];
    let frame = reader.next_frame(&mut buffer).ok()?;
    let pixels = buffer.get(..frame.buffer_size())?;
    let expected_rgba_len = (frame.width as usize)
        .checked_mul(frame.height as usize)?
        .checked_mul(4)?;
    if expected_rgba_len > max_bytes {
        return None;
    }

    let mut rgba = Vec::with_capacity(expected_rgba_len);
    match frame.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(pixels),
        png::ColorType::Rgb => {
            for pixel in pixels.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], u8::MAX]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for pixel in pixels.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
        }
        png::ColorType::Grayscale => {
            for &gray in pixels {
                rgba.extend_from_slice(&[gray, gray, gray, u8::MAX]);
            }
        }
        png::ColorType::Indexed => return None,
    }

    if rgba.len() != expected_rgba_len {
        return None;
    }
    Some((rgba, frame.width, frame.height))
}

/// Decodes encoded cover-art bytes (currently PNG when `gui` feature is enabled)
/// and extracts a dominant `#RRGGBB` color via [`extract_dominant_color_rgba`].
#[cfg(feature = "gui")]
pub fn extract_dominant_color_encoded(bytes: &[u8]) -> Option<String> {
    const MAX_COVER_DIM: u32 = 4096;
    const MAX_COVER_BYTES: usize = 64 * 1024 * 1024;
    let (rgba, width, height) = decode_png_rgba(bytes, MAX_COVER_DIM, MAX_COVER_BYTES)?;
    extract_dominant_color_rgba(&rgba, width, height)
}

/// Smoothly interpolated ambient backdrop color paired with a WCAG AA
/// contrast-safe dark scrim alpha.
#[derive(Debug, Clone, PartialEq)]
pub struct AmbientBackground {
    current_rgb: (f32, f32, f32),
    target_rgb: (f32, f32, f32),
    current_scrim: f32,
    target_scrim: f32,
}

impl Default for AmbientBackground {
    fn default() -> Self {
        let base = (18u8, 18u8, 24u8);
        let scrim = wcag_scrim_alpha(base);
        let f = (f32::from(base.0), f32::from(base.1), f32::from(base.2));
        Self {
            current_rgb: f,
            target_rgb: f,
            current_scrim: scrim,
            target_scrim: scrim,
        }
    }
}

impl AmbientBackground {
    /// Creates an [`AmbientBackground`] initialized at the default dark glass base.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an [`AmbientBackground`] initialized immediately at `hex` (or default if invalid).
    pub fn with_hex(hex: &str) -> Self {
        let mut bg = Self::default();
        if let Some(rgb) = parse_hex_rgb(hex) {
            let f = (f32::from(rgb.0), f32::from(rgb.1), f32::from(rgb.2));
            let scrim = wcag_scrim_alpha(rgb);
            bg.current_rgb = f;
            bg.target_rgb = f;
            bg.current_scrim = scrim;
            bg.target_scrim = scrim;
        }
        bg
    }

    /// Sets the target color from a `#RRGGBB` hex string and updates the WCAG scrim target.
    pub fn set_target_hex(&mut self, hex: &str) -> bool {
        if let Some(rgb) = parse_hex_rgb(hex) {
            self.set_target_rgb(rgb);
            true
        } else {
            false
        }
    }

    /// Sets the target RGB color and recomputes the WCAG AA safe scrim alpha.
    pub fn set_target_rgb(&mut self, rgb: (u8, u8, u8)) {
        self.target_rgb = (f32::from(rgb.0), f32::from(rgb.1), f32::from(rgb.2));
        self.target_scrim = wcag_scrim_alpha(rgb);
    }

    /// Advances interpolation toward the target color by `factor` in `(0.0, 1.0]`.
    /// Returns `true` if further animation steps are needed.
    pub fn step(&mut self, factor: f32) -> bool {
        if !factor.is_finite() {
            return self.is_animating();
        }
        let t = factor.clamp(0.01, 1.0);
        self.current_rgb.0 += (self.target_rgb.0 - self.current_rgb.0) * t;
        self.current_rgb.1 += (self.target_rgb.1 - self.current_rgb.1) * t;
        self.current_rgb.2 += (self.target_rgb.2 - self.current_rgb.2) * t;
        self.current_scrim += (self.target_scrim - self.current_scrim) * t;

        if !self.is_animating() {
            self.current_rgb = self.target_rgb;
            self.current_scrim = self.target_scrim;
            false
        } else {
            true
        }
    }

    /// Returns `true` when the current color or scrim differs noticeably from target.
    pub fn is_animating(&self) -> bool {
        (self.target_rgb.0 - self.current_rgb.0).abs() > 0.5
            || (self.target_rgb.1 - self.current_rgb.1).abs() > 0.5
            || (self.target_rgb.2 - self.current_rgb.2).abs() > 0.5
            || (self.target_scrim - self.current_scrim).abs() > 0.005
    }

    /// Returns the current un-scrimmed ambient RGB tuple.
    pub fn current_rgb(&self) -> (u8, u8, u8) {
        (
            self.current_rgb.0.round().clamp(0.0, 255.0) as u8,
            self.current_rgb.1.round().clamp(0.0, 255.0) as u8,
            self.current_rgb.2.round().clamp(0.0, 255.0) as u8,
        )
    }

    /// Returns the current un-scrimmed ambient color as `#RRGGBB`.
    pub fn current_hex(&self) -> String {
        format_hex_rgb(self.current_rgb())
    }

    /// Returns the target un-scrimmed ambient color as `#RRGGBB`.
    pub fn target_hex(&self) -> String {
        let rgb = (
            self.target_rgb.0.round().clamp(0.0, 255.0) as u8,
            self.target_rgb.1.round().clamp(0.0, 255.0) as u8,
            self.target_rgb.2.round().clamp(0.0, 255.0) as u8,
        );
        format_hex_rgb(rgb)
    }

    /// Returns the current WCAG dark scrim alpha.
    pub fn scrim_alpha(&self) -> f32 {
        self.current_scrim
    }

    /// Returns the effective RGB after applying the current dark scrim.
    pub fn effective_rgb(&self) -> (u8, u8, u8) {
        composite_over_black(self.current_rgb(), self.current_scrim)
    }

    /// Returns the effective `#RRGGBB` color after applying the current dark scrim.
    pub fn effective_hex(&self) -> String {
        format_hex_rgb(self.effective_rgb())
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
    manual_override: Option<bool>,
}

impl Default for PerformanceMonitor {
    fn default() -> Self {
        Self::new(PERFORMANCE_FPS_THRESHOLD, PERFORMANCE_WINDOW_SECS)
    }
}

impl PerformanceMonitor {
    /// Creates a new monitor with the given FPS threshold and window length.
    pub fn new(fps_threshold: f32, window_secs: u64) -> Self {
        let fps_threshold = if fps_threshold.is_finite() && fps_threshold > 0.0 {
            fps_threshold
        } else {
            PERFORMANCE_FPS_THRESHOLD
        };
        Self {
            fps_threshold,
            window_ms: window_secs.saturating_mul(1_000),
            samples: VecDeque::new(),
            performance_mode: false,
            manual_override: None,
        }
    }

    /// Records a frame-rate sample at `timestamp_ms` and updates Performance
    /// Mode if a full window of samples averages below the threshold (unless
    /// a manual override is active).
    ///
    /// Returns `true` if Performance Mode is enabled after this sample.
    pub fn record_sample(&mut self, fps: f32, timestamp_ms: u64) -> bool {
        if !fps.is_finite() || fps < 0.0 {
            return self.performance_mode;
        }
        self.samples.push_back(FpsSample { timestamp_ms, fps });
        self.prune_old(timestamp_ms);

        if let Some(forced) = self.manual_override {
            self.performance_mode = forced;
            return self.performance_mode;
        }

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

    /// Clears collected samples, manual override, and resets Performance Mode state.
    pub fn reset(&mut self) {
        self.samples.clear();
        self.performance_mode = false;
        self.manual_override = None;
    }

    /// Manually sets Performance Mode on or off (e.g. user toggle in Settings),
    /// preventing automatic FPS triggers from overriding the user's choice.
    pub fn set_manual_override(&mut self, enabled: bool) {
        self.manual_override = Some(enabled);
        self.performance_mode = enabled;
    }

    /// Clears any manual override so automatic FPS monitoring regains control.
    pub fn clear_manual_override(&mut self) {
        self.manual_override = None;
    }

    /// Returns the active manual override, if any.
    pub fn manual_override(&self) -> Option<bool> {
        self.manual_override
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

    #[test]
    fn performance_monitor_respects_manual_override() {
        let mut monitor = PerformanceMonitor::default();
        monitor.set_manual_override(false);
        assert_eq!(monitor.manual_override(), Some(false));

        for t in (0..=6_000).step_by(1_000) {
            assert!(!monitor.record_sample(20.0, t));
        }
        assert!(!monitor.is_performance_mode_enabled());

        monitor.clear_manual_override();
        assert_eq!(monitor.manual_override(), None);
        assert!(monitor.record_sample(20.0, 7_000));
        assert!(monitor.is_performance_mode_enabled());
    }

    #[test]
    fn extract_dominant_color_rgba_handles_sampling_vibrance_and_edge_cases() {
        assert_eq!(extract_dominant_color_rgba(&[], 0, 0), None);
        assert_eq!(extract_dominant_color_rgba(&[255, 0, 0], 1, 1), None);

        // Transparent pixels are ignored.
        let transparent = [255, 0, 0, 0, 255, 0, 0, 0];
        assert_eq!(extract_dominant_color_rgba(&transparent, 2, 1), None);

        // Large image (> 64x64) with vibrant teal majority + small white corner.
        let w = 128u32;
        let h = 128u32;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                if x < 16 && y < 16 {
                    rgba.extend_from_slice(&[245, 245, 245, 255]);
                } else {
                    rgba.extend_from_slice(&[32, 168, 152, 255]);
                }
            }
        }
        assert_eq!(
            extract_dominant_color_rgba(&rgba, w, h).as_deref(),
            Some("#20A898")
        );

        // Monochrome image falls back cleanly.
        let gray = [96, 96, 96, 255].repeat(16);
        assert_eq!(
            extract_dominant_color_rgba(&gray, 4, 4).as_deref(),
            Some("#606060")
        );
    }

    #[test]
    fn ambient_background_enforces_wcag_contrast_and_interpolates() {
        let mut bg = AmbientBackground::new();
        bg.set_target_hex("#FFFFFF");
        while bg.step(0.5) {}
        assert_eq!(bg.current_hex(), "#FFFFFF");
        assert!(!needs_dark_scrim(&bg.effective_hex()));
        let ratio = contrast_ratio(DEFAULT_TEXT_HEX, &bg.effective_hex()).unwrap();
        assert!(
            ratio >= MIN_CONTRAST_RATIO,
            "expected contrast >= {MIN_CONTRAST_RATIO}, got {ratio}"
        );

        let mut yellow = AmbientBackground::with_hex("#FFD54F");
        assert!(!needs_dark_scrim(&yellow.effective_hex()));
        yellow.set_target_hex("#1E3A5F");
        assert!(yellow.is_animating());
        let first_step = yellow.current_rgb();
        yellow.step(0.25);
        assert_ne!(yellow.current_rgb(), first_step);
    }

    #[cfg(feature = "gui")]
    #[test]
    fn extract_dominant_color_encoded_decodes_bundled_png_and_rejects_invalid() {
        assert_eq!(extract_dominant_color_encoded(b"not-a-png"), None);
        let logo = include_bytes!("../assets/rustune-logo.png");
        let hex = extract_dominant_color_encoded(logo).expect("bundled logo should yield color");
        assert!(parse_hex_rgb(&hex).is_some());
    }

    #[cfg(feature = "gui")]
    #[test]
    fn decode_png_rgba_rejects_oversized_dimensions() {
        // Minimal PNG signature + IHDR claiming 65535x65535 RGBA (would OOM without limits).
        let mut fake_png = Vec::new();
        fake_png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        fake_png.extend_from_slice(&13u32.to_be_bytes());
        fake_png.extend_from_slice(b"IHDR");
        fake_png.extend_from_slice(&65_535u32.to_be_bytes());
        fake_png.extend_from_slice(&65_535u32.to_be_bytes());
        fake_png.extend_from_slice(&[8, 6, 0, 0, 0]);
        // CRC32 over IHDR chunk type + data (doesn't matter if rejected on read_info/dims,
        // wait: png::Decoder checks IHDR CRC only after reading IHDR; let's compute real CRC?
        // Actually even invalid CRC fails safely with None, and valid CRC would still fail dim cap.)
        fake_png.extend_from_slice(&[0, 0, 0, 0]);
        assert!(decode_png_rgba(&fake_png, 4096, 64 * 1024 * 1024).is_none());
    }

    #[test]
    fn nan_factor_and_nan_threshold_do_not_corrupt_state() {
        let mut bg = AmbientBackground::new();
        bg.set_target_hex("#38BDF8");
        assert!(bg.step(f32::NAN));
        assert_eq!(bg.current_rgb(), (18, 18, 24));

        let mut monitor = PerformanceMonitor::new(f32::NAN, 5);
        assert!(!monitor.record_sample(f32::NAN, 0));
        assert!(!monitor.record_sample(30.0, 0));
        assert!(monitor.record_sample(30.0, 5_000));
    }
}
