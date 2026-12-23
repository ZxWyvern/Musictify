use serde::{Deserialize, Serialize};

/// Represents a local audio track indexed in Rustune.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub artists: Vec<String>,
    pub album: Option<String>,
    #[serde(default)]
    pub genre: Option<String>,
    /// Path relative to the library root directory for portability.
    pub file_path: String,
    pub duration_ms: u64,
    #[serde(default)]
    pub file_size_bytes: u64,
    #[serde(default)]
    pub modified_at_ms: i64,
    #[serde(default)]
    pub format: String,
    pub content_hash: Option<String>,
    #[serde(default)]
    pub added_at_ms: i64,
}

/// Origin of a playlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PlaylistSource {
    #[default]
    Local,
    YouTubeMusic {
        external_id: String,
    },
    Imported {
        source_path: Option<String>,
    },
}

/// Represents a user playlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub source: PlaylistSource,
    #[serde(default)]
    pub track_ids: Vec<String>,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

/// A recorded playback/scrobble event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayEvent {
    pub id: String,
    pub track_id: String,
    pub artist: String,
    pub started_at_ms: i64,
    pub listened_ms: u64,
    pub duration_ms: u64,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub skipped: bool,
}

/// Lifecycle state for a queued download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DownloadStatus {
    #[default]
    Queued,
    Downloading,
    Completed,
    Failed {
        reason: String,
    },
    Cancelled,
}

/// Represents a track queued for download via the external sidecar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadItem {
    pub id: String,
    pub url: String,
    pub target_filename: String,
    #[serde(default)]
    pub status: DownloadStatus,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub progress: f32,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

/// Playback repeat mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

/// Glassmorphism and performance-mode configuration for the UI layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiThemeConfig {
    pub glass_bg: String,
    pub glass_border: String,
    pub performance_mode_fps_threshold: f32,
    pub performance_mode_window_secs: u64,
    pub performance_mode_enabled: bool,
}

impl Default for UiThemeConfig {
    fn default() -> Self {
        Self {
            glass_bg: "rgba(18, 18, 24, 0.65)".to_string(),
            glass_border: "rgba(255, 255, 255, 0.10)".to_string(),
            performance_mode_fps_threshold: 45.0,
            performance_mode_window_secs: 5,
            performance_mode_enabled: false,
        }
    }
}

/// Top-level application configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub library_roots: Vec<String>,
    pub database_path: String,
    #[serde(default = "default_offline_strict")]
    pub offline_strict: bool,
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default)]
    pub repeat_mode: RepeatMode,
    #[serde(default)]
    pub theme: UiThemeConfig,
}

fn default_offline_strict() -> bool {
    true
}

fn default_volume() -> f32 {
    1.0
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            library_roots: Vec::new(),
            database_path: "library.db".to_string(),
            offline_strict: true,
            volume: 1.0,
            repeat_mode: RepeatMode::Off,
            theme: UiThemeConfig::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_theme_defaults_match_prd() {
        let theme = UiThemeConfig::default();
        assert_eq!(theme.glass_bg, "rgba(18, 18, 24, 0.65)");
        assert_eq!(theme.glass_border, "rgba(255, 255, 255, 0.10)");
        assert!((theme.performance_mode_fps_threshold - 45.0).abs() < f32::EPSILON);
        assert_eq!(theme.performance_mode_window_secs, 5);
        assert!(!theme.performance_mode_enabled);
    }

    #[test]
    fn app_config_defaults_to_offline_strict() {
        let cfg = AppConfig::default();
        assert!(cfg.offline_strict);
        assert_eq!(cfg.repeat_mode, RepeatMode::Off);
        assert!((cfg.volume - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn models_roundtrip_serde_json() {
        let track = Track {
            id: "t1".to_string(),
            title: "Midnight City".to_string(),
            artist: "M83".to_string(),
            artists: vec!["M83".to_string()],
            album: Some("Hurry Up, We're Dreaming".to_string()),
            genre: None,
            file_path: "M83/Midnight City.flac".to_string(),
            duration_ms: 243_000,
            file_size_bytes: 32_000_000,
            modified_at_ms: 1_700_000_000_000,
            format: "flac".to_string(),
            content_hash: Some("deadbeef".to_string()),
            added_at_ms: 1_700_000_000_000,
        };
        let json = serde_json::to_string(&track).unwrap();
        let decoded: Track = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, track);

        let playlist = Playlist {
            id: "p1".to_string(),
            name: "Late Night".to_string(),
            description: None,
            source: PlaylistSource::YouTubeMusic {
                external_id: "PL123".to_string(),
            },
            track_ids: vec!["t1".to_string()],
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        let json = serde_json::to_string(&playlist).unwrap();
        let decoded: Playlist = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, playlist);

        let item = DownloadItem {
            id: "d1".to_string(),
            url: "https://music.youtube.com/watch?v=dQw4w9WgXcQ".to_string(),
            target_filename: "Rick Astley - Never Gonna Give You Up.opus".to_string(),
            status: DownloadStatus::Failed {
                reason: "network timeout".to_string(),
            },
            attempts: 2,
            progress: 0.45,
            created_at_ms: 10,
            updated_at_ms: 20,
        };
        let json = serde_json::to_string(&item).unwrap();
        let decoded: DownloadItem = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, item);

        let cfg = AppConfig::default();
        let json = serde_json::to_string(&cfg).unwrap();
        let decoded: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, cfg);
    }
}
