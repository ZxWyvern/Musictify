/// Determines whether a playback event qualifies as a valid scrobble.
///
/// A play counts when the user listened for at least 30 seconds (`30_000` ms)
/// OR listened to strictly more than half of the track's total duration.
pub fn is_valid_scrobble(listened_ms: u64, duration_ms: u64) -> bool {
    if listened_ms >= 30_000 {
        return true;
    }
    if duration_ms == 0 {
        return false;
    }
    listened_ms.saturating_mul(2) > duration_ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_thirty_seconds_or_more() {
        assert!(is_valid_scrobble(30_000, 240_000));
        assert!(is_valid_scrobble(45_000, 240_000));
    }

    #[test]
    fn counts_over_half_for_short_tracks() {
        assert!(is_valid_scrobble(10_001, 20_000));
        assert!(!is_valid_scrobble(10_000, 20_000));
        assert!(!is_valid_scrobble(5_000, 0));
    }

    #[test]
    fn rejects_quick_skips() {
        assert!(!is_valid_scrobble(12_000, 180_000));
    }
}
