//! Idle history upkeep of one pane: a single glib timer that, once the pane has been quiet
//! (or at once while the viewport shows stale rows), takes the terminal without waiting and
//! runs either one lazy reflow step or a short batch of incremental compression steps per
//! fire. It parks when a compression pass completes with nothing stale and wakes again on
//! a token change, a history read or a resize. Hidden panes do both too; a step that
//! re-lays rows the viewport shows queues a draw.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use glib::subclass::prelude::*;
use tililix_term::animation::{backoff_delay_ms, clock_ms};
use tililix_term::compression::{
    may_step_again, over_hold_budget, reflow_delay_ms, Fire, IdleGate, ReflowOutcome, IDLE_MS,
    REFLOW_MAX_PAGES,
};
use tililix_term::shared::TryLock;
use tililix_vt::{CompressionStep, ReflowState, ReflowStep, VtError};

/// What one timer fire ran under the terminal lock.
enum Ran {
    /// A batch of compression steps: how it ended and how many ran.
    Compress(CompressionStep, u32),
    Reflow(Result<ReflowStep, VtError>),
}

/// The reflow in progress, for the one debug line that closes it.
#[derive(Debug, Clone, Copy, Default)]
struct ReflowRun {
    /// Stale rows when the first step ran.
    stale_rows: u64,
    steps: u32,
    /// Terminal hold summed over the steps.
    hold: Duration,
}

/// The pane's compression timer and the gate that decides what a fire does.
pub(in crate::terminal_widget) struct CompressionState {
    /// `glib::monotonic_time` (µs) when the pane was created; the gate's clock origin.
    origin_us: i64,
    /// The one armed timer. Taken (not removed) by the callback itself.
    timer: RefCell<Option<glib::SourceId>>,
    gate: Cell<IdleGate>,
    reflow: Cell<ReflowRun>,
    /// Bytes fed as of the last output wake; a wake with the same count is not output.
    bytes_seen: Cell<u64>,
    /// `compress_step` calls made (tests).
    #[cfg(test)]
    steps: Cell<u32>,
    /// `reflow_step` calls made, failed ones included (tests).
    #[cfg(test)]
    reflow_steps: Cell<u32>,
    /// Passes that completed (tests).
    #[cfg(test)]
    passes: Cell<u32>,
    /// Delay of the most recent arm (tests).
    #[cfg(test)]
    last_delay: Cell<Option<Duration>>,
    /// Milliseconds the gate's clock has been advanced by hand (tests).
    #[cfg(test)]
    skew_ms: Cell<u64>,
}

impl Default for CompressionState {
    fn default() -> Self {
        Self {
            origin_us: glib::monotonic_time(),
            timer: RefCell::new(None),
            gate: Cell::new(IdleGate::default()),
            reflow: Cell::new(ReflowRun::default()),
            bytes_seen: Cell::new(0),
            #[cfg(test)]
            steps: Cell::new(0),
            #[cfg(test)]
            reflow_steps: Cell::new(0),
            #[cfg(test)]
            passes: Cell::new(0),
            #[cfg(test)]
            last_delay: Cell::new(None),
            #[cfg(test)]
            skew_ms: Cell::new(0),
        }
    }
}

impl super::TerminalWidget {
    /// The gate's clock: whole milliseconds since the pane was created.
    fn compression_now_ms(&self) -> u64 {
        let now = clock_ms(glib::monotonic_time(), self.comp.origin_us);
        #[cfg(test)]
        let now = now + self.comp.skew_ms.get();
        now
    }

    /// Replaces any armed timer with one that fires after `delay_ms`. The closure
    /// holds a weak reference: a late fire after dispose does nothing.
    fn arm_compression_timer(&self, delay_ms: u64) {
        self.stop_compression_timer();
        let delay = Duration::from_millis(delay_ms.min(u64::from(u32::MAX)));
        #[cfg(test)]
        self.comp.last_delay.set(Some(delay));
        let weak = self.obj().downgrade();
        let id = glib::timeout_add_local_once(delay, move || {
            if let Some(widget) = weak.upgrade() {
                widget.imp().on_compression_timer();
            }
        });
        *self.comp.timer.borrow_mut() = Some(id);
    }

