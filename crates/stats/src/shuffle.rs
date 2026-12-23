use std::collections::{HashMap, VecDeque};

use rustune_core::{PlayEvent, Track};

/// Configuration for deterministic Smart Shuffle (PRD F-24, F-25, F-26).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmartShuffleConfig {
    /// Minimum number of tracks separating the same primary artist when feasible.
    pub min_artist_separation: usize,
    /// Time window during which recently played tracks receive a weight penalty.
    pub recency_window_ms: u64,
    /// Listening duration below which an uncompleted play counts as a skip.
    pub skip_threshold_ms: u64,
}

impl Default for SmartShuffleConfig {
    fn default() -> Self {
        Self {
            min_artist_separation: 3,
            recency_window_ms: 86_400_000, // 24h
            skip_threshold_ms: 30_000,
        }
    }
}

/// Lightweight deterministic PRNG (`xorshift64*`) requiring zero external crates.
struct XorShift64 {
    state: u64,
}

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn next_f64(&mut self) -> f64 {
        let upper = self.next_u64() >> 11;
        (upper as f64) / ((1u64 << 53) as f64)
    }
}

/// Produces a deterministic smart-shuffled track order respecting:
/// - **Artist separation** (`min_artist_separation`, best-effort fallback when pool is too small)
/// - **Recency penalty** (tracks played within `recency_window_ms` are deprioritized)
/// - **Skip-aware weighting** (tracks frequently skipped below `skip_threshold_ms` are penalized)
pub fn smart_shuffle(
    tracks: &[Track],
    events: &[PlayEvent],
    now_ms: i64,
    seed: u64,
    config: SmartShuffleConfig,
) -> Vec<Track> {
    if tracks.len() <= 1 {
        return tracks.to_vec();
    }

    let mut recent_plays: HashMap<&str, u32> = HashMap::new();
    let mut skip_counts: HashMap<&str, u32> = HashMap::new();

    for ev in events {
        let age = now_ms.saturating_sub(ev.started_at_ms);
        if age >= 0 && (age as u64) <= config.recency_window_ms {
            *recent_plays.entry(ev.track_id.as_str()).or_insert(0) += 1;
        }
        if ev.skipped || (!ev.completed && ev.listened_ms < config.skip_threshold_ms) {
            *skip_counts.entry(ev.track_id.as_str()).or_insert(0) += 1;
        }
    }

    let mut rng = XorShift64::new(seed);
    let mut remaining: Vec<(Track, f64)> = tracks
        .iter()
        .map(|track| {
            let recency = *recent_plays.get(track.id.as_str()).unwrap_or(&0) as f64;
            let skips = *skip_counts.get(track.id.as_str()).unwrap_or(&0) as f64;
            // Lower weight for recently played or repeatedly skipped tracks.
            let weight = 1.0 / (1.0 + 1.5 * recency + 0.75 * skips);
            (track.clone(), weight)
        })
        .collect();

    let mut result = Vec::with_capacity(remaining.len());
    let mut recent_artists: VecDeque<String> =
        VecDeque::with_capacity(config.min_artist_separation);

    while !remaining.is_empty() {
        let allowed_indices: Vec<usize> = remaining
            .iter()
            .enumerate()
            .filter(|(_, (track, _))| {
                if config.min_artist_separation == 0 {
                    return true;
                }
                let key = primary_artist_key(track);
                !recent_artists.iter().any(|a| a == &key)
            })
            .map(|(idx, _)| idx)
            .collect();

        let candidates: Vec<usize> = if allowed_indices.is_empty() {
            (0..remaining.len()).collect()
        } else {
            allowed_indices
        };

        let total_weight: f64 = candidates.iter().map(|&idx| remaining[idx].1).sum();
        let mut target = rng.next_f64() * total_weight;
        let mut chosen_idx = candidates[0];
        for &idx in &candidates {
            let w = remaining[idx].1;
            if target <= w {
                chosen_idx = idx;
                break;
            }
            target -= w;
        }

        let (chosen_track, _) = remaining.swap_remove(chosen_idx);
        if config.min_artist_separation > 0 {
            if recent_artists.len() == config.min_artist_separation {
                recent_artists.pop_front();
            }
            recent_artists.push_back(primary_artist_key(&chosen_track));
        }
        result.push(chosen_track);
    }

    result
}

fn primary_artist_key(track: &Track) -> String {
    track
        .artists
        .first()
        .unwrap_or(&track.artist)
        .trim()
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_track(id: &str, artist: &str) -> Track {
        Track {
            id: id.to_string(),
            title: format!("Song {id}"),
            artist: artist.to_string(),
            artists: vec![artist.to_string()],
            album: None,
            genre: None,
            file_path: format!("{id}.flac"),
            duration_ms: 180_000,
            file_size_bytes: 1_000,
            modified_at_ms: 0,
            format: "flac".to_string(),
            content_hash: None,
            added_at_ms: 0,
        }
    }

    #[test]
    fn shuffle_is_deterministic_for_same_seed() {
        let tracks = vec![
            make_track("1", "A"),
            make_track("2", "B"),
            make_track("3", "C"),
            make_track("4", "D"),
            make_track("5", "A"),
        ];
        let a = smart_shuffle(&tracks, &[], 1_000_000, 42, SmartShuffleConfig::default());
        let b = smart_shuffle(&tracks, &[], 1_000_000, 42, SmartShuffleConfig::default());
        assert_eq!(a, b);
        assert_eq!(a.len(), tracks.len());
    }

    #[test]
    fn enforces_artist_separation_when_feasible() {
        let tracks = vec![
            make_track("a1", "Alpha"),
            make_track("a2", "Alpha"),
            make_track("b1", "Beta"),
            make_track("b2", "Beta"),
            make_track("c1", "Gamma"),
            make_track("c2", "Gamma"),
            make_track("d1", "Delta"),
            make_track("d2", "Delta"),
        ];
        let cfg = SmartShuffleConfig {
            min_artist_separation: 3,
            ..Default::default()
        };
        let shuffled = smart_shuffle(&tracks, &[], 1_000_000, 7, cfg);
        for i in 0..shuffled.len() {
            for j in (i + 1)..shuffled.len().min(i + 1 + cfg.min_artist_separation) {
                assert_ne!(
                    shuffled[i].artist, shuffled[j].artist,
                    "artist repeated too soon at positions {i} and {j}"
                );
            }
        }
    }

    #[test]
    fn penalizes_recently_played_and_skipped_tracks() {
        let now = 10_000_000;
        let tracks = vec![
            make_track("fresh", "Artist A"),
            make_track("stale", "Artist B"),
        ];
        let events = vec![
            PlayEvent {
                id: "e1".into(),
                track_id: "stale".into(),
                artist: "Artist B".into(),
                started_at_ms: now - 1_000,
                listened_ms: 5_000,
                duration_ms: 180_000,
                completed: false,
                skipped: true,
            },
            PlayEvent {
                id: "e2".into(),
                track_id: "stale".into(),
                artist: "Artist B".into(),
                started_at_ms: now - 2_000,
                listened_ms: 5_000,
                duration_ms: 180_000,
                completed: false,
                skipped: true,
            },
        ];

        let mut fresh_first = 0;
        for seed in 1..=100 {
            let out = smart_shuffle(&tracks, &events, now, seed, SmartShuffleConfig::default());
            if out[0].id == "fresh" {
                fresh_first += 1;
            }
        }
        assert!(
            fresh_first > 60,
            "expected fresh track to win most draws, got {fresh_first}/100"
        );
    }
}
