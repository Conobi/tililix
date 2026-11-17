//! Arithmetic of the per-pane idle history timer: when a pane has been quiet long
//! enough to reflow stale history or compress cold history, how many steps one timer
//! fire may run, when to stop, when to wake again. Pure and GTK-free; the widget owns
//! the timer and the lock.
//!
//! One timer and one gate serve both jobs, as both are maintenance of cold history
//! under the same lock: reflow comes first while rows are stale, with one compression
//! step after every [`COMPRESS_EVERY`] reflow steps.

use std::time::Duration;

use tililix_vt::{CompressionStep, ReflowState};

/// Quiet time before a pass starts or resumes: upstream's idle interval.
pub const IDLE_MS: u64 = 250;

/// Base delay between two fires of a pass, before the lock-hold back-off.
pub const STEP_MS: u64 = 1;

/// Cumulative terminal hold a fire's batch of steps may reach before it stops.
pub const BATCH_BUDGET_US: u64 = 100;

/// Most steps one fire runs, whatever the clock says (a coarse clock reads 0 for a whole batch).
pub const MAX_BATCH_STEPS: u32 = 64;

/// Rows the first reflow step of a pane asks for; later steps are sized by
/// [`next_reflow_rows`].
pub const REFLOW_START_ROWS: usize = 2_000;

/// Fewest rows a reflow step asks for, however slow the rows are.
pub const REFLOW_MIN_ROWS: usize = 64;

/// Most rows a reflow step asks for, however fast the rows are.
pub const REFLOW_MAX_ROWS: usize = 4_000;

/// Terminal hold [`next_reflow_rows`] aims each reflow step at: half the budget, as the
/// per-row cost varies from step to step.
pub const REFLOW_TARGET_HOLD: Duration = Duration::from_millis(1);

/// Source pages one reflow step covers (the memory peak is this plus two pages).
pub const REFLOW_MAX_PAGES: usize = 6;

/// Reflow steps between two compression steps while rows are stale, so output that keeps
/// adding cold pages still compresses during a long reflow.
pub const COMPRESS_EVERY: u32 = 8;

/// Longest terminal hold one reflow step may take. A measured p99 above it is a defect to
/// report, not something the scheduler absorbs.
pub const STEP_HOLD_BUDGET: Duration = Duration::from_millis(2);

/// Consecutive failed reflow steps after which the reflow is parked until the next resize.
pub const ERROR_LIMIT: u32 = 3;

/// With the viewport on stale rows the terminal is free at least `BOOST_FREE_NUM` of
/// `BOOST_FREE_DEN` of the time (two thirds), so the parse thread keeps most of the lock.
pub const BOOST_FREE_NUM: u64 = 2;
/// See [`BOOST_FREE_NUM`].
pub const BOOST_FREE_DEN: u64 = 3;

/// Otherwise the terminal is free at least four fifths of the time.
const BACKGROUND_FREE_NUM: u64 = 4;
const BACKGROUND_FREE_DEN: u64 = 5;

/// Whether a reflow step that held the terminal for `hold` broke the step budget.
pub fn over_hold_budget(hold: Duration) -> bool {
    hold > STEP_HOLD_BUDGET
}

/// `due_ms` raised so the next reflow step starts late enough that the terminal is free
/// at least two thirds (`boost`) or four fifths of the time after a step held it for `hold`.
pub fn reflow_delay_ms(due_ms: u64, hold: Duration, boost: bool) -> u64 {
    let (num, den) = if boost {
        (BOOST_FREE_NUM, BOOST_FREE_DEN)
    } else {
        (BACKGROUND_FREE_NUM, BACKGROUND_FREE_DEN)
    };
    // free = wait / (hold + wait) >= num / den  <=>  wait >= hold * num / (den - num).
    // Rounded up to a whole millisecond: a step of 0.9 ms waits 2 ms, not 1, so the share
    // the terminal is free never falls below the target.
    let wait_us = hold.as_micros().saturating_mul(u128::from(num)) / u128::from(den - num);
    due_ms.max(u64::try_from(wait_us.div_ceil(1000)).unwrap_or(u64::MAX))
}

