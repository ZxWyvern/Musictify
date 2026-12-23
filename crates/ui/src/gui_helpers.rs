//! Pure formatting, time, and queue-shuffling helpers for `rustune-gui`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustune_core::normalizer::split_artists;
use rustune_core::{PlayEvent, Track};
use rustune_stats::{smart_shuffle, SmartShuffleConfig};

use crate::theme::PerformanceMonitor;

/// Returns normalized collaborator names for `track`, falling back to `split_artists`.
pub fn track_artists_list(track: &Track) -> Vec<String> {
    if track.artists.is_empty() {
        split_artists(&track.artist)
    } else {
        track.artists.clone()
    }
}

/// Extracts up to two alphanumeric initials for cover-art monograms.
pub fn monogram(title: &str) -> String {
    let letters: String = title
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .collect();
    if letters.is_empty() {
        "R".to_string()
    } else {
        letters.to_ascii_uppercase()
    }
}

/// Truncates `text` to `max_chars` Unicode scalar values, appending `...` if clipped.
pub fn truncate_label(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}...", head.trim_end())
    } else {
        head
    }
}

/// Formats millisecond durations as `m:ss`.
pub fn format_duration_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

/// Returns the current UNIX epoch timestamp in milliseconds.
pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Reorders the queue with Smart Shuffle while keeping the currently playing
/// track pinned at index `0` so playback and metadata never jump.
pub fn shuffle_queue_preserving_current(
    tracks: &[Track],
    current_index: Option<usize>,
    events: &[PlayEvent],
    now_ms: i64,
    seed: u64,
) -> (Vec<Track>, Option<usize>) {
    if tracks.is_empty() {
        return (Vec::new(), None);
    }

    let Some(cur_idx) = current_index.filter(|&i| i < tracks.len()) else {
        let shuffled = smart_shuffle(tracks, events, now_ms, seed, SmartShuffleConfig::default());
        let next = if shuffled.is_empty() { None } else { Some(0) };
        return (shuffled, next);
    };

    let current = tracks[cur_idx].clone();
    let remaining: Vec<Track> = tracks
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != cur_idx)
        .map(|(_, t)| t.clone())
        .collect();

    let shuffled_rest = smart_shuffle(
        &remaining,
        events,
        now_ms,
        seed,
        SmartShuffleConfig::default(),
    );

    let mut result = Vec::with_capacity(tracks.len());
    result.push(current);
    result.extend(shuffled_rest);
    (result, Some(0))
}

pub const MIN_WINDOW_WIDTH: f32 = 420.0;
pub const MIN_WINDOW_HEIGHT: f32 = 320.0;
pub const SEARCH_BAR_FIXED_WIDTH: f32 = 340.0;

/// Pure responsive layout dimensions derived from the current window width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResponsiveLayout {
    pub show_brand: bool,
    pub search_bar_width: f32,
    pub show_secondary_top_actions: bool,
    pub show_primary_top_nav: bool,
    pub show_offline_pill: bool,
    pub show_library_sidebar: bool,
    pub library_sidebar_width: f32,
    pub show_queue_sidebar: bool,
    pub queue_sidebar_fill: bool,
    pub queue_sidebar_width: f32,
    pub show_stage: bool,
    pub player_left_width: f32,
    pub show_player_track_text: bool,
    pub show_player_volume_slider: bool,
    pub player_right_width: f32,
}

/// Computes responsive panel visibility and fixed widths so the window can
/// shrink down to `MIN_WINDOW_WIDTH x MIN_WINDOW_HEIGHT` without clipping while
/// keeping the top search bar stationary at `SEARCH_BAR_FIXED_WIDTH` across
/// standard desktop widths (`>= 760 px`).
pub fn compute_responsive_layout(window_width: f32, show_queue: bool) -> ResponsiveLayout {
    let w = if window_width.is_finite() {
        window_width.max(MIN_WINDOW_WIDTH)
    } else {
        1200.0
    };

    let show_brand = w >= 540.0;
    let show_secondary_top_actions = w >= 940.0;
    let show_primary_top_nav = w >= 760.0;
    let show_offline_pill = w >= 620.0;

    let search_bar_width = if w >= 760.0 {
        SEARCH_BAR_FIXED_WIDTH
    } else if show_offline_pill {
        (w - 410.0).clamp(160.0, SEARCH_BAR_FIXED_WIDTH)
    } else if show_brand {
        (w - 310.0).clamp(150.0, SEARCH_BAR_FIXED_WIDTH)
    } else {
        (w - 230.0).clamp(140.0, SEARCH_BAR_FIXED_WIDTH)
    };

    let (show_library_sidebar, library_sidebar_width) = if w >= 1060.0 {
        (true, 262.0)
    } else if w >= 820.0 {
        (true, 210.0)
    } else {
        (false, 0.0)
    };

    let (show_queue_sidebar, queue_sidebar_fill, queue_sidebar_width, show_stage) = if !show_queue {
        (false, false, 0.0, true)
    } else if w >= 1060.0 {
        (true, false, 272.0, true)
    } else if w >= 660.0 {
        (true, false, 224.0, true)
    } else {
        // Below 660px, swap Stage cleanly for Queue when opened so neither panel
        // is crushed below usable reading width.
        (true, true, 0.0, false)
    };

    let (player_left_width, show_player_track_text) = if w >= 860.0 {
        (260.0, true)
    } else if w >= 600.0 {
        (164.0, true)
    } else {
        (48.0, false)
    };

    let (show_player_volume_slider, player_right_width) = if w >= 600.0 {
        (true, 200.0)
    } else {
        (false, 100.0)
    };

    ResponsiveLayout {
        show_brand,
        search_bar_width,
        show_secondary_top_actions,
        show_primary_top_nav,
        show_offline_pill,
        show_library_sidebar,
        library_sidebar_width,
        show_queue_sidebar,
        queue_sidebar_fill,
        queue_sidebar_width,
        show_stage,
        player_left_width,
        show_player_track_text,
        show_player_volume_slider,
        player_right_width,
    }
}