    /// Removes the armed timer, if any.
    pub(in crate::terminal_widget) fn stop_compression_timer(&self) {
        let id = self.comp.timer.borrow_mut().take();
        if let Some(id) = id {
            id.remove();
        }
    }

    /// Arms the timer after a quiet period unless one is already armed: an armed
    /// timer re-checks the gate itself, so activity never moves its deadline.
    fn ensure_compression_timer(&self) {
        if self.comp.timer.borrow().is_none() {
            self.arm_compression_timer(IDLE_MS);
        }
    }

    /// The timer fired. Forgets the id first (the source is already being dispatched;
    /// removing it would be an error). A busy terminal is retried after a quiet
    /// interval, as upstream does; a free one is held for the gate's decision and what it
    /// orders: one reflow step, or a batch of compression steps that ends at the
    /// cumulative-hold budget, COMPLETE or UNSUPPORTED. It is released before anything is
    /// re-armed or drawn.
    fn on_compression_timer(&self) {
        self.comp.timer.borrow_mut().take();
        let Some(shared) = self.shared.borrow().clone() else {
            return;
        };
        let mut gate = self.comp.gate.get();
        let now_ms = self.compression_now_ms();
        let held = shared.try_with_terminal_idle(|t| {
            // Read after the lock is taken, so the hold covers exactly the work.
            let started_us = glib::monotonic_time();
            let token = t.compression_token();
            let state = t.reflow_state();
            let fire = gate.fire(token, now_ms, state);
            let ran = match fire {
                Fire::Compress => {
                    let mut steps = 0u32;
                    loop {
                        let step = t.compress_step();
                        steps += 1;
                        let spent = micros(glib::monotonic_time().saturating_sub(started_us));
                        if step != CompressionStep::Pending || !may_step_again(spent, steps) {
                            break Some(Ran::Compress(step, steps));
                        }
                    }
                }
                Fire::Reflow => Some(Ran::Reflow(
                    t.reflow_step(gate.reflow_rows(), REFLOW_MAX_PAGES),
                )),
                Fire::Wait(_) | Fire::Park => None,
            };
            // Once per pass, and only for the debug line: a memory read visits every page.
            let usage = matches!(ran, Some(Ran::Compress(CompressionStep::Complete, _)))
                .then(|| log::log_enabled!(log::Level::Debug).then(|| t.memory_usage()))
                .flatten();
            let hold = micros(glib::monotonic_time().saturating_sub(started_us));
            (fire, state, ran, usage, hold)
        });
        let TryLock::Done((fire, state, ran, usage, hold)) = held else {
            self.arm_compression_timer(IDLE_MS);
            return;
        };
        match (fire, ran) {
            (Fire::Wait(ms), _) => self.arm_compression_timer(ms),
            (Fire::Park, _) | (Fire::Compress | Fire::Reflow, None) => {}
            (Fire::Compress, Some(Ran::Compress(step, steps))) => {
                #[cfg(test)]
                self.comp.steps.set(self.comp.steps.get() + steps);
                #[cfg(not(test))]
                let _ = steps;
                // Rows still stale keep the timer: the reflow needs it after compression parks.
                let due = gate.after_step(step, state.stale_rows > 0);
                if let Some(due) = due {
                    // Zero elapsed time: the timer is armed right after the batch.
                    self.arm_compression_timer(backoff_delay_ms(due, hold, Duration::ZERO));
                }
                match step {
                    CompressionStep::Complete => {
                        #[cfg(test)]
                        self.comp.passes.set(self.comp.passes.get() + 1);
                        if let Some(u) = usage {
                            log::debug!(
                                "pane {}: scrollback compressed, resident {} B (compressed {} B in {} of {} pages), stored {} B (excludes node structs and allocator overhead)",
                                self.pane_number.get().unwrap_or(0),
                                u.resident_bytes,
                                u.compressed_bytes,
                                u.compressed_pages,
                                u.pages,
                                u.stored_bytes
                            );
                        }
                    }
                    CompressionStep::Unsupported => {
                        log::info!("scrollback compression is not supported on this target");
                    }
                    CompressionStep::Pending => {}
                }
            }
            (Fire::Reflow, Some(Ran::Reflow(result))) => {
                self.finish_reflow_step(&mut gate, state, &result, hold);
            }
            // The arms above cover what the closure returns for each decision.
            (Fire::Compress, Some(Ran::Reflow(_))) | (Fire::Reflow, Some(Ran::Compress(..))) => {
                debug_assert!(false, "the ran work does not match the decision");
            }
        }
        self.comp.gate.set(gate);
    }

