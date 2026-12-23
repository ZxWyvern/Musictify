//! Live theme hot reloader for `rustune-gui`.
//!
//! Polls a JSON overrides file (`rustune_theme.json` by default) for changes
//! to colors, opacity, border alpha, and corner radii without recompiling or
//! restarting the player. Invalid edits are reported and ignored so the
//! running window always keeps the last valid palette.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use iced::Color;
use serde::{Deserialize, Serialize};

use crate::net::is_symlink_or_reparse;
use crate::theme::parse_hex_rgb;

/// Default path watched for live theme overrides.
pub const DEFAULT_THEME_FILE: &str = "rustune_theme.json";

/// Maximum file size accepted for `rustune_theme.json`.
const MAX_THEME_FILE_BYTES: u64 = 1024 * 1024;

/// Serializable theme override tokens loaded from disk during hot reload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ThemeOverrides {
    pub accent_hex: String,
    pub accent_hover_hex: String,
    pub accent_ink_hex: String,
    pub text_primary_hex: String,
    pub text_secondary_hex: String,
    pub text_tertiary_hex: String,
    pub glass_hex: String,
    pub glass_alpha: f32,
    pub stage_hex: String,
    pub stage_alpha: f32,
    pub perf_bg_hex: String,
    pub border_alpha: f32,
    pub radius_panel: f32,
    pub radius_surface: f32,
    pub radius_control: f32,
    pub radius_tag: f32,
    pub sleeve_palette: Vec<String>,
}

impl Default for ThemeOverrides {
    fn default() -> Self {
        Self {
            accent_hex: "#1ED760".to_string(),
            accent_hover_hex: "#3BE477".to_string(),
            accent_ink_hex: "#000000".to_string(),
            text_primary_hex: "#FFFFFF".to_string(),
            text_secondary_hex: "#B3B3B3".to_string(),
            text_tertiary_hex: "#8A8A8A".to_string(),
            glass_hex: "#16181D".to_string(),
            glass_alpha: 0.36,
            stage_hex: "#14161B".to_string(),
            stage_alpha: 0.28,
            perf_bg_hex: "#0B0C0F".to_string(),
            border_alpha: 0.12,
            radius_panel: 22.0,
            radius_surface: 14.0,
            radius_control: 12.0,
            radius_tag: 6.0,
            sleeve_palette: vec![
                "#262930".to_string(),
                "#332C26".to_string(),
                "#25302E".to_string(),
                "#2E2B33".to_string(),
                "#282F36".to_string(),
            ],
        }
    }
}

/// Resolved palette values used directly by Iced style callbacks with zero
/// per-frame string parsing.
#[derive(Debug, Clone)]
pub struct Palette {
    pub glass_rgb: (f32, f32, f32),
    pub glass_alpha: f32,
    pub stage_bg: Color,
    pub perf_bg: Color,
    pub border_subtle: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_tertiary: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_ink: Color,
    pub radius_panel: f32,
    pub radius_surface: f32,
    pub radius_control: f32,
    pub radius_tag: f32,
    pub sleeve_palette: Vec<String>,
}

impl Default for Palette {
    fn default() -> Self {
        Self::from_overrides(&ThemeOverrides::default())
    }
}

impl Palette {
    /// Resolves validated [`Color`] and clamped numeric tokens from overrides.
    pub fn from_overrides(o: &ThemeOverrides) -> Self {
        let glass_u8 = parse_hex_rgb(&o.glass_hex).unwrap_or((18, 18, 24));
        let glass_rgb = (
            f32::from(glass_u8.0) / 255.0,
            f32::from(glass_u8.1) / 255.0,
            f32::from(glass_u8.2) / 255.0,
        );
        let glass_alpha = clamp_unit(o.glass_alpha, 0.65);

        let stage_u8 = parse_hex_rgb(&o.stage_hex).unwrap_or((25, 25, 32));
        let stage_alpha = clamp_unit(o.stage_alpha, 0.92);
        let stage_bg = Color::from_rgba(
            f32::from(stage_u8.0) / 255.0,
            f32::from(stage_u8.1) / 255.0,
            f32::from(stage_u8.2) / 255.0,
            stage_alpha,
        );

        let border_alpha = clamp_unit(o.border_alpha, 0.10);
        let accent = color_from_hex(&o.accent_hex, (212, 180, 131));
        let sleeve_palette = if o.sleeve_palette.is_empty() {
            ThemeOverrides::default().sleeve_palette
        } else {
            o.sleeve_palette.iter().take(64).cloned().collect()
        };

        Self {
            glass_rgb,
            glass_alpha,
            stage_bg,
            perf_bg: color_from_hex(&o.perf_bg_hex, (13, 13, 17)),
            border_subtle: Color::from_rgba(1.0, 1.0, 1.0, border_alpha),
            text_primary: color_from_hex(&o.text_primary_hex, (236, 234, 228)),
            text_secondary: color_from_hex(&o.text_secondary_hex, (161, 159, 168)),
            text_tertiary: color_from_hex(&o.text_tertiary_hex, (140, 137, 148)),
            accent,
            accent_hover: color_from_hex(&o.accent_hover_hex, (224, 196, 152)),
            accent_ink: color_from_hex(&o.accent_ink_hex, (20, 18, 15)),
            radius_panel: clamp_radius(o.radius_panel, 28.0, 12.0),
            radius_surface: clamp_radius(o.radius_surface, 24.0, 8.0),
            radius_control: clamp_radius(o.radius_control, 20.0, 6.0),
            radius_tag: clamp_radius(o.radius_tag, 16.0, 4.0),
            sleeve_palette,
        }
    }
}

