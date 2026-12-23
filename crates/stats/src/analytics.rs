//! Extended listening comparison analytics, format breakdowns, and user
//! listening persona computation for Rustune's Stats & Recap views.

use std::collections::{BTreeMap, BTreeSet};

use rustune_core::{PlayEvent, Track};

use crate::patterns::compute_patterns;
use crate::scrobble::is_valid_scrobble;
use crate::summary::compute_summary;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;

/// Valid plays, quick skips, and listening duration for a single UTC calendar day.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DailyActivityBucket {
    /// `0` = today, `1` = yesterday, ..., `13` = 13 days ago.
    pub days_ago: usize,
    pub listened_ms: u64,
    pub valid_plays: u64,
    pub skipped_plays: u64,
}

/// Share of listening within one of four 6-hour/5-hour time-of-day blocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimeOfDayBucket {
    pub label: &'static str,
    pub hour_range: &'static str,
    pub valid_plays: u64,
    pub listened_ms: u64,
}

/// Ranked artist play and duration totals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistPlayCount {
    pub artist: String,
    pub play_count: u64,
    pub total_listened_ms: u64,
}

/// Library format distribution bucket (e.g. `FLAC`, `M4A`, `MP3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatShare {
    pub format: String,
    pub track_count: usize,
}

/// Rich local listening comparison metrics backing charts, KPI cards, and Recap exports.
#[derive(Debug, Clone, PartialEq)]
pub struct ListeningAnalytics {
    /// Ordered oldest-to-newest (`days_ago = 13` down to `0`).
    pub daily_14d: Vec<DailyActivityBucket>,
    pub this_week_ms: u64,
    pub prev_week_ms: u64,
    /// Percentage change between the last 7 days and the preceding 7 days (`None` when `prev_week_ms == 0`).
    pub week_over_week_pct: Option<f32>,
    /// Percentage difference between today and the 7-day daily average (`None` when average is 0).
    pub today_vs_7d_avg_pct: Option<f32>,
    pub completed_or_valid_plays: u64,
    pub partial_plays: u64,
    pub quick_skips: u64,
    pub total_events_recorded: u64,
    pub completion_rate_pct: f32,
    pub skip_rate_pct: f32,
    pub unique_tracks_played: usize,
    pub unique_artists_played: usize,
    pub library_track_count: usize,
    pub library_explored_pct: f32,
    pub avg_track_listened_ms: u64,
    pub time_of_day: [TimeOfDayBucket; 4],
    pub top_artists: Vec<ArtistPlayCount>,
    pub format_shares: Vec<FormatShare>,
    pub persona_title: String,
    pub persona_subtitle: String,
}

