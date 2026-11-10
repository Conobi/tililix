//! Arithmetic of the per-pane Kitty animation timer: the delay to the next
//! tick, the clock the tick runs on and the rule that restarts the timer.
//! Pure and GTK-free; the widget owns the timers and the lock.

use std::time::Duration;

/// Shortest wait between two animation ticks: about one 120 Hz frame.
pub const MIN_ANIMATION_DELAY_MS: u64 = 8;

/// Milliseconds to wait before the tick due at `next_ms` (absolute, on the
/// terminal's animation clock), never below [`MIN_ANIMATION_DELAY_MS`]; a
/// deadline already past gives the minimum, not an underflow.
pub fn animation_delay_ms(now_ms: u64, next_ms: u64) -> u64 {
    next_ms.saturating_sub(now_ms).max(MIN_ANIMATION_DELAY_MS)
}

/// Whether a refresh that read `refresh_generation` must restart the timer:
/// true unless that is the generation the pane's own last tick left behind.
/// The caller passes `None` for a generation of another screen, which is not
/// comparable.
pub fn should_kick(refresh_generation: u64, generation_after_last_tick: Option<u64>) -> bool {
    generation_after_last_tick != Some(refresh_generation)
}

/// The animation clock: whole milliseconds between `origin_us` and `now_us`
/// (both `glib::monotonic_time` microseconds); 0 if `now_us` is before the origin.
pub fn clock_ms(now_us: i64, origin_us: i64) -> u64 {
    u64::try_from(now_us.saturating_sub(origin_us)).map_or(0, |us| us / 1000)
}

/// How many times a tick's terminal hold must pass before the next tick may
/// start: the terminal is free at least four fifths of the time.
pub const BACKOFF_FACTOR: u32 = 4;

