//! When the pane's idle history maintenance fires: after a quiet spell, then once per frame while
//! work remains. The widget timer owns the clock; this module owns the numbers, so they are tested
//! without GTK.
//!
//! The busy step already runs under the lock the feed holds ([`crate::term::Term::feed`]); this
//! timer only finishes what that step left, and never delays a draw or a feed: its owner takes the
//! lock with `TerminalShared::try_with_terminal_idle`.

use std::time::Duration;

use tililix_engine::storage::batch::WorkRemaining;

/// Quiet time, in milliseconds, before the first idle step after output.
pub const IDLE_MS: u64 = 250;
/// Delay, in milliseconds, between two idle steps while work remains: about one frame.
pub const STEP_MS: u64 = 16;

/// What the timer does after a fire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Nothing left: disarm until the next output.
    Stop,
    /// Fire again after this delay.
    After(Duration),
}

/// The delay before the first idle step after output.
pub const fn first_delay() -> Duration {
    Duration::from_millis(IDLE_MS)
}

/// What follows a fire that left `work` undone. `busy`: the fire found the terminal locked and ran
/// nothing, so `work` is stale and the step is retried.
pub const fn next(work: WorkRemaining, busy: bool) -> Next {
    if busy || !work.is_empty() {
        Next::After(Duration::from_millis(STEP_MS))
    } else {
        Next::Stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_delay_is_quiet_time_then_one_frame() {
        assert_eq!(first_delay(), Duration::from_millis(250));
        assert_eq!(
            next(WorkRemaining::COMPRESS, false),
            Next::After(Duration::from_millis(16))
        );
    }

    #[test]
    fn no_work_stops_the_timer() {
        assert_eq!(next(WorkRemaining::NONE, false), Next::Stop);
    }

    #[test]
    fn a_fire_skips_when_the_terminal_is_busy() {
        assert_eq!(
            next(WorkRemaining::NONE, true),
            Next::After(Duration::from_millis(STEP_MS)),
            "a busy fire retries, never stops"
        );
    }
}