/// Computes multi-chart comparison analytics from local `events` and `tracks`.
pub fn compute_listening_analytics(
    events: &[PlayEvent],
    tracks: &[Track],
    now_ms: i64,
) -> ListeningAnalytics {
    let mut daily_14d: Vec<DailyActivityBucket> = (0..14)
        .rev()
        .map(|days_ago| DailyActivityBucket {
            days_ago,
            ..Default::default()
        })
        .collect();

    let today_day = if now_ms >= 0 { now_ms / DAY_MS } else { 0 };
    let mut this_week_ms = 0u64;
    let mut prev_week_ms = 0u64;
    let mut completed_or_valid_plays = 0u64;
    let mut partial_plays = 0u64;
    let mut quick_skips = 0u64;
    let mut total_events_recorded = 0u64;
    let mut total_valid_ms = 0u64;

    let mut played_tracks = BTreeSet::new();
    let mut played_artists = BTreeSet::new();
    let mut artist_totals: BTreeMap<String, (u64, u64)> = BTreeMap::new();

    let mut tod = [
        TimeOfDayBucket {
            label: "Morning",
            hour_range: "05-11",
            valid_plays: 0,
            listened_ms: 0,
        },
        TimeOfDayBucket {
            label: "Afternoon",
            hour_range: "11-17",
            valid_plays: 0,
            listened_ms: 0,
        },
        TimeOfDayBucket {
            label: "Evening",
            hour_range: "17-22",
            valid_plays: 0,
            listened_ms: 0,
        },
        TimeOfDayBucket {
            label: "Night",
            hour_range: "22-05",
            valid_plays: 0,
            listened_ms: 0,
        },
    ];

    for ev in events {
        if now_ms < 0 || ev.started_at_ms < 0 || ev.started_at_ms > now_ms {
            continue;
        }
        total_events_recorded = total_events_recorded.saturating_add(1);
        let age_ms = now_ms - ev.started_at_ms;
        if age_ms <= 7 * DAY_MS {
            this_week_ms = this_week_ms.saturating_add(ev.listened_ms);
        } else if age_ms <= 14 * DAY_MS {
            prev_week_ms = prev_week_ms.saturating_add(ev.listened_ms);
        }

        let valid = is_valid_scrobble(ev.listened_ms, ev.duration_ms);
        let quick_skip = !valid && (ev.skipped || ev.listened_ms < 30_000);
        if valid {
            completed_or_valid_plays = completed_or_valid_plays.saturating_add(1);
            total_valid_ms = total_valid_ms.saturating_add(ev.listened_ms);
            played_tracks.insert(ev.track_id.clone());
            if !ev.artist.trim().is_empty() {
                played_artists.insert(ev.artist.clone());
                let entry = artist_totals.entry(ev.artist.clone()).or_insert((0, 0));
                entry.0 = entry.0.saturating_add(1);
                entry.1 = entry.1.saturating_add(ev.listened_ms);
            }
        } else if quick_skip {
            quick_skips = quick_skips.saturating_add(1);
        } else {
            partial_plays = partial_plays.saturating_add(1);
        }

        let ev_day = ev.started_at_ms / DAY_MS;
        let days_ago = today_day - ev_day;
        if (0..14).contains(&days_ago) {
            let idx = 13 - days_ago as usize;
            let bucket = &mut daily_14d[idx];
            bucket.listened_ms = bucket.listened_ms.saturating_add(ev.listened_ms);
            if valid {
                bucket.valid_plays = bucket.valid_plays.saturating_add(1);
            } else if quick_skip {
                bucket.skipped_plays = bucket.skipped_plays.saturating_add(1);
            }
        }

        if valid {
            let hour = ((ev.started_at_ms % DAY_MS) / HOUR_MS) as usize;
            let tod_idx = match hour {
                5..=10 => 0,
                11..=16 => 1,
                17..=21 => 2,
                _ => 3,
            };
            tod[tod_idx].valid_plays = tod[tod_idx].valid_plays.saturating_add(1);
            tod[tod_idx].listened_ms = tod[tod_idx].listened_ms.saturating_add(ev.listened_ms);
        }
    }

    let summary = compute_summary(events, now_ms);
    let patterns = compute_patterns(events, now_ms);

    let week_over_week_pct = if prev_week_ms > 0 {
        Some(((this_week_ms as f64 - prev_week_ms as f64) / prev_week_ms as f64 * 100.0) as f32)
    } else {
        None
    };

    let daily_7d_avg = this_week_ms as f64 / 7.0;
    let today_vs_7d_avg_pct = if daily_7d_avg > 1.0 {
        Some(((summary.today.listened_ms as f64 - daily_7d_avg) / daily_7d_avg * 100.0) as f32)
    } else {
        None
    };

    let completion_rate_pct = if total_events_recorded > 0 {
        (completed_or_valid_plays as f64 / total_events_recorded as f64 * 100.0) as f32
    } else {
        0.0
    };
    let skip_rate_pct = if total_events_recorded > 0 {
        (quick_skips as f64 / total_events_recorded as f64 * 100.0) as f32
    } else {
        0.0
    };

    let library_track_count = tracks.len();
    let unique_tracks_played = played_tracks.len();
    let unique_artists_played = played_artists.len();
    let library_explored_pct = if library_track_count > 0 {
        let matched = tracks
            .iter()
            .filter(|t| played_tracks.contains(&t.id))
            .count();
        (matched as f64 / library_track_count as f64 * 100.0).min(100.0) as f32
    } else {
        0.0
    };

    let avg_track_listened_ms = total_valid_ms
        .checked_div(completed_or_valid_plays)
        .unwrap_or(0);

    let mut top_artists: Vec<ArtistPlayCount> = artist_totals
        .into_iter()
        .map(
            |(artist, (play_count, total_listened_ms))| ArtistPlayCount {
                artist,
                play_count,
                total_listened_ms,
            },
        )
        .collect();
    top_artists.sort_by(|a, b| {
        b.play_count
            .cmp(&a.play_count)
            .then_with(|| b.total_listened_ms.cmp(&a.total_listened_ms))
            .then_with(|| a.artist.cmp(&b.artist))
    });

    let mut format_counts: BTreeMap<String, usize> = BTreeMap::new();
    for t in tracks {
        let key = if t.format.trim().is_empty() {
            "OTHER".to_string()
        } else {
            t.format.trim().to_ascii_uppercase()
        };
        *format_counts.entry(key).or_insert(0) += 1;
    }
    let mut format_shares: Vec<FormatShare> = format_counts
        .into_iter()
        .map(|(format, track_count)| FormatShare {
            format,
            track_count,
        })
        .collect();
    format_shares.sort_by(|a, b| {
        b.track_count
            .cmp(&a.track_count)
            .then_with(|| a.format.cmp(&b.format))
    });

    let (persona_title, persona_subtitle) = derive_listener_persona(
        total_events_recorded,
        completed_or_valid_plays,
        completion_rate_pct,
        patterns.current_streak_days,
        unique_artists_played,
        &tod,
    );

    ListeningAnalytics {
        daily_14d,
        this_week_ms,
        prev_week_ms,
        week_over_week_pct,
        today_vs_7d_avg_pct,
        completed_or_valid_plays,
        partial_plays,
        quick_skips,
        total_events_recorded,
        completion_rate_pct,
        skip_rate_pct,
        unique_tracks_played,
        unique_artists_played,
        library_track_count,
        library_explored_pct,
        avg_track_listened_ms,
        time_of_day: tod,
        top_artists,
        format_shares,
        persona_title,
        persona_subtitle,
    }
}

