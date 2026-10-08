//! When the main thread ends a program's synchronized-output hold (DEC
//! mode 2026). The hold itself lives in `tililix_vt::hold`; this is the
//! policy, pure so it is tested without a terminal or a real clock.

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
}
