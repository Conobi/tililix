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
/// A scan running longer than this posts what it has found so far.
pub const PROGRESS_POST: Duration = Duration::from_millis(8);
/// Most cells per read slice.
pub const SLICE_CELLS: u64 = 96 * 1024;
/// Rows of a pane's first read slice; later slices are sized from the
/// measured cost per row, so a slow terminal never starts with a big slice.
pub const SLICE_START_ROWS: u64 = 32;
/// What one read slice aims to take: half a turn budget, so a turn ends
/// at most about one target past [`WORKER_TURN_BUDGET`].
pub const SLICE_TARGET: Duration = Duration::from_micros(250);
/// More than this many full slices ([`SLICE_CELLS`] cells each, so
/// `GAP_LIMIT × SLICE_CELLS / cols` rows) of unread history and the copy
/// restarts from the newest rows instead of catching up. Counted in cells,
/// not in the adaptive slice size: slow reads must not shrink the gap.
pub const GAP_LIMIT: u64 = 4;

/// A marks pass is due once the search is complete, its marks are not
/// already for this count, the count has held still for [`MARKS_STABLE`] and
/// the last pass is at least [`MARKS_INTERVAL`] old.
pub fn marks_due(
    complete: bool,
    up_to_date: bool,
    stable_for: Duration,
    since_last_pass: Option<Duration>,
) -> bool {
    complete
        && !up_to_date
        && stable_for >= MARKS_STABLE
        && since_last_pass.is_none_or(|since| since >= MARKS_INTERVAL)
}

/// How long an output-driven post must still wait: zero for the first post
/// and after a quiet [`REFRESH_PERIOD`], else the rest of the period.
pub fn post_wait(since_last_post: Option<Duration>) -> Duration {
    since_last_post.map_or(Duration::ZERO, |since| REFRESH_PERIOD.saturating_sub(since))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posts_are_throttled_to_25ms_with_a_leading_post() {
        assert_eq!(
            post_wait(None),
            Duration::ZERO,
            "the first post goes at once"
        );
        assert_eq!(
            post_wait(Some(Duration::from_millis(40))),
            Duration::ZERO,
            "after a quiet period, at once"
        );
        assert_eq!(post_wait(Some(REFRESH_PERIOD)), Duration::ZERO);
        assert_eq!(
            post_wait(Some(Duration::from_millis(10))),
            Duration::from_millis(15)
        );
        assert_eq!(post_wait(Some(Duration::ZERO)), REFRESH_PERIOD);
        assert_eq!(REFRESH_PERIOD, Duration::from_millis(25));
    }

    #[test]
    fn marks_wait_for_a_stable_count_at_most_once_a_second() {
        let stable = MARKS_STABLE;
        assert!(marks_due(true, false, stable, None));
        assert!(
            !marks_due(false, false, stable, None),
            "not before the search completes"
        );
        assert!(
            !marks_due(true, true, stable, None),
            "already for this count"
        );
        assert!(
            !marks_due(true, false, stable - Duration::from_millis(1), None),
            "the count still moves"
        );
        assert!(!marks_due(
            true,
            false,
            stable,
            Some(MARKS_INTERVAL - Duration::from_millis(1))
        ));
        assert!(marks_due(true, false, stable, Some(MARKS_INTERVAL)));
        assert_eq!(
            (MARKS_STABLE, MARKS_INTERVAL),
            (Duration::from_millis(250), Duration::from_secs(1))
        );
    }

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
        assert_eq!(
            (SLICE_CELLS, GAP_LIMIT, PROGRESS_POST),
            (96 * 1024, 4, Duration::from_millis(8))
        );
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