fn derive_listener_persona(
    total_events: u64,
    valid_plays: u64,
    completion_pct: f32,
    current_streak: u32,
    unique_artists: usize,
    tod: &[TimeOfDayBucket; 4],
) -> (String, String) {
    if total_events == 0 || valid_plays == 0 {
        return (
            "Fresh Soundstage".to_string(),
            "Press play to unlock your personal listening charts and comparisons.".to_string(),
        );
    }

    let dominant_idx = tod
        .iter()
        .enumerate()
        .max_by_key(|&(_, b)| (b.valid_plays, b.listened_ms))
        .map(|(idx, _)| idx)
        .unwrap_or(1);
    let time_archetype = match dominant_idx {
        0 => "Dawn Listener",
        1 => "Daylight Groover",
        2 => "Golden Hour Curator",
        _ => "Midnight Audiophile",
    };

    let trait_label = if current_streak >= 7 {
        "Streak Keeper"
    } else if completion_pct >= 85.0 && valid_plays >= 5 {
        "Deep Album Listener"
    } else if unique_artists >= 8 {
        "Genre Explorer"
    } else {
        "Focused Selector"
    };

    let subtitle = format!(
        "{:.0}% track completion · {unique_artists} artist(s) spun · {}d active streak",
        completion_pct.round(),
        current_streak
    );
    (format!("{time_archetype} · {trait_label}"), subtitle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, artist: &str, format: &str) -> Track {
        Track {
            id: id.to_string(),
            title: format!("Title {id}"),
            artist: artist.to_string(),
            artists: vec![artist.to_string()],
            album: None,
            genre: None,
            file_path: format!("{id}.{format}"),
            duration_ms: 200_000,
            file_size_bytes: 0,
            modified_at_ms: 0,
            format: format.to_string(),
            content_hash: None,
            added_at_ms: 0,
        }
    }

    fn event(
        id: &str,
        track_id: &str,
        artist: &str,
        started_at_ms: i64,
        listened_ms: u64,
    ) -> PlayEvent {
        PlayEvent {
            id: id.to_string(),
            track_id: track_id.to_string(),
            artist: artist.to_string(),
            started_at_ms,
            listened_ms,
            duration_ms: 200_000,
            completed: listened_ms >= 200_000,
            skipped: listened_ms < 30_000,
        }
    }

    #[test]
    fn computes_week_comparison_completion_coverage_and_format_shares() {
        let now = 40 * DAY_MS + 23 * HOUR_MS;
        let tracks = vec![
            track("t1", "Ado", "flac"),
            track("t2", "Panchiko", "flac"),
            track("t3", "Crayon Case", "m4a"),
            track("t4", "Daft Punk", "mp3"),
        ];
        let events = vec![
            // Prev week (8 days ago): 100s valid
            event("1", "t1", "Ado", now - 8 * DAY_MS, 100_000),
            // This week (today + 2 days ago): 200s valid + 10s skip
            event("2", "t1", "Ado", now - 2 * DAY_MS, 120_000),
            event("3", "t2", "Panchiko", now - HOUR_MS, 80_000),
            event("4", "t3", "Crayon Case", now - 2 * HOUR_MS, 10_000),
        ];

        let analytics = compute_listening_analytics(&events, &tracks, now);
        assert_eq!(analytics.daily_14d.len(), 14);
        assert_eq!(analytics.daily_14d[13].days_ago, 0);
        assert_eq!(analytics.daily_14d[13].valid_plays, 1);
        assert_eq!(analytics.daily_14d[13].skipped_plays, 1);
        assert_eq!(analytics.this_week_ms, 210_000);
        assert_eq!(analytics.prev_week_ms, 100_000);
        assert!(analytics.week_over_week_pct.unwrap() > 100.0);
        assert_eq!(analytics.completed_or_valid_plays, 3);
        assert_eq!(analytics.quick_skips, 1);
        assert!((analytics.completion_rate_pct - 75.0).abs() < 0.01);
        assert!((analytics.library_explored_pct - 50.0).abs() < 0.01);
        assert_eq!(analytics.format_shares[0].format, "FLAC");
        assert_eq!(analytics.format_shares[0].track_count, 2);
        assert_eq!(analytics.top_artists[0].artist, "Ado");
        assert_eq!(analytics.top_artists[0].play_count, 2);
    }
}
