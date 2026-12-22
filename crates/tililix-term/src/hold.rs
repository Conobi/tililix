//! When the main thread ends a program's synchronized-output hold (DEC
//! mode 2026). The hold itself is the terminal's synchronized-output state; this is the
//! policy, pure so it is tested without a terminal or a real clock.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Longest a program may freeze its pane. libghostty has no clock, so the
/// embedder enforces it; re-setting the mode during a hold does not move it.
pub const HOLD_TIMEOUT: Duration = Duration::from_secs(1);

/// What a refresh or a user interaction does with the pane's hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldDecision {
    Keep,
    End,
}

/// `End` when a hold is active and the user is scrolling or selecting, or
/// it began at least [`HOLD_TIMEOUT`] before `now`; `Keep` otherwise,
/// including when no hold is active.
pub fn decide(held_since: Option<Instant>, now: Instant, user_interacting: bool) -> HoldDecision {
    match held_since {
        Some(since) if user_interacting || now.saturating_duration_since(since) >= HOLD_TIMEOUT => {
            HoldDecision::End
        }
        _ => HoldDecision::Keep,
    }
}

/// Origin of the hold timestamps, fixed at the first use in the process.
fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// What one [`HoldMirror::observe`] saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldEdge {
    Unchanged,
    /// The engine set mode 2026 since the last look.
    Began,
    /// The engine ended the hold (reset, RIS, resize, timeout) since the last look.
    Ended,
}

/// Whether the engine holds the frame (DEC mode 2026) and since when, readable without the
/// terminal lock. One word, so a reader can never see a hold without its start.
///
/// Every writer holds the terminal lock, so `observe` is a plain load, compare and store. The
/// start is never moved while the hold lasts: a program re-setting the mode inside one batch or
/// across batches cannot extend its second.
#[derive(Debug, Default)]
pub struct HoldMirror {
    /// Nanoseconds from `epoch()` to the hold's start, plus one; 0 = no hold.
    since: AtomicU64,
}

impl HoldMirror {
    /// True from the first observation of the mode until one without it.
    pub fn held(&self) -> bool {
        self.since.load(Ordering::Acquire) != 0
    }

    /// When the current hold began; `None` when none is active.
    pub fn held_since(&self) -> Option<Instant> {
        match self.since.load(Ordering::Acquire) {
            0 => None,
            n => Some(epoch() + Duration::from_nanos(n.saturating_sub(1))),
        }
    }

    /// Terminal lock held: folds `engine_held` (`Engine::sync_output()`) in. `true` after `true`
    /// changes nothing; `now` is called only on a begin, so the hot feed path takes no timestamp.
    pub fn observe(&self, engine_held: bool, now: impl FnOnce() -> Instant) -> HoldEdge {
        let was = self.since.load(Ordering::Acquire) != 0;
        match (was, engine_held) {
            (false, true) => {
                let nanos = u64::try_from(now().saturating_duration_since(epoch()).as_nanos())
                    .unwrap_or(u64::MAX - 1);
                self.since.store(nanos.saturating_add(1), Ordering::Release);
                HoldEdge::Began
            }
            (true, false) => {
                self.since.store(0, Ordering::Release);
                HoldEdge::Ended
            }
            _ => HoldEdge::Unchanged,
        }
    }
}

/// What one refresh does with the pane's hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshPlan {
    /// Lock and capture.
    Capture,
    /// No lock, no capture: the frame drawn last stays.
    ReuseFrame,
    /// `Engine::sync_timeout` and the capture in one lock hold.
    EndHoldThenCapture,
}

/// The refresh's choice: a hold is ignored for a frame never drawn (`drawn` false) or invalidated by
/// a size change, which is captured once; otherwise `decide` ends it at the timeout or on user action.
pub fn refresh_plan(
    held_since: Option<Instant>,
    now: Instant,
    user_interacting: bool,
    drawn: bool,
    size_changed: bool,
) -> RefreshPlan {
    match held_since {
        None => RefreshPlan::Capture,
        Some(_) if !drawn || size_changed => RefreshPlan::Capture,
        Some(since) => match decide(Some(since), now, user_interacting) {
            HoldDecision::End => RefreshPlan::EndHoldThenCapture,
            HoldDecision::Keep => RefreshPlan::ReuseFrame,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn without_a_hold_there_is_nothing_to_end() {
        let now = Instant::now();
        assert_eq!(decide(None, now, false), HoldDecision::Keep);
        assert_eq!(decide(None, now, true), HoldDecision::Keep);
    }

    #[test]
    fn a_hold_younger_than_the_timeout_is_kept() {
        let start = Instant::now();
        let now = start + HOLD_TIMEOUT - Duration::from_millis(1);
        assert_eq!(decide(Some(start), now, false), HoldDecision::Keep);
    }

    #[test]
    fn a_hold_reaching_the_timeout_ends() {
        let start = Instant::now();
        assert_eq!(
            decide(Some(start), start + HOLD_TIMEOUT, false),
            HoldDecision::End
        );
        assert_eq!(
            decide(Some(start), start + 3 * HOLD_TIMEOUT, false),
            HoldDecision::End
        );
    }

    #[test]
    fn scrolling_or_selecting_ends_even_a_fresh_hold() {
        let start = Instant::now();
        assert_eq!(decide(Some(start), start, true), HoldDecision::End);
    }

    #[test]
    fn a_clock_reading_older_than_the_hold_keeps_it() {
        let start = Instant::now() + Duration::from_secs(5);
        assert_eq!(
            decide(Some(start), Instant::now(), false),
            HoldDecision::Keep
        );
    }

    #[test]
    fn the_timeout_is_one_second() {
        assert_eq!(HOLD_TIMEOUT, Duration::from_secs(1));
    }

    fn plan(
        since: Option<Instant>,
        now: Instant,
        user: bool,
        drawn: bool,
        size_changed: bool,
    ) -> RefreshPlan {
        refresh_plan(since, now, user, drawn, size_changed)
    }

    #[test]
    fn without_a_hold_a_refresh_captures() {
        let now = Instant::now();
        assert_eq!(plan(None, now, false, true, false), RefreshPlan::Capture);
        assert_eq!(plan(None, now, true, false, true), RefreshPlan::Capture);
    }

    #[test]
    fn during_a_hold_the_last_drawn_frame_stays() {
        let s = Instant::now();
        assert_eq!(
            plan(Some(s), s + HOLD_TIMEOUT / 2, false, true, false),
            RefreshPlan::ReuseFrame
        );
    }

    #[test]
    fn a_first_frame_during_a_hold_is_drawn_once() {
        let s = Instant::now();
        assert_eq!(plan(Some(s), s, false, false, false), RefreshPlan::Capture);
    }

    #[test]
    fn a_frame_invalidated_by_a_size_change_is_captured_during_a_hold() {
        let s = Instant::now();
        assert_eq!(plan(Some(s), s, false, true, true), RefreshPlan::Capture);
    }

    #[test]
    fn the_deadline_and_the_user_end_the_hold_then_capture() {
        let s = Instant::now();
        assert_eq!(
            plan(Some(s), s + HOLD_TIMEOUT, false, true, false),
            RefreshPlan::EndHoldThenCapture
        );
        assert_eq!(
            plan(Some(s), s, true, true, false),
            RefreshPlan::EndHoldThenCapture
        );
    }
}
