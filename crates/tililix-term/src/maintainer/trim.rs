//! Gives freed history memory back to the system once the pane is quiet after a clear.
//!
//! glibc keeps freed pages resident, so a cleared scrollback would stay in
//! the process's RSS. The maintainer sees every pane's history shrink, waits for a quiet spell
//! and asks here for a trim; one trim serves the whole process.

use std::time::{Duration, Instant};

/// Stored history must drop by at least this much between two probes to arm a trim.
pub(super) const DROP_BYTES: usize = 32 << 20;

/// Quiet time after the last output before an armed trim runs: by then the clear's other frees
/// (the search copy, released snapshots) have happened, so one trim returns them all.
pub(super) const QUIET: Duration = Duration::from_secs(1);

/// One pane's trim plan: a big drop of stored history arms it, output postpones it, and it
/// fires once after the quiet time. The clock is passed in, so it is tested without waiting.
#[derive(Debug, Default)]
pub(super) struct IdleTrim {
    /// The last output (or the drop itself) while armed; `None` when nothing is armed.
    quiet_from: Option<Instant>,
}

impl IdleTrim {
    /// A probe saw stored history go from `before` to `now` bytes.
    pub(super) fn probed(&mut self, before: usize, now: usize, at: Instant) {
        if before.saturating_sub(now) >= DROP_BYTES {
            self.quiet_from = Some(at);
        }
    }

    /// Output arrived: an armed trim waits for a new quiet spell.
    pub(super) fn output(&mut self, at: Instant) {
        if self.quiet_from.is_some() {
            self.quiet_from = Some(at);
        }
    }

    /// Time until an armed trim is due; `None` when nothing is armed.
    pub(super) fn wait(&self, at: Instant) -> Option<Duration> {
        let from = self.quiet_from?;
        Some(QUIET.saturating_sub(at.saturating_duration_since(from)))
    }

    /// True once per armed trim, when its quiet time has passed.
    pub(super) fn due(&mut self, at: Instant) -> bool {
        let due = self.wait(at).is_some_and(|w| w.is_zero());
        if due {
            self.quiet_from = None;
        }
        due
    }
}

/// Trims the heap and logs how long it took. The caller must not hold the terminal lock.
pub(super) fn run_trim() {
    let began = Instant::now();
    tililix_pty::trim_heap();
    log::debug!("heap trimmed in {:?}", began.elapsed());
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIG: usize = DROP_BYTES;

    #[test]
    fn a_big_drop_then_quiet_trims_once() {
        let t0 = Instant::now();
        let mut plan = IdleTrim::default();
        plan.probed(BIG + 5, 5, t0);
        assert!(!plan.due(t0 + QUIET - Duration::from_millis(1)));
        assert!(plan.due(t0 + QUIET));
        assert!(
            !plan.due(t0 + QUIET * 3),
            "a second quiet spell without a new drop"
        );
    }

    #[test]
    fn a_small_drop_trims_nothing() {
        let t0 = Instant::now();
        let mut plan = IdleTrim::default();
        plan.probed(BIG, 1, t0); // one byte short of the threshold
        assert_eq!(plan.wait(t0), None);
        assert!(!plan.due(t0 + QUIET * 10));
    }

    #[test]
    fn output_postpones_the_trim() {
        let t0 = Instant::now();
        let mut plan = IdleTrim::default();
        plan.probed(2 * BIG, 0, t0);
        plan.output(t0 + Duration::from_millis(900));
        assert!(!plan.due(t0 + QUIET));
        assert_eq!(
            plan.wait(t0 + QUIET),
            Some(Duration::from_millis(900)),
            "the quiet time counts from the last output"
        );
        assert!(plan.due(t0 + Duration::from_millis(1900)));
    }

    #[test]
    fn output_alone_arms_nothing() {
        let t0 = Instant::now();
        let mut plan = IdleTrim::default();
        plan.output(t0);
        assert_eq!(plan.wait(t0), None);
    }

    #[test]
    fn a_new_drop_after_a_trim_arms_again() {
        let t0 = Instant::now();
        let mut plan = IdleTrim::default();
        plan.probed(BIG, 0, t0);
        assert!(plan.due(t0 + QUIET));
        plan.probed(BIG, 0, t0 + QUIET);
        assert!(plan.due(t0 + QUIET * 2));
    }
}