    /// Folds one reflow step's `result` (held the terminal for `hold`, run while the
    /// reflow looked like `before`) into the gate, the debug run line and the draw, and
    /// re-arms the timer: the back-off keeps the terminal free two thirds of the time while
    /// the viewport shows stale rows and four fifths otherwise.
    fn finish_reflow_step(
        &self,
        gate: &mut IdleGate,
        before: ReflowState,
        result: &Result<ReflowStep, VtError>,
        hold: Duration,
    ) {
        #[cfg(test)]
        self.comp.reflow_steps.set(self.comp.reflow_steps.get() + 1);
        let outcome = match result {
            Ok(step) if step.pending => ReflowOutcome::Pending,
            Ok(_) => ReflowOutcome::Idle,
            Err(e) => {
                log::debug!("pane {}: reflow step failed: {e}", self.pane_label());
                ReflowOutcome::Failed
            }
        };
        if let Ok(step) = result {
            gate.note_reflow_cost(step.rows_reflowed, hold);
        }
        if over_hold_budget(hold) {
            log::debug!(
                "pane {}: a reflow step held the terminal for {hold:?}",
                self.pane_label()
            );
        }
        let mut run = self.comp.reflow.get();
        if run.steps == 0 {
            run.stale_rows = before.stale_rows;
        }
        run.steps = run.steps.saturating_add(1);
        run.hold = run.hold.saturating_add(hold);
        if outcome == ReflowOutcome::Idle {
            log::debug!(
                "pane {}: reflow finished: {} stale rows in {} steps, {:?} under the terminal lock",
                self.pane_label(),
                run.stale_rows,
                run.steps,
                run.hold
            );
            run = ReflowRun::default();
        }
        self.comp.reflow.set(run);
        match gate.after_reflow(outcome) {
            Some(due) => {
                self.arm_compression_timer(reflow_delay_ms(due, hold, before.viewport_stale));
            }
            None => log::warn!(
                "pane {}: lazy reflow stopped after repeated errors; it resumes at the next resize",
                self.pane_label()
            ),
        }
        if let Ok(step) = result {
            self.show_reflow_step(step);
        }
    }

    /// Wakes an open search for a step that reflowed rows, then queues the draw the step asks
    /// for: one when it replaced rows the viewport shows
    /// (marked, so the cell-age pass does not take the moved cells for writes), or, for a
    /// step that only changed the scrollbar's total, one when a scrollbar is shown.
    fn show_reflow_step(&self, step: &ReflowStep) {
        if step.rows_reflowed > 0 {
            // The search copy follows the rows the step reflowed. No restore mark: it would
            // restart the quiet period the next step waits for, and the timer's final
            // gate write would drop it anyway.
            self.search_poke();
        }
        if step.viewport_changed {
            self.note_relayout();
            self.queue_draw();
        } else if step.rows_delta != 0 && self.scrollbar_is_shown() {
            self.queue_draw();
        }
    }

    /// The pane number for log lines.
    fn pane_label(&self) -> u32 {
        self.pane_number.get().unwrap_or(0)
    }

