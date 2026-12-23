use std::collections::HashMap;

use rustune_core::PlayEvent;

use crate::scrobble::is_valid_scrobble;

const DAY_MS: i64 = 86_400_000;
const WEEK_MS: i64 = 7 * DAY_MS;
const MONTH_MS: i64 = 30 * DAY_MS;
const YEAR_MS: i64 = 365 * DAY_MS;

/// Aggregated listening duration and play count for a single time window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PeriodStats {
    pub listened_ms: u64,
    pub play_count: u64,
}

/// Listening statistics across standard time horizons.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListeningSummary {
    pub today: PeriodStats,
    pub last_7d: PeriodStats,
    pub last_30d: PeriodStats,
    pub last_year: PeriodStats,
    pub all_time: PeriodStats,
}

/// Aggregated play count and listen time for a single track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackPlayCount {
    pub track_id: String,
    pub artist: String,
    pub play_count: u64,
    pub total_listened_ms: u64,
}

/// Computes listening summary statistics relative to `now_ms`.
///
/// Only valid scrobbles (per [`is_valid_scrobble`]) increment `play_count`;
/// `listened_ms` accumulates all listening time within each window. Events with
/// negative timestamps or timestamps after `now_ms` are ignored.
pub fn compute_summary(events: &[PlayEvent], now_ms: i64) -> ListeningSummary {
    let mut summary = ListeningSummary::default();
    if now_ms < 0 {
        return summary;
    }

    for ev in events {
        if ev.started_at_ms < 0 || ev.started_at_ms > now_ms {
            continue;
        }
        let age_ms = now_ms - ev.started_at_ms;
        let valid_scrobble = u64::from(is_valid_scrobble(ev.listened_ms, ev.duration_ms));

        summary.all_time.listened_ms = summary.all_time.listened_ms.saturating_add(ev.listened_ms);
        summary.all_time.play_count = summary.all_time.play_count.saturating_add(valid_scrobble);

        if age_ms <= YEAR_MS {
            summary.last_year.listened_ms =
                summary.last_year.listened_ms.saturating_add(ev.listened_ms);
            summary.last_year.play_count =
                summary.last_year.play_count.saturating_add(valid_scrobble);
        }
        if age_ms <= MONTH_MS {
            summary.last_30d.listened_ms =
                summary.last_30d.listened_ms.saturating_add(ev.listened_ms);
            summary.last_30d.play_count =
                summary.last_30d.play_count.saturating_add(valid_scrobble);
        }
        if age_ms <= WEEK_MS {
            summary.last_7d.listened_ms =
                summary.last_7d.listened_ms.saturating_add(ev.listened_ms);
            summary.last_7d.play_count = summary.last_7d.play_count.saturating_add(valid_scrobble);
        }
        if age_ms <= DAY_MS {
            summary.today.listened_ms = summary.today.listened_ms.saturating_add(ev.listened_ms);
            summary.today.play_count = summary.today.play_count.saturating_add(valid_scrobble);
        }
    }

    summary
}

/// Returns up to `limit` most-played tracks, ordered by valid play count descending,
/// then total listened milliseconds descending, then track id ascending.
pub fn top_tracks(events: &[PlayEvent], limit: usize) -> Vec<TrackPlayCount> {
    if limit == 0 {
        return Vec::new();
    }

    let mut by_track: HashMap<&str, TrackPlayCount> = HashMap::new();
    for ev in events {
        let valid_scrobble = u64::from(is_valid_scrobble(ev.listened_ms, ev.duration_ms));
        let entry = by_track
            .entry(ev.track_id.as_str())
            .or_insert_with(|| TrackPlayCount {
                track_id: ev.track_id.clone(),
                artist: ev.artist.clone(),
                play_count: 0,
                total_listened_ms: 0,
            });
        entry.play_count = entry.play_count.saturating_add(valid_scrobble);
        entry.total_listened_ms = entry.total_listened_ms.saturating_add(ev.listened_ms);
    }

    let mut ranked: Vec<TrackPlayCount> = by_track.into_values().collect();
    ranked.sort_by(|a, b| {
        b.play_count
            .cmp(&a.play_count)
            .then_with(|| b.total_listened_ms.cmp(&a.total_listened_ms))
            .then_with(|| a.track_id.cmp(&b.track_id))
    });
    ranked.truncate(limit);
    ranked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, track_id: &str, started_at_ms: i64, listened_ms: u64) -> PlayEvent {
        PlayEvent {
            id: id.to_string(),
            track_id: track_id.to_string(),
            artist: "Artist".to_string(),
            started_at_ms,
            listened_ms,
            duration_ms: 180_000,
            completed: listened_ms >= 180_000,
            skipped: listened_ms < 30_000,
        }
    }

    #[test]
    fn computes_summary_across_horizons() {
        let now = 400 * DAY_MS;
        let events = vec![
            event("1", "t1", now - 1_000, 60_000),         // today
            event("2", "t1", now - 3 * DAY_MS, 10_000),    // 7d, skip (not scrobble)
            event("3", "t2", now - 20 * DAY_MS, 120_000),  // 30d
            event("4", "t3", now - 100 * DAY_MS, 180_000), // year
            event("5", "t4", now - 390 * DAY_MS, 200_000), // all_time only
        ];

        let s = compute_summary(&events, now);
        assert_eq!(s.today.play_count, 1);
        assert_eq!(s.today.listened_ms, 60_000);
        assert_eq!(s.last_7d.play_count, 1);
        assert_eq!(s.last_7d.listened_ms, 70_000);
        assert_eq!(s.last_30d.play_count, 2);
        assert_eq!(s.last_year.play_count, 3);
        assert_eq!(s.all_time.play_count, 4);
        assert_eq!(s.all_time.listened_ms, 570_000);
    }

    #[test]
    fn ranks_top_tracks_by_scrobble_count_then_time() {
        let events = vec![
            event("1", "a", 1, 60_000),
            event("2", "b", 2, 60_000),
            event("3", "b", 3, 60_000),
            event("4", "c", 4, 150_000),
        ];

        let top = top_tracks(&events, 2);
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].track_id, "b");
        assert_eq!(top[0].play_count, 2);
        assert_eq!(top[1].track_id, "c");
        assert_eq!(top[1].total_listened_ms, 150_000);
    }

    #[test]
    fn summary_ignores_pre_epoch_and_future_timestamps() {
        let now = 10 * DAY_MS;
        let events = vec![
            event("neg", "t1", -1, 60_000),
            event("min", "t1", i64::MIN, 60_000),
            event("future", "t1", now + 1, 60_000),
            event("valid", "t2", now - 1_000, 45_000),
        ];

        let s = compute_summary(&events, now);
        assert_eq!(s.all_time.play_count, 1);
        assert_eq!(s.all_time.listened_ms, 45_000);

        // Negative `now_ms` and far-future `i64::MAX` do not panic or wrap.
        assert_eq!(compute_summary(&events, -1), ListeningSummary::default());
        let far = compute_summary(&events, i64::MAX);
        assert_eq!(far.all_time.play_count, 2);
        assert_eq!(far.today.play_count, 0);
    }
}
