//! Kitty animation playback of one pane: a single glib timer ticks the engine's
//! animation clock under a short terminal hold, re-arms itself from the time
//! the tick reports, and asks for a draw like PTY output does. The draw never
//! ticks; a refresh that sees a Kitty list it has not seen before kicks the
//! timer through an idle (a tick that advanced a frame costs one extra no-op
//! tick this way, which re-arms from the next due time).

use std::cell::{Cell, RefCell};
use std::time::Duration;

use glib::subclass::prelude::*;
use tililix_core::bench::LockSite;
use tililix_engine::storage::ScreenKey;
use tililix_term::animation::{animation_delay_ms, backoff_delay_ms, clock_ms, should_kick};

/// The screen and list generation of a captured Kitty list.
pub(in crate::terminal_widget) type KittyStamp = (ScreenKey, u64);

/// The pane's animation timer and what its last tick left behind.
pub(in crate::terminal_widget) struct AnimationState {
    /// `glib::monotonic_time` (µs) when the pane was created; never reset, so
    /// the clock handed to the terminal never goes backwards.
    origin_us: i64,
    /// The one armed timer. Taken (not removed) by the callback itself.
    timer: RefCell<Option<glib::SourceId>>,
    /// The last list a refresh handed to [`consider_animation_kick`](super::TerminalWidget).
    last_tick: Cell<Option<KittyStamp>>,
    /// A kick idle is queued.
    kick_queued: Cell<bool>,
    /// How long the last tick held the terminal; the next tick waits four
    /// times that after the tick ended.
    last_hold: Cell<Duration>,
    /// `glib::monotonic_time` (µs) at which the last tick released the terminal.
    last_tick_end_us: Cell<Option<i64>>,
    /// Ticks that took the lock (tests).
    #[cfg(test)]
    ticks: Cell<u32>,
    /// Ticks that advanced a frame (tests).
    #[cfg(test)]
    advances: Cell<u32>,
    /// Kick idles that armed a timer (tests).
    #[cfg(test)]
    kicks: Cell<u32>,
    /// Delay of the most recent arm (tests).
    #[cfg(test)]
    last_delay: Cell<Option<Duration>>,
}

impl Default for AnimationState {
    fn default() -> Self {
        Self {
            origin_us: glib::monotonic_time(),
            timer: RefCell::new(None),
            last_tick: Cell::new(None),
            kick_queued: Cell::new(false),
            last_hold: Cell::new(Duration::ZERO),
            last_tick_end_us: Cell::new(None),
            #[cfg(test)]
            ticks: Cell::new(0),
            #[cfg(test)]
            advances: Cell::new(0),
            #[cfg(test)]
            kicks: Cell::new(0),
            #[cfg(test)]
            last_delay: Cell::new(None),
        }
    }
}

impl super::TerminalWidget {
    /// Replaces any armed timer with one that fires after `delay`. The
    /// closure holds a weak reference: a late fire after dispose does nothing.
    pub(in crate::terminal_widget) fn arm_animation_timer(&self, delay: Duration) {
        self.stop_animation_timer();
        // glib takes a u32 of milliseconds.
        let delay = delay.min(Duration::from_millis(u32::MAX.into()));
        #[cfg(test)]
        self.anim.last_delay.set(Some(delay));
        let weak = self.obj().downgrade();
        let id = glib::timeout_add_local_once(delay, move || {
            if let Some(widget) = weak.upgrade() {
                widget.imp().on_animation_timer();
            }
        });
        *self.anim.timer.borrow_mut() = Some(id);
    }

    /// Removes the armed timer, if any.
    pub(in crate::terminal_widget) fn stop_animation_timer(&self) {
        let id = self.anim.timer.borrow_mut().take();
        if let Some(id) = id {
            id.remove();
        }
    }

    /// The timer fired: ticks unless the pane is hidden. Forgets the id first
    /// (the source is already being dispatched; removing it would be an error).
    fn on_animation_timer(&self) {
        self.anim.timer.borrow_mut().take();
        if !self.is_visible() {
            return;
        }
        self.tick_animations();
    }

