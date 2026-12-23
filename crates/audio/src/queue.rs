//! Playback queue manager supporting Play Next, Add to Queue, reordering,
//! item removal, and `RepeatMode::{Off, All, One}`.

use rustune_core::model::{RepeatMode, Track};

/// Stateful playback queue with deterministic cursor management.
#[derive(Debug, Clone)]
pub struct QueueManager {
    items: Vec<Track>,
    current_index: Option<usize>,
    repeat_mode: RepeatMode,
}

impl Default for QueueManager {
    fn default() -> Self {
        Self::new()
    }
}

impl QueueManager {
    /// Creates an empty queue with `RepeatMode::Off`.
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            current_index: None,
            repeat_mode: RepeatMode::Off,
        }
    }

    /// Replaces the entire queue and positions the cursor at index 0 if non-empty.
    pub fn set_queue(&mut self, tracks: Vec<Track>) {
        self.current_index = if tracks.is_empty() { None } else { Some(0) };
        self.items = tracks;
    }

    /// Appends a track to the end of the queue.
    pub fn add_to_queue(&mut self, track: Track) {
        self.items.push(track);
        if self.current_index.is_none() {
            self.current_index = Some(0);
        }
    }

    /// Inserts a track immediately after the currently active track.
    ///
    /// If the queue is empty, the track becomes index 0 and the current track.
    pub fn play_next(&mut self, track: Track) {
        match self.current_index {
            Some(idx) if idx < self.items.len() => {
                self.items.insert(idx + 1, track);
            }
            _ => {
                self.items.insert(0, track);
                self.current_index = Some(0);
            }
        }
    }

    /// Moves the track at `from` to index `to`, preserving which track is current.
    ///
    /// Returns `false` if either index is out of bounds.
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from >= self.items.len() || to >= self.items.len() {
            return false;
        }
        if from == to {
            return true;
        }

        let item = self.items.remove(from);
        self.items.insert(to, item);

        if let Some(current) = self.current_index {
            self.current_index = Some(if current == from {
                to
            } else if from < current && to >= current {
                current - 1
            } else if from > current && to <= current {
                current + 1
            } else {
                current
            });
        }
        true
    }

    /// Removes the track at `index` and returns it, adjusting the cursor.
    pub fn remove(&mut self, index: usize) -> Option<Track> {
        if index >= self.items.len() {
            return None;
        }
        let removed = self.items.remove(index);
        self.current_index = if self.items.is_empty() {
            None
        } else {
            match self.current_index {
                Some(current) if index < current => Some(current - 1),
                Some(current) if current >= self.items.len() => Some(self.items.len() - 1),
                other => other,
            }
        };
        Some(removed)
    }

    /// Advances to the next track according to the active `RepeatMode`.
    ///
    /// Named `next()` as part of the playback queue API paired with `previous()`.
    #[expect(
        clippy::should_implement_trait,
        reason = "PlaybackQueue::next is paired with previous() and is not an Iterator"
    )]
    pub fn next(&mut self) -> Option<&Track> {
        if self.items.is_empty() {
            return None;
        }
        let current = self.current_index.unwrap_or(0);
        let next_idx = match self.repeat_mode {
            RepeatMode::One => current,
            RepeatMode::All => (current + 1) % self.items.len(),
            RepeatMode::Off => {
                if current + 1 < self.items.len() {
                    current + 1
                } else {
                    return None;
                }
            }
        };
        self.current_index = Some(next_idx);
        self.items.get(next_idx)
    }

    /// Moves to the previous track according to the active `RepeatMode`.
    pub fn previous(&mut self) -> Option<&Track> {
        if self.items.is_empty() {
            return None;
        }
        let current = self.current_index.unwrap_or(0);
        let prev_idx = match self.repeat_mode {
            RepeatMode::One => current,
            RepeatMode::All => {
                if current == 0 {
                    self.items.len() - 1
                } else {
                    current - 1
                }
            }
            RepeatMode::Off => {
                if current > 0 {
                    current - 1
                } else {
                    return None;
                }
            }
        };
        self.current_index = Some(prev_idx);
        self.items.get(prev_idx)
    }

    /// Returns the currently active track, if any.
    pub fn current(&self) -> Option<&Track> {
        self.current_index.and_then(|idx| self.items.get(idx))
    }

    /// Returns the index of the currently active track.
    pub fn current_index(&self) -> Option<usize> {
        self.current_index
    }

    /// Returns all queued tracks in playback order.
    pub fn items(&self) -> &[Track] {
        &self.items
    }

    /// Number of tracks in the queue.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns `true` if the queue contains no tracks.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Active repeat mode.
    pub fn repeat_mode(&self) -> RepeatMode {
        self.repeat_mode
    }

    /// Sets the repeat mode.
    pub fn set_repeat_mode(&mut self, mode: RepeatMode) {
        self.repeat_mode = mode;
    }

    /// Clears the queue and resets the cursor.
    pub fn clear(&mut self) {
        self.items.clear();
        self.current_index = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(id: &str, title: &str) -> Track {
        Track {
            id: id.to_string(),
            title: title.to_string(),
            artist: "Test Artist".to_string(),
            artists: vec!["Test Artist".to_string()],
            album: None,
            genre: None,
            file_path: format!("{id}.opus"),
            duration_ms: 180_000,
            file_size_bytes: 0,
            modified_at_ms: 0,
            format: "opus".to_string(),
            content_hash: None,
            added_at_ms: 0,
        }
    }

    #[test]
    fn play_next_and_add_to_queue() {
        let mut q = QueueManager::new();
        q.add_to_queue(sample_track("1", "First"));
        q.add_to_queue(sample_track("2", "Second"));
        q.play_next(sample_track("3", "Urgent"));

        let ids: Vec<&str> = q.items().iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["1", "3", "2"]);
        assert_eq!(q.current().map(|t| t.id.as_str()), Some("1"));
        assert_eq!(q.next().map(|t| t.id.as_str()), Some("3"));
    }

    #[test]
    fn move_item_preserves_current_track() {
        let mut q = QueueManager::new();
        q.set_queue(vec![
            sample_track("a", "A"),
            sample_track("b", "B"),
            sample_track("c", "C"),
        ]);
        assert_eq!(q.next().map(|t| t.id.as_str()), Some("b")); // current index = 1 ("b")

        assert!(q.move_item(0, 2)); // [b, c, a]
        assert_eq!(q.current_index(), Some(0));
        assert_eq!(q.current().map(|t| t.id.as_str()), Some("b"));

        assert!(q.move_item(0, 2)); // [c, a, b]
        assert_eq!(q.current_index(), Some(2));
        assert_eq!(q.current().map(|t| t.id.as_str()), Some("b"));

        assert!(!q.move_item(0, 99));
    }

    #[test]
    fn remove_adjusts_cursor() {
        let mut q = QueueManager::new();
        q.set_queue(vec![
            sample_track("a", "A"),
            sample_track("b", "B"),
            sample_track("c", "C"),
        ]);
        q.next(); // current = "b" (1)
        assert_eq!(q.remove(0).map(|t| t.id), Some("a".to_string()));
        assert_eq!(q.current_index(), Some(0));
        assert_eq!(q.current().map(|t| t.id.as_str()), Some("b"));
    }

    #[test]
    fn repeat_modes_work() {
        let mut q = QueueManager::new();
        q.set_queue(vec![sample_track("1", "One"), sample_track("2", "Two")]);

        // RepeatMode::Off
        assert_eq!(q.previous().map(|t| t.id.as_str()), None);
        assert_eq!(q.next().map(|t| t.id.as_str()), Some("2"));
        assert_eq!(q.next().map(|t| t.id.as_str()), None);

        // RepeatMode::All
        q.set_repeat_mode(RepeatMode::All);
        assert_eq!(q.next().map(|t| t.id.as_str()), Some("1"));
        assert_eq!(q.previous().map(|t| t.id.as_str()), Some("2"));

        // RepeatMode::One
        q.set_repeat_mode(RepeatMode::One);
        assert_eq!(q.next().map(|t| t.id.as_str()), Some("2"));
        assert_eq!(q.previous().map(|t| t.id.as_str()), Some("2"));
    }

    #[test]
    fn empty_queue_and_last_item_removal_edge_cases() {
        let mut q = QueueManager::new();
        assert!(q.is_empty());
        assert_eq!(q.len(), 0);
        assert_eq!(q.current(), None);
        assert_eq!(q.next(), None);
        assert_eq!(q.previous(), None);
        assert_eq!(q.remove(0), None);
        assert!(!q.move_item(0, 0));

        q.play_next(sample_track("only", "Only"));
        assert_eq!(q.len(), 1);
        assert_eq!(q.current_index(), Some(0));
        assert_eq!(q.remove(0).map(|t| t.id), Some("only".to_string()));
        assert!(q.is_empty());
        assert_eq!(q.current_index(), None);
    }
}