    /// A resize reflowed the terminal (hidden pane or not), leaving `state` behind: restarts
    /// the quiet period, lets a reflow parked by errors try again, and makes sure a timer
    /// will look when rows are stale.
    pub(in crate::terminal_widget) fn consider_reflow_wake(&self, state: ReflowState) {
        let mut gate = self.comp.gate.get();
        gate.note_resize(self.compression_now_ms());
        self.comp.gate.set(gate);
        if state.stale_rows > 0 {
            self.ensure_compression_timer();
        }
    }

    /// The output wake saw `bytes_fed` bytes in total: new bytes make sure a timer will
    /// look (visible or hidden pane alike). They never move the quiet period: only a
    /// token change does, so a pane redrawing in place still compresses.
    pub(in crate::terminal_widget) fn note_compression_output(&self, bytes_fed: u64) {
        if self.comp.bytes_seen.replace(bytes_fed) != bytes_fed {
            self.ensure_compression_timer();
        }
    }

    /// A lock the pane already held (a draw's copy, a resize) read compression token
    /// `token`: a changed token restarts the quiet period and makes sure a timer will
    /// look. Runs inside `snapshot()` for the draw: only our own cells and a timer
    /// source are touched, no draw is queued.
    pub(in crate::terminal_widget) fn consider_compression_wake(&self, token: Option<u64>) {
        let Some(token) = token else { return };
        let mut gate = self.comp.gate.get();
        let moved = gate.observe_token(token, self.compression_now_ms());
        self.comp.gate.set(gate);
        if moved {
            self.ensure_compression_timer();
        }
    }

    /// History may have been decompressed by a read (search): compress it again when quiet.
    pub(in crate::terminal_widget) fn note_compression_restore(&self) {
        let mut gate = self.comp.gate.get();
        gate.note_restore(self.compression_now_ms());
        self.comp.gate.set(gate);
        self.ensure_compression_timer();
    }
}

/// A non-negative microsecond count as a `Duration`.
fn micros(us: i64) -> Duration {
    Duration::from_micros(u64::try_from(us).unwrap_or(0))
}

#[cfg(test)]
impl super::TerminalWidget {
    /// Whether the pane's compression timer is armed.
    pub(in crate::terminal_widget) fn compression_timer_armed(&self) -> bool {
        self.comp.timer.borrow().is_some()
    }

    /// `reflow_step` calls made under the terminal lock.
    pub(in crate::terminal_widget) fn reflow_steps(&self) -> u32 {
        self.comp.reflow_steps.get()
    }

    /// `compress_step` calls made under the terminal lock.
    pub(in crate::terminal_widget) fn compression_steps(&self) -> u32 {
        self.comp.steps.get()
    }

    /// Passes that ended in COMPLETE.
    pub(in crate::terminal_widget) fn compression_passes(&self) -> u32 {
        self.comp.passes.get()
    }

    /// The delay the timer was last armed with.
    pub(in crate::terminal_widget) fn compression_last_delay(&self) -> Option<Duration> {
        self.comp.last_delay.get()
    }

    /// Forgets the steps and passes counted so far, such as the one empty pass a fresh
    /// pane runs before the test's history exists.
    pub(in crate::terminal_widget) fn reset_compression_counts_for_test(&self) {
        self.comp.steps.set(0);
        self.comp.passes.set(0);
    }

    /// Runs the timer callback as a fire would.
    pub(in crate::terminal_widget) fn fire_compression_timer_for_test(&self) {
        // The callback only forgets its own source id; a real source armed meanwhile would stay live.
        self.stop_compression_timer();
        self.on_compression_timer();
    }

    /// Moves the gate's clock `ms` forward without waiting, so a test can let a quiet period
    /// pass and then [`Self::fire_compression_timer_for_test`].
    pub(in crate::terminal_widget) fn advance_compression_clock_for_test(&self, ms: u64) {
        self.comp.skew_ms.set(self.comp.skew_ms.get() + ms);
    }

    /// Arms the timer by hand.
    pub(in crate::terminal_widget) fn arm_compression_timer_for_test(&self, delay: Duration) {
        self.arm_compression_timer(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX));
    }
}