/// Rows to ask the next reflow step for, given that the last one reflowed `reflowed` rows
/// in `hold` of terminal hold and asked for `current`.
///
/// Aims at [`REFLOW_TARGET_HOLD`] assuming the cost is proportional to the rows. A slower
/// step shrinks the request at once; a faster one grows it at most twofold, so one cheap
/// stretch of history does not make the next dense one overshoot. The result lies in
/// [`REFLOW_MIN_ROWS`]..=[`REFLOW_MAX_ROWS`]. A step that reflowed nothing leaves it as is.
pub fn next_reflow_rows(current: usize, reflowed: u64, hold: Duration) -> usize {
    let current = current.clamp(REFLOW_MIN_ROWS, REFLOW_MAX_ROWS);
    if reflowed == 0 {
        return current;
    }
    // A zero hold (coarse clock) counts as one nanosecond: the growth cap bounds the answer.
    let hold_ns = hold.as_nanos().max(1);
    let ideal = u128::from(reflowed) * REFLOW_TARGET_HOLD.as_nanos() / hold_ns;
    let capped = ideal.min(2 * current as u128);
    // `capped` fits: it is at most twice a `usize` clamped to REFLOW_MAX_ROWS.
    usize::try_from(capped)
        .unwrap_or(REFLOW_MAX_ROWS)
        .clamp(REFLOW_MIN_ROWS, REFLOW_MAX_ROWS)
}

/// Whether a batch that has run `steps` steps in `spent` of terminal hold may run another.
pub fn may_step_again(spent: Duration, steps: u32) -> bool {
    spent < Duration::from_micros(BATCH_BUDGET_US) && steps < MAX_BATCH_STEPS
}

/// What a timer fire must do, decided under the terminal lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fire {
    /// Not quiet yet: re-arm after this many milliseconds (1 to [`IDLE_MS`]).
    Wait(u64),
    /// Quiet: run a batch of incremental compression steps.
    Compress,
    /// Stale history and quiet (or the viewport on stale rows): run one reflow step.
    Reflow,
    /// Nothing to do until the token moves, a restore is marked or a resize happens.
    Park,
}

/// How one reflow step ended, for [`IdleGate::after_reflow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReflowOutcome {
    /// Stale history remains.
    Pending,
    /// The reflow is finished.
    Idle,
    /// The step failed and changed nothing.
    Failed,
}

/// One pane's idle bookkeeping. Times are the pane's own monotonic millisecond
/// clock; a time earlier than one already seen is treated as equal to it.
///
/// Quiet is the absence of a token change and of a restore mark, as in Ghostty:
/// plain PTY output never restarts it, so a pane fed constantly without moving
/// the token (a spinner, `htop` on the alternate screen) still compresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleGate {
    token: Option<u64>,
    quiet_since_ms: u64,
    parked: bool,
    disabled: bool,
    /// Consecutive failed reflow steps.
    errors: u32,
    /// Parked by [`ERROR_LIMIT`] errors; only a resize unparks it.
    reflow_parked: bool,
    /// Reflow steps run since the last compression step.
    since_compress: u32,
    /// Rows the next reflow step asks for; follows the measured cost of this pane's rows.
    reflow_rows: usize,
}

impl Default for IdleGate {
    fn default() -> Self {
        Self {
            token: None,
            quiet_since_ms: 0,
            parked: false,
            disabled: false,
            errors: 0,
            reflow_parked: false,
            since_compress: 0,
            reflow_rows: REFLOW_START_ROWS,
        }
    }
}

impl IdleGate {
    /// Rows the next reflow step should ask for.
    pub fn reflow_rows(&self) -> usize {
        self.reflow_rows
    }

    /// A reflow step reflowed `reflowed` rows in `hold` of terminal hold: sizes the next one.
    pub fn note_reflow_cost(&mut self, reflowed: u64, hold: Duration) {
        self.reflow_rows = next_reflow_rows(self.reflow_rows, reflowed, hold);
    }

    /// History was decompressed by a read (a selection copy): restarts the quiet period and
    /// unparks, because a restore does not move the token.
    pub fn note_restore(&mut self, now_ms: u64) {
        self.quiet_since_ms = self.quiet_since_ms.max(now_ms);
        self.parked = false;
    }

