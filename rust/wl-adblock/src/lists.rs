//! Filter list lifecycle: staleness policy for list refreshes.
//!
//! Pure logic — the actual fetching happens browser-side (necko), where
//! list downloads can reuse the browser's cache and network stack.

/// Refresh cadence for bundled filter lists (matches Waterfox's 7-day cycle).
pub const DEFAULT_LIST_TTL_SECS: u64 = 7 * 24 * 3600;

/// Is this list due for a refresh? `None` last-updated (never fetched) is
/// immediately stale.
pub fn is_stale(last_updated_unix: Option<u64>, now_unix: u64, ttl_secs: u64) -> bool {
    match last_updated_unix {
        None => true,
        Some(t) => now_unix.saturating_sub(t) >= ttl_secs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_fetched_is_stale() {
        assert!(is_stale(None, 1000, 60));
    }

    #[test]
    fn fresh_within_ttl() {
        assert!(!is_stale(Some(1000), 1000 + 59, 60));
    }

    #[test]
    fn stale_after_ttl() {
        assert!(is_stale(Some(1000), 1000 + 60, 60));
    }

    #[test]
    fn clock_skew_never_panics() {
        // last_updated in the "future" (skewed clock) — not stale.
        assert!(!is_stale(Some(2000), 1000, 60));
    }
}
