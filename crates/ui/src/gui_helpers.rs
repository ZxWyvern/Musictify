//! Pure formatting, time, and queue-shuffling helpers for `rustune-gui`.

use std::time::{SystemTime, UNIX_EPOCH};

use rustune_core::normalizer::split_artists;
use rustune_core::{PlayEvent, Track};
use rustune_stats::{smart_shuffle, SmartShuffleConfig};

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
}