    /// A token read: true (and a restore-like restart) when it differs from the last seen.
    pub fn observe_token(&mut self, token: u64, now_ms: u64) -> bool {
        if self.token == Some(token) {
            return false;
        }
        self.token = Some(token);
        self.note_restore(now_ms);
        true
    }

    /// A resize reflowed (or may have left stale) rows: restarts the quiet period and lets a
    /// reflow parked by errors try again.
    pub fn note_resize(&mut self, now_ms: u64) {
        self.note_restore(now_ms);
        self.errors = 0;
        self.reflow_parked = false;
    }

    /// The timer fired with the terminal held: folds in `token`, then decides.
    ///
    /// While `reflow` has stale rows (and the reflow is not parked) the answer is
    /// [`Fire::Reflow`], or [`Fire::Compress`] after every [`COMPRESS_EVERY`] reflow steps,
    /// and never [`Fire::Park`]. Stale rows wait for a quiet period unless the viewport
    /// shows some: the user is looking at them.
    pub fn fire(&mut self, token: u64, now_ms: u64, reflow: ReflowState) -> Fire {
        self.observe_token(token, now_ms);
        let quiet = now_ms.saturating_sub(self.quiet_since_ms);
        let reflowing = reflow.stale_rows > 0 && !self.reflow_parked;
        let may_compress = !self.disabled && !self.parked;
        if reflowing {
            if !reflow.viewport_stale && quiet < IDLE_MS {
                return Fire::Wait(IDLE_MS - quiet);
            }
            return if may_compress && self.since_compress >= COMPRESS_EVERY {
                Fire::Compress
            } else {
                Fire::Reflow
            };
        }
        if !may_compress {
            return Fire::Park;
        }
        if quiet >= IDLE_MS {
            Fire::Compress
        } else {
            Fire::Wait(IDLE_MS - quiet)
        }
    }

    /// A batch of compression steps ended with `step`: the delay before the next fire
    /// (`Some`), or `None` to stop. COMPLETE parks and UNSUPPORTED disables compression for
    /// good, but while rows are `stale` the reflow still needs the timer.
    pub fn after_step(&mut self, step: CompressionStep, stale: bool) -> Option<u64> {
        self.since_compress = 0;
        match step {
            CompressionStep::Pending => return Some(STEP_MS),
            CompressionStep::Complete => self.parked = true,
            CompressionStep::Unsupported => self.disabled = true,
        }
        stale.then_some(STEP_MS)
    }

