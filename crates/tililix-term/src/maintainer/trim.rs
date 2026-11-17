//! Gives freed history memory back to the system after a clear.
//!
//! glibc keeps freed pages resident, so a cleared scrollback would stay in
//! the process's RSS. The maintainer sees every pane's history shrink and asks
//! here for a trim; one trim serves the whole process, so requests are spaced.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

/// Stored history must drop by more than this between two probes to ask.
pub(super) const DROP_BYTES: usize = 64 << 20;

/// Least time between two trims, process-wide.
const PERIOD_MS: u64 = 10_000;

/// When the last trim ran, in milliseconds since the first request plus one
/// period, so a real time is never 0; 0 until one ran.
static LAST: AtomicU64 = AtomicU64::new(0);

/// Trims the heap unless one ran within the period, whichever pane asks; true
/// if it did. The caller must not hold the terminal lock.
pub(super) fn request_trim() -> bool {
    static START: OnceLock<Instant> = OnceLock::new();
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64 + PERIOD_MS;
    let ran = claim(&LAST, now);
    if ran {
        tililix_pty::trim_heap();
    }
    ran
}

/// Takes the slot in `last` for `now` unless it was taken less than a period
/// ago; true if taken. Of racing callers one wins.
fn claim(last: &AtomicU64, now: u64) -> bool {
    let before = last.load(Ordering::Acquire);
    (before == 0 || now.saturating_sub(before) >= PERIOD_MS)
        && last
            .compare_exchange(before, now, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trim_runs_once_per_period() {
        let last = AtomicU64::new(0);
        assert!(claim(&last, PERIOD_MS), "the first request runs");
        assert!(!claim(&last, PERIOD_MS + 9_999), "inside the period");
        assert!(claim(&last, 2 * PERIOD_MS), "a period later");
    }
}
