/// Computes an exponential backoff delay in milliseconds, capped at `max_ms`.
///
/// Uses saturating arithmetic so large `attempt` counts never overflow.
pub fn retry_delay_ms(attempt: u32, base_ms: u64, max_ms: u64) -> u64 {
    if max_ms == 0 || base_ms == 0 {
        return 0;
    }
    let multiplier = 1u64.checked_shl(attempt).unwrap_or(u64::MAX);
    base_ms.saturating_mul(multiplier).min(max_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponential_backoff_caps_and_saturates() {
        assert_eq!(retry_delay_ms(0, 500, 10_000), 500);
        assert_eq!(retry_delay_ms(1, 500, 10_000), 1_000);
        assert_eq!(retry_delay_ms(2, 500, 10_000), 2_000);
        assert_eq!(retry_delay_ms(5, 500, 10_000), 10_000);
        assert_eq!(retry_delay_ms(100, 500, 10_000), 10_000);
    }
}