    /// A reflow step ended: the delay before the next fire (`Some`), or `None` once
    /// [`ERROR_LIMIT`] failures in a row parked the reflow until the next resize.
    pub fn after_reflow(&mut self, outcome: ReflowOutcome) -> Option<u64> {
        match outcome {
            ReflowOutcome::Pending => {
                self.errors = 0;
                self.since_compress = self.since_compress.saturating_add(1);
            }
            ReflowOutcome::Idle => {
                self.errors = 0;
                self.since_compress = 0;
            }
            ReflowOutcome::Failed => {
                self.errors = self.errors.saturating_add(1);
                if self.errors >= ERROR_LIMIT {
                    self.reflow_parked = true;
                    return None;
                }
            }
        }
        Some(STEP_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fresh() -> IdleGate {
        IdleGate::default()
    }

    /// No stale history.
    const CALM: ReflowState = ReflowState {
        stale_rows: 0,
        resize_generation: 0,
        layout_generation: 0,
        viewport_stale: false,
    };

    /// `rows` stale rows, the viewport on fresh rows.
    fn stale(rows: u64) -> ReflowState {
        ReflowState {
            stale_rows: rows,
            ..CALM
        }
    }

    /// `rows` stale rows with the viewport on stale ones.
    fn watched(rows: u64) -> ReflowState {
        ReflowState {
            viewport_stale: true,
            ..stale(rows)
        }
    }

    #[test]
    fn a_pane_that_just_saw_activity_waits_the_rest_of_the_quiet_period() {
        let mut gate = fresh();
        assert!(gate.observe_token(7, 1_000));
        assert_eq!(gate.fire(7, 1_000, CALM), Fire::Wait(IDLE_MS));
        assert_eq!(gate.fire(7, 1_100, CALM), Fire::Wait(150));
        assert_eq!(gate.fire(7, 1_249, CALM), Fire::Wait(1));
        assert_eq!(gate.fire(7, 1_250, CALM), Fire::Compress);
        assert_eq!(gate.fire(7, 9_999, CALM), Fire::Compress);
    }

    #[test]
    fn fires_on_an_unchanged_token_only_count_down() {
        // Output that moves no token (a spinner) reaches the gate as nothing at all: the
        // deadline set by the last token change is the one that counts.
        let mut gate = fresh();
        gate.observe_token(7, 0);
        let waits: Vec<Fire> = [50, 100, 200, 249]
            .iter()
            .map(|&t| gate.fire(7, t, CALM))
            .collect();
        assert_eq!(
            waits,
            [
                Fire::Wait(200),
                Fire::Wait(150),
                Fire::Wait(50),
                Fire::Wait(1)
            ]
        );
        assert_eq!(gate.fire(7, 250, CALM), Fire::Compress);
    }

    #[test]
    fn a_changed_token_restarts_the_quiet_period_and_an_equal_one_does_not() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        assert!(!gate.observe_token(7, 200));
        assert_eq!(gate.fire(7, 250, CALM), Fire::Compress);
        assert_eq!(gate.fire(8, 260, CALM), Fire::Wait(IDLE_MS));
    }

    #[test]
    fn complete_parks_until_the_token_moves() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        assert_eq!(gate.after_step(CompressionStep::Complete, false), None);
        assert_eq!(gate.fire(7, 10_000, CALM), Fire::Park);
        assert_eq!(
            gate.fire(7, 20_000, CALM),
            Fire::Park,
            "an unchanged token must not start a pass"
        );
        assert_eq!(gate.fire(8, 20_000, CALM), Fire::Wait(IDLE_MS));
        assert_eq!(gate.fire(8, 20_250, CALM), Fire::Compress);
    }

