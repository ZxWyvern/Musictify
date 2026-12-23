use std::collections::BTreeSet;

use rustune_core::PlayEvent;

use crate::scrobble::is_valid_scrobble;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;

/// 24-hour UTC listening clock and daily streak analytics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListeningPatterns {
    /// Valid scrobble counts indexed by UTC hour (`0..24`).
    pub hourly_plays: [u64; 24],
    /// Valid scrobble listening time in milliseconds indexed by UTC hour (`0..24`).
    pub hourly_listened_ms: [u64; 24],
    /// UTC hour with the highest play count (ties resolve to the lowest hour), or `None` if no valid scrobbles.
    pub peak_hour_utc: Option<usize>,
    /// Consecutive UTC calendar days ending on `now_ms`'s day or yesterday with at least one valid scrobble.
    pub current_streak_days: u32,
    /// Longest run of consecutive UTC calendar days with at least one valid scrobble.
    pub longest_streak_days: u32,
}

/// Computes 24-hour UTC listening patterns and daily streaks relative to `now_ms`.
///
/// Only events that pass [`is_valid_scrobble`] and have `0 <= started_at_ms <= now_ms`
/// are counted toward the histogram and streaks.
pub fn compute_patterns(events: &[PlayEvent], now_ms: i64) -> ListeningPatterns {
    if now_ms < 0 {
        return ListeningPatterns::default();
    }

    let mut hourly_plays = [0u64; 24];
    let mut hourly_listened_ms = [0u64; 24];
    let mut active_days = BTreeSet::new();

    for ev in events {
        if ev.started_at_ms < 0 || ev.started_at_ms > now_ms {
            continue;
        }
        if !is_valid_scrobble(ev.listened_ms, ev.duration_ms) {
            continue;
        }

        let day = ev.started_at_ms / DAY_MS;
        let hour = ((ev.started_at_ms % DAY_MS) / HOUR_MS) as usize;

        hourly_plays[hour] = hourly_plays[hour].saturating_add(1);
        hourly_listened_ms[hour] = hourly_listened_ms[hour].saturating_add(ev.listened_ms);
        active_days.insert(day);
    }

    let mut peak_hour_utc = None;
    let mut peak_plays = 0u64;
    for (hour, &plays) in hourly_plays.iter().enumerate() {
        if plays > peak_plays {
            peak_plays = plays;
            peak_hour_utc = Some(hour);
        }
    }

    let mut longest_streak_days = 0u32;
    let mut run = 0u32;
    let mut prev_day: Option<i64> = None;
    for &day in &active_days {
        if prev_day.is_some_and(|p| day == p + 1) {
            run = run.saturating_add(1);
        } else {
            run = 1;
        }
        if run > longest_streak_days {
            longest_streak_days = run;
        }
        prev_day = Some(day);
    }

    let today = now_ms / DAY_MS;
    let start_day = if active_days.contains(&today) {
        Some(today)
    } else if today > 0 && active_days.contains(&(today - 1)) {
        Some(today - 1)
    } else {
        None
    };

    let current_streak_days = if let Some(mut day) = start_day {
        let mut streak = 0u32;
        while active_days.contains(&day) {
            streak = streak.saturating_add(1);
            if day == 0 {
                break;
            }
            day -= 1;
        }
        streak
    } else {
        0
    };

    ListeningPatterns {
        hourly_plays,
        hourly_listened_ms,
        peak_hour_utc,
        current_streak_days,
        longest_streak_days,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, started_at_ms: i64, listened_ms: u64, duration_ms: u64) -> PlayEvent {
        PlayEvent {
            id: id.to_string(),
            track_id: format!("t-{id}"),
            artist: "Artist".to_string(),
            started_at_ms,
            listened_ms,
            duration_ms,
            completed: listened_ms >= duration_ms && duration_ms > 0,
            skipped: listened_ms < 30_000,
        }
    }

    #[test]
    fn empty_events_return_default_patterns() {
        let patterns = compute_patterns(&[], 10 * DAY_MS);
        assert_eq!(patterns, ListeningPatterns::default());
        assert_eq!(patterns.peak_hour_utc, None);
        assert_eq!(patterns.current_streak_days, 0);
        assert_eq!(patterns.longest_streak_days, 0);
    }

    #[test]
    fn builds_hourly_histogram_and_breaks_ties_to_lowest_hour() {
        let day = 20 * DAY_MS;
        let now = day + 23 * HOUR_MS;
        let events = vec![
            event("1", day + 14 * HOUR_MS + 1_000, 60_000, 180_000),
            event("2", day + 14 * HOUR_MS + 2_000, 90_000, 180_000),
            event("3", day + 9 * HOUR_MS, 45_000, 180_000),
            event("4", day + 9 * HOUR_MS + 5_000, 30_000, 180_000),
            event("5", day + 20 * HOUR_MS, 120_000, 180_000),
        ];

        let patterns = compute_patterns(&events, now);
        assert_eq!(patterns.hourly_plays[9], 2);
        assert_eq!(patterns.hourly_listened_ms[9], 75_000);
        assert_eq!(patterns.hourly_plays[14], 2);
        assert_eq!(patterns.hourly_listened_ms[14], 150_000);
        assert_eq!(patterns.hourly_plays[20], 1);
        assert_eq!(patterns.hourly_listened_ms[20], 120_000);
        // Tie between hour 9 and hour 14 resolves to lowest hour (9).
        assert_eq!(patterns.peak_hour_utc, Some(9));
    }

    #[test]
    fn counts_consecutive_daily_streak_ending_today() {
        let today = 100 * DAY_MS;
        let now = today + 12 * HOUR_MS;
        let events = vec![
            event("1", today - 3 * DAY_MS + HOUR_MS, 60_000, 180_000),
            event("2", today - 2 * DAY_MS + HOUR_MS, 60_000, 180_000),
            event("3", today - DAY_MS + HOUR_MS, 60_000, 180_000),
            event("4", today + HOUR_MS, 60_000, 180_000),
            // Duplicate day should not inflate streak.
            event("5", today + 2 * HOUR_MS, 60_000, 180_000),
        ];

        let patterns = compute_patterns(&events, now);
        assert_eq!(patterns.current_streak_days, 4);
        assert_eq!(patterns.longest_streak_days, 4);
    }

    #[test]
    fn gap_resets_current_streak_but_preserves_longest() {
        let today = 100 * DAY_MS;
        let now = today + 12 * HOUR_MS;
        let events = vec![
            // Older 3-day streak
            event("1", today - 10 * DAY_MS + HOUR_MS, 60_000, 180_000),
            event("2", today - 9 * DAY_MS + HOUR_MS, 60_000, 180_000),
            event("3", today - 8 * DAY_MS + HOUR_MS, 60_000, 180_000),
            // Gap of several days, then 1 day today
            event("4", today + HOUR_MS, 60_000, 180_000),
        ];

        let patterns = compute_patterns(&events, now);
        assert_eq!(patterns.current_streak_days, 1);
        assert_eq!(patterns.longest_streak_days, 3);
    }

    #[test]
    fn keeps_active_streak_ending_yesterday() {
        let today = 100 * DAY_MS;
        let now = today + 2 * HOUR_MS;
        let events = vec![
            event("1", today - 3 * DAY_MS + HOUR_MS, 60_000, 180_000),
            event("2", today - 2 * DAY_MS + HOUR_MS, 60_000, 180_000),
            event("3", today - DAY_MS + HOUR_MS, 60_000, 180_000),
        ];

        let patterns = compute_patterns(&events, now);
        assert_eq!(patterns.current_streak_days, 3);
        assert_eq!(patterns.longest_streak_days, 3);
    }

    #[test]
    fn ignores_invalid_short_skips_and_out_of_range_timestamps() {
        let today = 50 * DAY_MS;
        let now = today + 10 * HOUR_MS;
        let events = vec![
            // Short skip: 10s of 180s
            event("1", today + HOUR_MS, 10_000, 180_000),
            // Negative timestamp
            event("2", -5_000, 60_000, 180_000),
            // Future timestamp (after now_ms)
            event("3", now + 1, 60_000, 180_000),
            // Valid scrobble yesterday
            event("4", today - DAY_MS + 5 * HOUR_MS, 30_000, 180_000),
        ];

        let patterns = compute_patterns(&events, now);
        assert_eq!(patterns.hourly_plays[5], 1);
        assert_eq!(patterns.hourly_listened_ms[5], 30_000);
        assert_eq!(patterns.hourly_plays[1], 0);
        assert_eq!(patterns.hourly_listened_ms[1], 0);
        assert_eq!(patterns.peak_hour_utc, Some(5));
        assert_eq!(patterns.current_streak_days, 1);
        assert_eq!(patterns.longest_streak_days, 1);
    }
}
