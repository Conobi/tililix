//! The search's time constants and pacing rules. Pure: callers pass
//! durations measured on their own clock.

use std::time::Duration;

/// Output-driven posts: at most one per period; the first after a quiet
/// period goes at once.
pub const REFRESH_PERIOD: Duration = Duration::from_millis(25);
/// The match count must hold still this long before a marks pass.
pub const MARKS_STABLE: Duration = Duration::from_millis(250);
/// At most one marks pass per interval.
pub const MARKS_INTERVAL: Duration = Duration::from_secs(1);
/// Longest lock turn of the worker, slices included; equal to the draw's
/// try-lock budget, so a draw waits for at most about one slice.
pub const WORKER_TURN_BUDGET: Duration = Duration::from_micros(500);
/// Pause after a turn that ended on a waiting parse thread: under a flood the
/// worker takes at most one turn per backoff (about 6 % of the output's time).
pub const FEEDER_BACKOFF: Duration = Duration::from_millis(8);
/// Most cells per read slice.
pub const SLICE_CELLS: u64 = 96 * 1024;
/// Rows of a pane's first read slice; later slices are sized from the
/// measured cost per row, so a slow terminal never starts with a big slice.
pub const SLICE_START_ROWS: u64 = 32;
/// Fewest rows of a read slice (cells allowing). Reads have a fixed cost per
/// call (a compressed page is decompressed whole), so shorter slices only
/// multiply it; at this size the per-row cost has begun to dominate.
pub const SLICE_MIN_ROWS: u64 = 32;
/// What one read slice aims to take: half a turn budget, so a turn ends
/// at most about one target past [`WORKER_TURN_BUDGET`].
pub const SLICE_TARGET: Duration = Duration::from_micros(250);
/// More than this many full slices ([`SLICE_CELLS`] cells each, so
/// `GAP_LIMIT × SLICE_CELLS / cols` rows) of unread history and the copy
/// restarts from the newest rows instead of catching up. Counted in cells,
/// not in the adaptive slice size: slow reads must not shrink the gap.
pub const GAP_LIMIT: u64 = 4;

/// Longest a hidden pane's output wake waits between pokes of its
/// maintainer; a visible pane's wake goes at once.
pub const HIDDEN_POKE_PERIOD: Duration = Duration::from_millis(250);
/// Catch-up chains (reading history into the copy) allowed at once, over
/// all panes of the process.
pub const CATCH_UP_PERMITS: usize = 2;
/// How long a pane that found no catch-up permit free waits before asking
/// again.
pub const PERMIT_RETRY: Duration = Duration::from_millis(50);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_turn_budget_is_the_draw_lock_budget() {
        // tililix-term asserts the equality with its DRAW_LOCK_BUDGET at
        // compile time; here the values the spec's bounds come from.
        assert_eq!(WORKER_TURN_BUDGET, Duration::from_micros(500));
        assert_eq!(FEEDER_BACKOFF, Duration::from_millis(8));
        let share =
            WORKER_TURN_BUDGET.as_secs_f64() / (WORKER_TURN_BUDGET + FEEDER_BACKOFF).as_secs_f64();
        assert!(
            share < 0.07,
            "the worker takes about 6 % of a flood's time: {share}"
        );
        assert_eq!((SLICE_CELLS, GAP_LIMIT), (96 * 1024, 4));
        assert_eq!(
            (SLICE_START_ROWS, SLICE_TARGET),
            (32, Duration::from_micros(250))
        );
        assert!(
            SLICE_TARGET < WORKER_TURN_BUDGET,
            "a turn overshoots its budget by at most about one target"
        );
    }
}