/// Records an active frame interval into [`PerformanceMonitor`], ignoring idle
/// redraw gaps (`> 500ms`) and sub-millisecond bursts so idle windows never
/// trigger false-positive Performance Mode switches.
pub fn record_frame_interval(
    monitor: &mut PerformanceMonitor,
    dt: Duration,
    timestamp_ms: u64,
) -> Option<f32> {
    if dt < Duration::from_millis(1) || dt > Duration::from_millis(500) {
        return None;
    }
    let fps = 1.0 / dt.as_secs_f32();
    monitor.record_sample(fps, timestamp_ms);
    Some(fps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(id: &str, artist: &str) -> Track {
        Track {
            id: id.to_string(),
            title: format!("Title {id}"),
            artist: artist.to_string(),
            artists: vec![artist.to_string()],
            album: None,
            genre: None,
            file_path: format!("{id}.mp3"),
            duration_ms: 180_000,
            file_size_bytes: 0,
            modified_at_ms: 0,
            format: "mp3".to_string(),
            content_hash: None,
            added_at_ms: 0,
        }
    }

    #[test]
    fn shuffle_preserves_currently_playing_track_and_reorders_queue() {
        let tracks = vec![
            sample_track("t1", "Artist A"),
            sample_track("t2", "Artist B"),
            sample_track("t3", "Artist C"),
            sample_track("t4", "Artist D"),
            sample_track("t5", "Artist E"),
        ];

        let (shuffled, next_idx) =
            shuffle_queue_preserving_current(&tracks, Some(2), &[], 1000, 42);
        assert_eq!(next_idx, Some(0));
        assert_eq!(shuffled.len(), tracks.len());
        assert_eq!(shuffled[0].id, "t3");

        let mut ids: Vec<&str> = shuffled.iter().map(|t| t.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec!["t1", "t2", "t3", "t4", "t5"]);
    }

    #[test]
    fn shuffle_handles_empty_and_none_current_index() {
        let (empty, idx) = shuffle_queue_preserving_current(&[], Some(0), &[], 1000, 1);
        assert!(empty.is_empty());
        assert_eq!(idx, None);

        let tracks = vec![sample_track("t1", "A"), sample_track("t2", "B")];
        let (shuffled, idx) = shuffle_queue_preserving_current(&tracks, None, &[], 1000, 7);
        assert_eq!(shuffled.len(), 2);
        assert_eq!(idx, Some(0));
    }

    #[test]
    fn frame_interval_helper_filters_idle_and_triggers_perf_mode() {
        let mut monitor = PerformanceMonitor::default();
        // Idle gap (> 500ms) is ignored.
        assert_eq!(
            record_frame_interval(&mut monitor, Duration::from_secs(2), 0),
            None
        );
        assert!(!monitor.is_performance_mode_enabled());

        // Sustained 30 FPS (33ms frames) over >= 5 seconds triggers Performance Mode.
        for t in (0..=5_500).step_by(500) {
            let fps = record_frame_interval(&mut monitor, Duration::from_millis(33), t)
                .expect("active frame interval recorded");
            assert!(fps < 45.0);
        }
        assert!(monitor.is_performance_mode_enabled());

        // Manual override off prevents re-triggering on low FPS.
        monitor.set_manual_override(false);
        assert!(record_frame_interval(&mut monitor, Duration::from_millis(40), 6_000).is_some());
        assert!(!monitor.is_performance_mode_enabled());
    }

    #[test]
    fn responsive_layout_keeps_search_bar_fixed_width_and_adapts_small_windows() {
        let desktop = compute_responsive_layout(1200.0, true);
        let unmax = compute_responsive_layout(900.0, true);
        let tablet = compute_responsive_layout(780.0, false);

        assert_eq!(desktop.search_bar_width, SEARCH_BAR_FIXED_WIDTH);
        assert_eq!(unmax.search_bar_width, SEARCH_BAR_FIXED_WIDTH);
        assert_eq!(tablet.search_bar_width, SEARCH_BAR_FIXED_WIDTH);
        assert!(desktop.show_brand && unmax.show_brand && tablet.show_brand);

        assert!(desktop.show_library_sidebar);
        assert!(unmax.show_library_sidebar);
        assert!(!tablet.show_library_sidebar);

        let compact = compute_responsive_layout(MIN_WINDOW_WIDTH, true);
        assert!(!compact.show_library_sidebar);
        assert!(compact.show_queue_sidebar);
        assert!(compact.queue_sidebar_fill);
        assert!(!compact.show_stage);
        assert!(!compact.show_player_volume_slider);
        assert!(compact.search_bar_width >= 140.0);
    }

    #[test]
    fn responsive_layout_handles_extreme_and_non_finite_widths() {
        for bad in [0.0, -500.0, f32::NAN, f32::INFINITY, 100_000.0] {
            let layout = compute_responsive_layout(bad, true);
            assert!(layout.search_bar_width.is_finite());
            assert!(layout.search_bar_width >= 140.0);
            assert!(layout.player_left_width.is_finite());
            assert!(layout.player_right_width.is_finite());
        }
        assert_eq!(truncate_label("Hello", 0), "");
    }
}