    /// Ticks the active screen's animations under a short blocking hold (like
    /// `report_focus`), re-arms from the reported time and, when a frame
    /// advanced, asks for a draw exactly as PTY output does.
    pub(in crate::terminal_widget) fn tick_animations(&self) {
        let origin_us = self.anim.origin_us;
        let Some((now_ms, outcome, hold, screen)) = self.with_terminal(LockSite::Other, |t| {
            // Read after the lock is taken, so a wait for the parse thread counts.
            let start_us = glib::monotonic_time();
            let now_ms = clock_ms(start_us, origin_us);
            let outcome = t.engine_mut().kitty_tick(now_ms);
            let screen = t.engine().active_screen();
            let hold = micros(glib::monotonic_time().saturating_sub(start_us));
            (now_ms, outcome, hold, screen)
        }) else {
            return;
        };
        // The tick's own advance bumps the generation: the next frame shows it, and that is not
        // a change of the animations that needs a kick.
        self.anim.last_tick.set(Some((screen, outcome.generation)));
        self.anim.last_hold.set(hold);
        self.anim.last_tick_end_us.set(Some(glib::monotonic_time()));
        #[cfg(test)]
        {
            self.anim.ticks.set(self.anim.ticks.get() + 1);
            self.anim
                .advances
                .set(self.anim.advances.get() + u32::from(outcome.advanced));
        }
        if let Some(next_ms) = outcome.next_ms {
            let due_ms = animation_delay_ms(now_ms, next_ms);
            self.arm_animation_timer(Duration::from_millis(self.backed_off_ms(due_ms)));
        }
        if outcome.advanced {
            self.request_output_draw();
        }
    }

    /// `due_ms` raised so the next tick starts no sooner than four times the
    /// last tick's terminal hold after that tick ended: a tick over a huge
    /// animation cannot monopolise the UI thread.
    fn backed_off_ms(&self, due_ms: u64) -> u64 {
        let since = self
            .anim
            .last_tick_end_us
            .get()
            .map_or(Duration::MAX, |end| {
                micros(glib::monotonic_time().saturating_sub(end))
            });
        backoff_delay_ms(due_ms, self.anim.last_hold.get(), since)
    }

    /// A refresh read `stamp`: when it is not the list the previous refresh saw (another
    /// screen's counts as different), a timer replaces the armed one, due at once unless the
    /// last tick's hold calls for a back-off. Queued from an idle: this runs inside
    /// `snapshot()`, where a direct arm or `queue_draw` may be dropped, as
    /// `request_after_skip` also notes.
    pub(in crate::terminal_widget) fn consider_animation_kick(&self, stamp: Option<KittyStamp>) {
        let Some(stamp) = stamp else { return };
        let last = self.anim.last_tick.replace(Some(stamp));
        if !should_kick(stamp.1, last.filter(|l| l.0 == stamp.0).map(|l| l.1)) {
            return;
        }
        if self.anim.kick_queued.replace(true) {
            return;
        }
        let weak = self.obj().downgrade();
        glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
            if let Some(widget) = weak.upgrade() {
                let imp = widget.imp();
                imp.anim.kick_queued.set(false);
                if imp.is_visible() {
                    #[cfg(test)]
                    imp.anim.kicks.set(imp.anim.kicks.get() + 1);
                    imp.arm_animation_timer(Duration::from_millis(imp.backed_off_ms(0)));
                }
            }
            glib::ControlFlow::Break
        });
    }
}

/// A non-negative microsecond count as a `Duration`.
fn micros(us: i64) -> Duration {
    Duration::from_micros(u64::try_from(us).unwrap_or(0))
}

#[cfg(test)]
impl super::TerminalWidget {
    /// Whether the pane's animation timer is armed.
    pub(in crate::terminal_widget) fn animation_timer_armed(&self) -> bool {
        self.anim.timer.borrow().is_some()
    }

    /// Ticks that took the terminal lock.
    pub(in crate::terminal_widget) fn animation_ticks(&self) -> u32 {
        self.anim.ticks.get()
    }

    /// Ticks that advanced a frame.
    pub(in crate::terminal_widget) fn animation_advances(&self) -> u32 {
        self.anim.advances.get()
    }

    /// Kick idles that armed a timer.
    pub(in crate::terminal_widget) fn animation_kicks(&self) -> u32 {
        self.anim.kicks.get()
    }

    /// The delay the timer was last armed with.
    pub(in crate::terminal_widget) fn animation_last_delay(&self) -> Option<Duration> {
        self.anim.last_delay.get()
    }

    /// Runs the timer callback as a fire that raced a hide would.
    pub(in crate::terminal_widget) fn fire_animation_timer_for_test(&self) {
        self.on_animation_timer();
    }

    /// Pretends the last refresh saw `stamp`.
    pub(in crate::terminal_widget) fn set_animation_last_tick_for_test(
        &self,
        stamp: Option<KittyStamp>,
    ) {
        self.anim.last_tick.set(stamp);
    }

    /// Pretends the last tick held the terminal for `hold`, ending just now.
    pub(in crate::terminal_widget) fn set_animation_hold_for_test(&self, hold: Duration) {
        self.anim.last_hold.set(hold);
        self.anim.last_tick_end_us.set(Some(glib::monotonic_time()));
    }

    /// Arms the timer by hand.
    pub(in crate::terminal_widget) fn arm_animation_timer_for_test(&self, delay: Duration) {
        self.arm_animation_timer(delay);
    }
}