/// Outcome returned by [`ThemeWatcher::poll`].
#[derive(Debug)]
pub enum ReloadOutcome {
    /// File is missing or unchanged since the last check.
    Unchanged,
    /// File changed and parsed cleanly into a new palette.
    Updated(Box<Palette>),
    /// File changed but could not be read or parsed; previous palette is kept.
    Error(String),
}

/// Lightweight mtime + size polling watcher for a JSON theme file.
#[derive(Debug, Clone)]
pub struct ThemeWatcher {
    path: PathBuf,
    last_modified: Option<SystemTime>,
    last_len: Option<u64>,
}

impl ThemeWatcher {
    /// Creates a new watcher targeting `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            last_modified: None,
            last_len: None,
        }
    }

    /// Returns the watched file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes the default theme JSON if the file does not already exist.
    ///
    /// Returns `Ok(true)` if a new file was created, `Ok(false)` if one already existed.
    ///
    /// # Errors
    /// Returns an error if the target path is a symlink or writing the template fails.
    pub fn ensure_template_file(&self) -> Result<bool, String> {
        if is_symlink_or_reparse(&self.path) {
            return Err("Refusing to write theme template to symlink path.".to_string());
        }
        if self.path.exists() {
            return Ok(false);
        }
        let json = serde_json::to_string_pretty(&ThemeOverrides::default())
            .map_err(|e| format!("Could not serialize default theme: {e}"))?;
        fs::write(&self.path, json)
            .map_err(|e| format!("Could not write {}: {e}", self.path.display()))?;
        Ok(true)
    }

    /// Checks whether the theme file changed and parses it if so.
    pub fn poll(&mut self) -> ReloadOutcome {
        if is_symlink_or_reparse(&self.path) {
            return ReloadOutcome::Error("Refusing to load symlink theme file.".to_string());
        }
        let meta = match fs::metadata(&self.path) {
            Ok(meta) => meta,
            Err(_) => {
                self.last_modified = None;
                self.last_len = None;
                return ReloadOutcome::Unchanged;
            }
        };

        let modified = meta.modified().ok();
        let len = Some(meta.len());
        if modified == self.last_modified && len == self.last_len {
            return ReloadOutcome::Unchanged;
        }
        self.last_modified = modified;
        self.last_len = len;

        if meta.len() > MAX_THEME_FILE_BYTES {
            return ReloadOutcome::Error("Theme file exceeds 1 MiB limit.".to_string());
        }

        let raw = match fs::read_to_string(&self.path) {
            Ok(s) => s,
            Err(e) => return ReloadOutcome::Error(format!("Could not read theme file: {e}")),
        };
        let overrides: ThemeOverrides = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => return ReloadOutcome::Error(format!("Invalid theme JSON: {e}")),
        };

        ReloadOutcome::Updated(Box::new(Palette::from_overrides(&overrides)))
    }
}

fn color_from_hex(hex: &str, fallback: (u8, u8, u8)) -> Color {
    let (r, g, b) = parse_hex_rgb(hex).unwrap_or(fallback);
    Color::from_rgb8(r, g, b)
}

fn clamp_unit(val: f32, fallback: f32) -> f32 {
    if val.is_finite() {
        val.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

fn clamp_radius(val: f32, max: f32, fallback: f32) -> f32 {
    if val.is_finite() {
        val.clamp(0.0, max)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_overrides_round_trip_json() {
        let defaults = ThemeOverrides::default();
        let json = serde_json::to_string_pretty(&defaults).unwrap();
        let parsed: ThemeOverrides = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, defaults);
    }

    #[test]
    fn partial_json_merges_with_defaults() {
        let parsed: ThemeOverrides =
            serde_json::from_str(r##"{ "accent_hex": "#7FB3D5", "glass_alpha": 0.5 }"##).unwrap();
        assert_eq!(parsed.accent_hex, "#7FB3D5");
        assert!((parsed.glass_alpha - 0.5).abs() < f32::EPSILON);
        assert_eq!(parsed.text_primary_hex, "#FFFFFF");
        assert_eq!(parsed.radius_panel, 22.0);
    }

    #[test]
    fn invalid_hex_and_nan_fall_back_safely() {
        let overrides = ThemeOverrides {
            accent_hex: "not-a-color".to_string(),
            glass_alpha: f32::NAN,
            radius_panel: -10.0,
            ..Default::default()
        };
        let palette = Palette::from_overrides(&overrides);
        assert!((palette.glass_alpha - 0.65).abs() < f32::EPSILON);
        assert_eq!(palette.radius_panel, 0.0);
        assert_eq!(palette.accent, Color::from_rgb8(212, 180, 131));
    }

    #[test]
    fn watcher_detects_create_change_and_invalid_json() {
        let tmp_path = std::env::temp_dir().join("rustune_hot_reload_test.json");
        let _ = fs::remove_file(&tmp_path);

        let mut watcher = ThemeWatcher::new(&tmp_path);
        assert!(matches!(watcher.poll(), ReloadOutcome::Unchanged));

        assert!(watcher.ensure_template_file().unwrap());
        assert!(!watcher.ensure_template_file().unwrap());
        assert!(matches!(watcher.poll(), ReloadOutcome::Updated(_)));
        assert!(matches!(watcher.poll(), ReloadOutcome::Unchanged));

        // Write invalid JSON with a different length to trigger a reload attempt.
        fs::write(&tmp_path, "{ broken json ").unwrap();
        assert!(matches!(watcher.poll(), ReloadOutcome::Error(_)));

        let _ = fs::remove_file(&tmp_path);
    }
}