    #[test]
    fn a_restore_unparks_without_a_token_change() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        gate.after_step(CompressionStep::Complete, false);
        gate.note_restore(5_000);
        assert_eq!(gate.fire(7, 5_100, CALM), Fire::Wait(150));
        assert_eq!(gate.fire(7, 5_250, CALM), Fire::Compress);
    }

    #[test]
    fn pending_asks_for_the_base_step_delay() {
        let mut gate = fresh();
        assert_eq!(
            gate.after_step(CompressionStep::Pending, false),
            Some(STEP_MS)
        );
    }

    #[test]
    fn unsupported_disables_the_gate_for_good() {
        let mut gate = fresh();
        assert_eq!(gate.after_step(CompressionStep::Unsupported, false), None);
        gate.note_restore(0);
        assert_eq!(gate.fire(1, 1_000_000, CALM), Fire::Park);
        assert_eq!(gate.fire(2, u64::MAX, CALM), Fire::Park);
    }

    #[test]
    fn a_clock_that_goes_back_counts_as_no_time_passed() {
        let mut gate = fresh();
        gate.observe_token(7, 1_000);
        assert_eq!(gate.fire(7, 500, CALM), Fire::Wait(IDLE_MS));
    }

    #[test]
    fn the_extremes_neither_underflow_nor_overflow() {
        let mut gate = fresh();
        gate.note_restore(u64::MAX);
        assert_eq!(gate.fire(0, u64::MAX, CALM), Fire::Wait(IDLE_MS));
        assert_eq!(gate.fire(0, 0, CALM), Fire::Wait(IDLE_MS));
        let mut gate = fresh();
        gate.observe_token(0, 0);
        assert_eq!(gate.fire(0, u64::MAX, CALM), Fire::Compress);
    }

    #[test]
    fn a_batch_stops_at_the_budget_or_the_step_cap() {
        let us = Duration::from_micros;
        assert!(may_step_again(Duration::ZERO, 1));
        assert!(may_step_again(us(BATCH_BUDGET_US - 1), 1));
        assert!(!may_step_again(us(BATCH_BUDGET_US), 1));
        assert!(!may_step_again(us(BATCH_BUDGET_US + 1), 1));
        assert!(may_step_again(Duration::ZERO, MAX_BATCH_STEPS - 1));
        assert!(!may_step_again(Duration::ZERO, MAX_BATCH_STEPS));
        assert!(!may_step_again(Duration::MAX, u32::MAX));
    }

    proptest! {
        #[test]
        fn another_step_needs_both_budgets_left(spent_ns in any::<u64>(), steps in any::<u32>()) {
            let spent = Duration::from_nanos(spent_ns);
            let both = spent < Duration::from_micros(BATCH_BUDGET_US) && steps < MAX_BATCH_STEPS;
            prop_assert_eq!(may_step_again(spent, steps), both);
        }
    }

    #[derive(Debug, Clone)]
    enum Event {
        Restore(u32),
        Fire(u8, u32),
        Done(u8),
    }

    fn events() -> impl Strategy<Value = Vec<Event>> {
        prop::collection::vec(
            prop_oneof![
                (0u32..400).prop_map(Event::Restore),
                (0u8..3, 0u32..400).prop_map(|(t, dt)| Event::Fire(t, dt)),
                (0u8..3).prop_map(Event::Done),
            ],
            0..64,
        )
    }

    proptest! {
        /// A step is never decided before 250 ms without activity, activity being a
        /// restore mark or a token the gate had not seen.
        #[test]
        fn a_step_is_never_decided_inside_the_quiet_period(events in events()) {
            let mut gate = fresh();
            let (mut now, mut last_activity, mut seen): (u64, Option<u64>, Option<u8>) = (0, None, None);
            for event in events {
                match event {
                    Event::Restore(dt) => {
                        now += u64::from(dt);
                        gate.note_restore(now);
                        last_activity = Some(now);
                    }
                    Event::Fire(token, dt) => {
                        now += u64::from(dt);
                        if seen != Some(token) {
                            seen = Some(token);
                            last_activity = Some(now);
                        }
                        match gate.fire(u64::from(token), now, CALM) {
                            Fire::Compress => {
                                let quiet = now - last_activity.expect("a token was seen");
                                prop_assert!(quiet >= IDLE_MS, "stepped after {quiet} ms");
                            }
                            Fire::Reflow => unreachable!("no stale rows were reported"),
                            Fire::Wait(ms) => prop_assert!((1..=IDLE_MS).contains(&ms)),
                            Fire::Park => {}
                        }
                    }
                    Event::Done(kind) => {
                        let step = match kind {
                            0 => CompressionStep::Pending,
                            1 => CompressionStep::Complete,
                            _ => CompressionStep::Unsupported,
                        };
                        let next = gate.after_step(step, false);
                        prop_assert_eq!(next.is_some(), step == CompressionStep::Pending);
                    }
                }
            }
        }

        /// A disabled gate never steps again, whatever follows.
        #[test]
        fn unsupported_is_final(events in events()) {
            let mut gate = fresh();
            gate.after_step(CompressionStep::Unsupported, false);
            let mut now = 0u64;
            for event in events {
                match event {
                    Event::Restore(dt) => {
                        now += u64::from(dt);
                        gate.note_restore(now);
                    }
                    Event::Fire(token, dt) => {
                        now += u64::from(dt) * 1_000;
                        prop_assert_eq!(gate.fire(u64::from(token), now, CALM), Fire::Park);
                    }
                    Event::Done(_) => {}
                }
            }
        }
    }

    #[test]
    fn reflow_runs_before_compression_and_compression_after() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        assert_eq!(gate.fire(7, 100, stale(5_000)), Fire::Wait(150));
        assert_eq!(gate.fire(7, 250, stale(5_000)), Fire::Reflow);
        assert_eq!(gate.after_reflow(ReflowOutcome::Pending), Some(STEP_MS));
        assert_eq!(gate.fire(7, 251, stale(3_000)), Fire::Reflow);
        assert_eq!(gate.after_reflow(ReflowOutcome::Idle), Some(STEP_MS));
        assert_eq!(gate.fire(7, 252, CALM), Fire::Compress);
    }

    #[test]
    fn one_compression_step_follows_every_eighth_reflow_step() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        let mut seen = Vec::new();
        for now in (250..).take(2 * COMPRESS_EVERY as usize + 3) {
            match gate.fire(7, now, stale(1_000_000)) {
                Fire::Reflow => {
                    seen.push('r');
                    gate.after_reflow(ReflowOutcome::Pending);
                }
                Fire::Compress => {
                    seen.push('c');
                    assert!(gate.after_step(CompressionStep::Pending, true).is_some());
                }
                other => panic!("{other:?}"),
            }
        }
        let want = "rrrrrrrrcrrrrrrrrcr";
        assert_eq!(seen.iter().collect::<String>(), want);
    }

    #[test]
    fn a_parked_or_disabled_compression_never_interleaves() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        gate.after_step(CompressionStep::Complete, true);
        for now in 250..250 + 3 * u64::from(COMPRESS_EVERY) {
            assert_eq!(gate.fire(7, now, stale(9)), Fire::Reflow);
            gate.after_reflow(ReflowOutcome::Pending);
        }
        let mut gate = fresh();
        gate.observe_token(7, 0);
        gate.after_step(CompressionStep::Unsupported, true);
        for now in 250..250 + 3 * u64::from(COMPRESS_EVERY) {
            assert_eq!(gate.fire(7, now, stale(9)), Fire::Reflow);
            gate.after_reflow(ReflowOutcome::Pending);
        }
    }

    #[test]
    fn the_gate_never_parks_while_rows_are_stale() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        assert_eq!(
            gate.after_step(CompressionStep::Complete, true),
            Some(STEP_MS)
        );
        assert_eq!(
            gate.after_step(CompressionStep::Unsupported, true),
            Some(STEP_MS)
        );
        assert_eq!(gate.fire(7, 10_000, stale(1)), Fire::Reflow);
        assert_eq!(gate.after_step(CompressionStep::Complete, false), None);
    }

    #[test]
    fn a_stale_viewport_skips_the_quiet_wait_and_a_fresh_one_does_not() {
        let mut gate = fresh();
        gate.observe_token(7, 1_000);
        assert_eq!(gate.fire(7, 1_000, watched(100)), Fire::Reflow);
        gate.after_reflow(ReflowOutcome::Pending);
        // Even a token that just moved: the user is looking at stale rows.
        assert_eq!(gate.fire(8, 1_001, watched(100)), Fire::Reflow);
        assert_eq!(gate.fire(9, 1_002, stale(100)), Fire::Wait(IDLE_MS));
    }

    #[test]
    fn the_viewport_boost_does_not_wake_a_parked_reflow() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        for _ in 0..ERROR_LIMIT {
            gate.after_reflow(ReflowOutcome::Failed);
        }
        // Compression is idle too: nothing runs at all.
        gate.after_step(CompressionStep::Complete, false);
        assert_eq!(gate.fire(7, 10_000, watched(100)), Fire::Park);
    }

    #[test]
    fn free_time_is_two_thirds_boosted_and_four_fifths_otherwise() {
        let hold = Duration::from_millis(1);
        assert_eq!(reflow_delay_ms(STEP_MS, hold, false), 4);
        assert_eq!(reflow_delay_ms(STEP_MS, hold, true), 2);
        // The hold is a fraction of the cycle: boosted at most one third.
        for ms in [1u64, 2, 7, 100] {
            let hold = Duration::from_millis(ms);
            let boosted = reflow_delay_ms(0, hold, true);
            assert!(
                boosted * (BOOST_FREE_DEN - BOOST_FREE_NUM) >= ms * BOOST_FREE_NUM,
                "{ms}"
            );
            assert!(reflow_delay_ms(0, hold, false) >= boosted);
        }
        assert_eq!(
            reflow_delay_ms(STEP_MS, Duration::from_micros(100), true),
            STEP_MS
        );
    }

    #[test]
    fn a_sub_millisecond_hold_waits_a_whole_millisecond_more_not_less() {
        let hold = Duration::from_micros(890);
        // 1.78 ms and 3.56 ms: rounded up, so the terminal is free two thirds and four fifths
        // of the time at least (truncated they were 1 ms: 53% and 53%).
        assert_eq!(reflow_delay_ms(0, hold, true), 2);
        assert_eq!(reflow_delay_ms(0, hold, false), 4);
        assert_eq!(reflow_delay_ms(0, Duration::from_micros(1), true), 1);
        assert_eq!(reflow_delay_ms(0, Duration::ZERO, true), 0);
    }

    #[test]
    fn the_step_hold_budget_is_two_milliseconds() {
        assert_eq!(STEP_HOLD_BUDGET, Duration::from_millis(2));
        assert!(!over_hold_budget(Duration::from_millis(2)));
        assert!(over_hold_budget(Duration::from_micros(2_001)));
        assert_eq!((REFLOW_START_ROWS, REFLOW_MAX_PAGES), (2_000, 6));
    }

    #[test]
    fn a_new_gate_starts_at_the_start_rows() {
        assert_eq!(fresh().reflow_rows(), REFLOW_START_ROWS);
    }

    #[test]
    fn a_slow_step_shrinks_the_next_one_at_once() {
        // 2000 rows in 13 ms: 1 ms is 153 rows.
        let next = next_reflow_rows(2_000, 2_000, Duration::from_millis(13));
        assert_eq!(next, 153);
        // A step that cost 100x the target bottoms out at the floor.
        assert_eq!(
            next_reflow_rows(2_000, 2_000, Duration::from_millis(100)),
            REFLOW_MIN_ROWS
        );
    }

    #[test]
    fn a_fast_step_at_most_doubles_the_next_one() {
        assert_eq!(next_reflow_rows(500, 500, Duration::from_micros(10)), 1_000);
        assert_eq!(
            next_reflow_rows(3_000, 3_000, Duration::ZERO),
            REFLOW_MAX_ROWS
        );
    }

    #[test]
    fn a_step_that_reflowed_nothing_keeps_the_size() {
        assert_eq!(next_reflow_rows(700, 0, Duration::from_millis(5)), 700);
    }

    #[test]
    fn the_gate_follows_the_measured_cost() {
        let mut gate = fresh();
        gate.note_reflow_cost(2_000, Duration::from_millis(13));
        assert_eq!(gate.reflow_rows(), 153);
        gate.note_reflow_cost(153, Duration::from_micros(500));
        assert_eq!(gate.reflow_rows(), 306);
    }

    proptest! {
        #[test]
        fn the_next_size_stays_within_the_bounds(
            current in 0usize..100_000,
            reflowed in 0u64..1_000_000,
            hold_ns in 0u64..10_000_000_000,
        ) {
            let next = next_reflow_rows(current, reflowed, Duration::from_nanos(hold_ns));
            prop_assert!((REFLOW_MIN_ROWS..=REFLOW_MAX_ROWS).contains(&next));
        }

        #[test]
        fn a_constant_cost_per_row_converges_on_the_target(
            // 0.3 us to 15 us per row puts the ideal size inside the bounds.
            row_ns in 300u64..15_000,
            start in REFLOW_MIN_ROWS..=REFLOW_MAX_ROWS,
        ) {
            let mut rows = start;
            for _ in 0..16 {
                let hold = Duration::from_nanos(row_ns * rows as u64);
                rows = next_reflow_rows(rows, rows as u64, hold);
            }
            let hold_ns = row_ns * rows as u64;
            let target_ns = REFLOW_TARGET_HOLD.as_nanos() as u64;
            // Whole rows: the hold lands within one row's cost below the target.
            prop_assert!(
                hold_ns <= target_ns && target_ns - hold_ns < row_ns,
                "{rows} rows hold {hold_ns} ns against {target_ns} ns"
            );
        }

        #[test]
        fn a_step_over_the_target_never_grows_the_next(
            current in REFLOW_MIN_ROWS..=REFLOW_MAX_ROWS,
            over_ns in 1_000_001u64..50_000_000,
        ) {
            let next = next_reflow_rows(current, current as u64, Duration::from_nanos(over_ns));
            prop_assert!(next <= current);
        }
    }

    #[test]
    fn three_errors_in_a_row_park_the_reflow_until_the_next_resize() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        assert_eq!(gate.after_reflow(ReflowOutcome::Failed), Some(STEP_MS));
        assert_eq!(gate.after_reflow(ReflowOutcome::Failed), Some(STEP_MS));
        assert_eq!(gate.after_reflow(ReflowOutcome::Failed), None);
        // Parked, the reflow leaves the timer to compression, which then parks as usual.
        assert_eq!(gate.fire(7, 10_000, stale(10)), Fire::Compress);
        gate.after_step(CompressionStep::Complete, false);
        assert_eq!(gate.fire(7, 10_001, stale(10)), Fire::Park);
        // A token change alone (output, a scroll) does not unpark the reflow.
        assert_eq!(gate.fire(8, 20_000, stale(10)), Fire::Wait(IDLE_MS));
        assert_eq!(gate.fire(8, 20_250, stale(10)), Fire::Compress);
        gate.after_step(CompressionStep::Complete, false);
        gate.note_resize(30_000);
        assert_eq!(gate.fire(8, 30_100, stale(10)), Fire::Wait(150));
        assert_eq!(gate.fire(8, 30_250, stale(10)), Fire::Reflow);
    }

    #[test]
    fn a_success_resets_the_error_count() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        for _ in 0..ERROR_LIMIT - 1 {
            gate.after_reflow(ReflowOutcome::Failed);
        }
        gate.after_reflow(ReflowOutcome::Pending);
        for _ in 0..ERROR_LIMIT - 1 {
            assert!(gate.after_reflow(ReflowOutcome::Failed).is_some());
        }
        assert_eq!(gate.fire(7, 10_000, stale(10)), Fire::Reflow);
    }

    #[test]
    fn a_resize_restarts_the_quiet_period() {
        let mut gate = fresh();
        gate.observe_token(7, 0);
        gate.note_resize(1_000);
        assert_eq!(gate.fire(7, 1_100, stale(10)), Fire::Wait(150));
    }

    proptest! {
        /// Whatever the clock, the counters and the order of events, a decision never
        /// panics, a wait stays in `1..=IDLE_MS`, and stale rows are never parked unless
        /// the reflow itself was parked by errors.
        #[test]
        fn decisions_never_overflow_and_stale_rows_keep_the_gate_alive(
            ops in prop::collection::vec((0u8..7, any::<u64>(), any::<u64>(), any::<bool>()), 0..80)
        ) {
            let mut gate = fresh();
            let mut reflow_parked = false;
            for (op, token, now, watching) in ops {
                let state = if watching { watched(u64::MAX) } else { stale(u64::MAX) };
                match op {
                    0 => {
                        let fire = gate.fire(token, now, state);
                        if let Fire::Wait(ms) = fire {
                            prop_assert!((1..=IDLE_MS).contains(&ms));
                        }
                        if !reflow_parked {
                            // The compression phases may have been disabled or parked: the
                            // reflow phase decides first and never gives up on stale rows.
                            prop_assert!(fire != Fire::Park, "parked with stale rows");
                        }
                    }
                    1 => { gate.after_reflow(ReflowOutcome::Pending); }
                    2 => { gate.after_reflow(ReflowOutcome::Idle); }
                    3 => {
                        // `None` is the gate saying it parked the reflow.
                        reflow_parked = gate.after_reflow(ReflowOutcome::Failed).is_none() || reflow_parked;
                    }
                    4 => { prop_assert!(gate.after_step(CompressionStep::Complete, true).is_some()); }
                    5 => { gate.note_resize(now); reflow_parked = false; }
                    _ => { gate.note_restore(now); }
                }
            }
        }

        /// Whatever the hold, the wait leaves the terminal free at least the target share.
        #[test]
        fn the_free_share_is_never_below_the_target(hold_us in 1u64..200_000, boost in any::<bool>()) {
            let wait_us = u128::from(reflow_delay_ms(0, Duration::from_micros(hold_us), boost)) * 1000;
            let hold_us = u128::from(hold_us);
            let (num, den) = if boost { (BOOST_FREE_NUM, BOOST_FREE_DEN) } else { (4, 5) };
            // wait / (hold + wait) >= num / den
            prop_assert!(wait_us * u128::from(den) >= u128::from(num) * (hold_us + wait_us));
        }

        #[test]
        fn the_free_time_arithmetic_never_overflows(
            due in any::<u64>(), hold_ns in any::<u64>(), boost in any::<bool>()
        ) {
            let delay = reflow_delay_ms(due, Duration::from_nanos(hold_ns), boost);
            prop_assert!(delay >= due);
        }
    }
}