/// `due_delay_ms` raised so the next tick starts no sooner than
/// [`BACKOFF_FACTOR`] times `last_hold` (how long the last tick held the
/// terminal) after that tick ended, `since_last_tick` ago. A tick of
/// microseconds leaves the due delay untouched; a kick passes 0 as the due
/// delay. Sub-millisecond remainders count as 0.
pub fn backoff_delay_ms(due_delay_ms: u64, last_hold: Duration, since_last_tick: Duration) -> u64 {
    let hold_us = last_hold.as_micros().saturating_mul(BACKOFF_FACTOR.into());
    let wait_ms = hold_us.saturating_sub(since_last_tick.as_micros()) / 1000;
    due_delay_ms.max(u64::try_from(wait_ms).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_fast_tick_leaves_the_due_delay_alone() {
        let hold = Duration::from_micros(40);
        assert_eq!(backoff_delay_ms(8, hold, Duration::ZERO), 8);
        assert_eq!(backoff_delay_ms(0, hold, Duration::ZERO), 0);
        assert_eq!(backoff_delay_ms(30, hold, ms(1)), 30);
    }

    #[test]
    fn a_long_hold_delays_the_next_tick_by_four_times_the_hold() {
        assert_eq!(backoff_delay_ms(8, ms(10), Duration::ZERO), 40);
        assert_eq!(backoff_delay_ms(0, ms(10), Duration::ZERO), 40);
    }

    #[test]
    fn the_time_already_elapsed_counts_against_the_back_off() {
        assert_eq!(backoff_delay_ms(0, ms(10), ms(15)), 25);
        assert_eq!(backoff_delay_ms(0, ms(10), ms(40)), 0);
        assert_eq!(backoff_delay_ms(0, ms(10), ms(400)), 0);
    }

    #[test]
    fn a_later_due_time_wins_over_a_shorter_back_off() {
        assert_eq!(backoff_delay_ms(100, ms(10), Duration::ZERO), 100);
    }

    #[test]
    fn the_back_off_extremes_neither_underflow_nor_overflow() {
        assert_eq!(
            backoff_delay_ms(u64::MAX, Duration::MAX, Duration::ZERO),
            u64::MAX
        );
        assert_eq!(backoff_delay_ms(0, Duration::MAX, Duration::ZERO), u64::MAX);
        assert_eq!(backoff_delay_ms(7, Duration::ZERO, Duration::MAX), 7);
    }

    proptest! {
        #[test]
        fn the_back_off_never_shortens_and_covers_four_holds(
            due in prop_oneof![0u64..10_000, any::<u64>()],
            hold_us in prop_oneof![0u64..10_000_000, 0u64..=u64::MAX / 8],
            since_us in 0u64..=u64::MAX / 8,
        ) {
            let hold = Duration::from_micros(hold_us);
            let since = Duration::from_micros(since_us);
            let delay = backoff_delay_ms(due, hold, since);
            prop_assert!(delay >= due);
            let need_ms = (u128::from(hold_us) * 4).saturating_sub(u128::from(since_us)) / 1000;
            prop_assert!(u128::from(delay) >= need_ms.min(u128::from(u64::MAX)));
            // Nothing beyond the larger of the two requirements.
            prop_assert_eq!(u128::from(delay), u128::from(due).max(need_ms));
        }

        #[test]
        fn a_microsecond_hold_never_moves_the_due_delay(due: u64, hold_us in 0u64..250, since_us: u32) {
            let delay = backoff_delay_ms(
                due,
                Duration::from_micros(hold_us),
                Duration::from_micros(u64::from(since_us)),
            );
            prop_assert_eq!(delay, due);
        }
    }

    #[test]
    fn a_due_or_past_deadline_waits_the_minimum() {
        assert_eq!(animation_delay_ms(1000, 1000), MIN_ANIMATION_DELAY_MS);
        assert_eq!(animation_delay_ms(1000, 999), MIN_ANIMATION_DELAY_MS);
        assert_eq!(animation_delay_ms(1000, 0), MIN_ANIMATION_DELAY_MS);
    }

    #[test]
    fn a_near_deadline_is_raised_to_the_minimum() {
        assert_eq!(animation_delay_ms(1000, 1003), 8);
        assert_eq!(animation_delay_ms(1000, 1008), 8);
        assert_eq!(animation_delay_ms(1000, 1009), 9);
    }

    #[test]
    fn a_far_deadline_waits_exactly_the_difference() {
        assert_eq!(animation_delay_ms(1000, 1070), 70);
        assert_eq!(animation_delay_ms(0, 3_600_000), 3_600_000);
    }

    #[test]
    fn the_extremes_neither_underflow_nor_overflow() {
        assert_eq!(animation_delay_ms(u64::MAX, 0), 8);
        assert_eq!(animation_delay_ms(u64::MAX, u64::MAX), 8);
        assert_eq!(animation_delay_ms(0, u64::MAX), u64::MAX);
        assert_eq!(animation_delay_ms(1, u64::MAX), u64::MAX - 1);
    }

    proptest! {
        #[test]
        fn the_delay_is_never_below_the_minimum_nor_above_the_gap(now: u64, next: u64) {
            let delay = animation_delay_ms(now, next);
            prop_assert!(delay >= MIN_ANIMATION_DELAY_MS);
            prop_assert!(delay <= next.saturating_sub(now).max(MIN_ANIMATION_DELAY_MS));
        }
    }

    #[test]
    fn no_tick_yet_kicks() {
        assert!(should_kick(0, None));
        assert!(should_kick(7, None));
        assert!(should_kick(u64::MAX, None));
    }

    #[test]
    fn the_generation_our_tick_left_does_not_kick() {
        assert!(!should_kick(7, Some(7)));
        assert!(!should_kick(0, Some(0)));
        assert!(!should_kick(u64::MAX, Some(u64::MAX)));
    }

    #[test]
    fn any_other_generation_kicks() {
        assert!(should_kick(8, Some(7)));
        assert!(
            should_kick(0, Some(7)),
            "a reset storage restarts the check"
        );
        assert!(should_kick(7, Some(8)));
    }

    #[test]
    fn the_clock_counts_whole_milliseconds_since_the_origin() {
        assert_eq!(clock_ms(1_000_000, 1_000_000), 0);
        assert_eq!(clock_ms(1_001_999, 1_000_000), 1);
        assert_eq!(clock_ms(3_000_000, 1_000_000), 2000);
    }

    #[test]
    fn a_clock_before_its_origin_reads_zero() {
        assert_eq!(clock_ms(10, 1_000_000), 0);
        assert_eq!(clock_ms(i64::MIN, i64::MAX), 0);
        assert_eq!(clock_ms(i64::MAX, i64::MIN), i64::MAX as u64 / 1000);
    }
}
