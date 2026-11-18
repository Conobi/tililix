//! Per-window draw pacing of unfocused panes: a fixed 30 Hz cap, leading-edge
//! draws, one shared slow tick, echo first. GTK-free; every call takes `now`
//! from one monotonic clock, read by the caller at the call, so tests drive it
//! from a fake counter.
//!
//! A *routed draw* is a [`Route::DrawNow`] answer or a pane's place in a firing
//! tick's `output` or `animate`. The cap is keyed on each pane's last routed
//! draw, never on its last paint: a paint that gave up on the terminal lock
//! and asked again cannot buy an extra draw.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Duration;

/// Shortest gap between two routed draws of an unfocused pane: 30 Hz, not
/// configurable.
pub const UNFOCUSED_INTERVAL: Duration = Duration::from_micros(33_333);

/// Longest a pending echo of the focused pane holds back a due slow tick.
pub const ECHO_WAIT_MAX: Duration = Duration::from_millis(50);

/// Frame-clock refresh intervals are clamped to this range before the slack
/// is taken (VRR, odd rates, a clock that reports nothing).
const REFRESH_MIN: Duration = Duration::from_millis(4);
const REFRESH_MAX: Duration = Duration::from_millis(50);

/// Above this many remembered panes, `on_output` drops the routed times that
/// no longer change an answer.
const PRUNE_AT: usize = 64;

/// The focused pane's first unanswered input.
#[derive(Debug, Clone, Copy)]
struct Echo<K> {
    pane: K,
    since: Duration,
}

/// What the window does with one draw request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Queue the pane's draw now.
    DrawNow,
    /// Draw nothing now; a firing slow tick returns the pane.
    Deferred,
}

/// What one firing slow tick asks for: draws of deferred panes, and animation
/// steps of unfocused `always`-animated panes. Both empty when the tick did
/// not fire, or when every candidate was routed too recently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TickDraws<K> {
    pub output: Vec<K>,
    pub animate: Vec<K>,
}

impl<K> TickDraws<K> {
    /// Nothing to draw and nothing to animate.
    pub fn is_empty(&self) -> bool {
        self.output.is_empty() && self.animate.is_empty()
    }
}

/// Per-window state: each pane's last routed draw, the deferred and animating
/// sets, one `next_due` kept across empty periods, and at most one pending
/// echo. Owned by its window on the main thread.
pub struct WindowPacer<K> {
    /// When each pane was last routed. An entry a full interval old answers
    /// like no entry, so such entries are pruned.
    last_routed: HashMap<K, Duration>,
    /// Panes whose output waits for a firing tick, in arrival order.
    deferred: Vec<K>,
    /// Unfocused `always`-animated panes.
    animating: Vec<K>,
    /// When the next slow tick is due; never reset when the sets empty.
    next_due: Duration,
    /// The first pane started animating with nothing deferred: the next tick
    /// anchors `next_due` at its own `now`.
    anchor_animation: bool,
    /// The focused pane's first unanswered input.
    echo: Option<Echo<K>>,
    /// When the current run of due ticks held back by echoes began.
    postponed_since: Option<Duration>,
}

impl<K: Copy + Eq + Hash> Default for WindowPacer<K> {
    /// Same as [`WindowPacer::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy + Eq + Hash> WindowPacer<K> {
    /// Nothing deferred or animating: the first unfocused output draws now.
    pub fn new() -> Self {
        Self {
            last_routed: HashMap::new(),
            deferred: Vec::new(),
            animating: Vec::new(),
            next_due: Duration::ZERO,
            anchor_animation: false,
            echo: None,
            postponed_since: None,
        }
    }

    /// Focused → `DrawNow` always. Unfocused → `DrawNow` iff the pane's last
    /// routed draw is at least `UNFOCUSED_INTERVAL` ago (leading edge, no added
    /// latency) and no echo of the focused pane is pending (it waits for the
    /// slow tick, `ECHO_WAIT_MAX` at most: the echo's frame stays the echo's),
    /// else `Deferred` (idempotent while deferred). Every `DrawNow` is recorded
    /// as a routed draw.
    pub fn on_output(&mut self, pane: K, focused: bool, now: Duration) -> Route {
        if self.last_routed.len() > PRUNE_AT {
            self.prune(now);
        }
        if focused {
            // A focused pane is never paced; a stale deferral would only redraw it.
            self.deferred.retain(|p| *p != pane);
            self.reset_hold_when_idle();
            self.last_routed.insert(pane, now);
            return Route::DrawNow;
        }
        if self.deferred.contains(&pane) {
            return Route::Deferred;
        }
        if self.routed_within(pane, now, UNFOCUSED_INTERVAL) || self.echo_pending(now) {
            if self.deferred.is_empty() {
                self.next_due = self.next_due.max(now);
            }
            self.deferred.push(pane);
            return Route::Deferred;
        }
        // The leading edge moves the schedule only while nothing waits, so it
        // never delays a waiting pane.
        if self.deferred.is_empty() {
            self.next_due = self.next_due.max(now + UNFOCUSED_INTERVAL);
        }
        self.last_routed.insert(pane, now);
        Route::DrawNow
    }

    /// Unfocused `always`-animated pane: returned in `animate` at every firing
    /// tick, under the same 30 Hz cap as output.
    pub fn set_animating(&mut self, pane: K, animating: bool) {
        let present = self.animating.contains(&pane);
        if animating && !present {
            if self.animating.is_empty() && self.deferred.is_empty() {
                self.anchor_animation = true;
            }
            self.animating.push(pane);
        } else if !animating && present {
            self.animating.retain(|p| *p != pane);
            if self.animating.is_empty() {
                self.anchor_animation = false;
            }
            self.reset_hold_when_idle();
        }
    }

    /// Input to the focused pane: starts the echo wait only when none is
    /// pending, so the wait is timed from the first unanswered input. A wait
    /// already `ECHO_WAIT_MAX` old (left over while no tick checked it) is
    /// over and gives way to the new one.
    pub fn on_input(&mut self, pane: K, now: Duration) {
        if self
            .echo
            .is_none_or(|echo| now.saturating_sub(echo.since) >= ECHO_WAIT_MAX)
        {
            self.echo = Some(Echo { pane, since: now });
        }
    }

    /// `pane` painted output fed after its input, or lost the focus: ends its
    /// echo wait.
    pub fn on_echo_painted(&mut self, pane: K) {
        if self.echo.is_some_and(|echo| echo.pane == pane) {
            self.echo = None;
        }
    }

    /// Hidden, focused, moved to another window or closed: out of both sets,
    /// its echo wait ended. Its last routed time is kept, so leaving and
    /// coming back cannot beat the cap. True if it was deferred.
    pub fn forget(&mut self, pane: K) -> bool {
        self.animating.retain(|p| *p != pane);
        if self.animating.is_empty() {
            self.anchor_animation = false;
        }
        if self.echo.is_some_and(|echo| echo.pane == pane) {
            self.echo = None;
        }
        let before = self.deferred.len();
        self.deferred.retain(|p| *p != pane);
        self.reset_hold_when_idle();
        self.deferred.len() != before
    }

    /// From the window tick callback, on the same clock as every other call
    /// (never the frame clock's frame time); `refresh` is clamped to 4–50 ms.
    /// Fires once `now` reaches `next_due` less half a refresh (at most half
    /// the interval); a fire returns every deferred or animating pane routed
    /// at least `interval − slack` ago, keeps the others deferred, and moves
    /// `next_due` one interval on (to `now + interval` when it fell behind:
    /// one catch-up, never a burst). A due tick is postponed (empty, `next_due`
    /// unchanged) while the focused pane's echo is pending.
    pub fn tick(&mut self, now: Duration, refresh: Duration) -> TickDraws<K> {
        if !self.needs_tick() {
            return TickDraws {
                output: Vec::new(),
                animate: Vec::new(),
            };
        }
        if std::mem::take(&mut self.anchor_animation) && self.deferred.is_empty() {
            self.next_due = self.next_due.max(now);
        }
        let slack = refresh
            .clamp(REFRESH_MIN, REFRESH_MAX)
            .min(UNFOCUSED_INTERVAL)
            / 2;
        if now + slack < self.next_due {
            return TickDraws {
                output: Vec::new(),
                animate: Vec::new(),
            };
        }
        if self.echo_holds(now) {
            return TickDraws {
                output: Vec::new(),
                animate: Vec::new(),
            };
        }
        self.postponed_since = None;
        let floor = UNFOCUSED_INTERVAL - slack;
        let (output, still): (Vec<K>, Vec<K>) = self
            .deferred
            .iter()
            .partition(|pane| !self.routed_within(**pane, now, floor));
        let animate: Vec<K> = self
            .animating
            .iter()
            .copied()
            .filter(|pane| !self.routed_within(*pane, now, floor))
            .collect();
        self.deferred = still;
        for pane in output.iter().chain(&animate) {
            self.last_routed.insert(*pane, now);
        }
        self.next_due += UNFOCUSED_INTERVAL;
        if self.next_due <= now {
            self.next_due = now + UNFOCUSED_INTERVAL;
        }
        self.prune(now);
        TickDraws { output, animate }
    }

    /// `pane` waits for a slow tick or animates on it: its window still needs the pane.
    pub fn tracks(&self, pane: K) -> bool {
        self.deferred.contains(&pane) || self.animating.contains(&pane)
    }

    /// Deferred ∪ animating ≠ ∅: the window keeps its slow tick only then.
    pub fn needs_tick(&self) -> bool {
        !self.deferred.is_empty() || !self.animating.is_empty()
    }

    /// Once nothing is deferred or animating, forgets when the last run of
    /// held-back ticks began, so it cannot cap the next run.
    fn reset_hold_when_idle(&mut self) {
        if !self.needs_tick() {
            self.postponed_since = None;
        }
    }

    /// Whether `pane` was routed less than `gap` before `now`.
    fn routed_within(&self, pane: K, now: Duration, gap: Duration) -> bool {
        self.last_routed
            .get(&pane)
            .is_some_and(|at| now.saturating_sub(*at) < gap)
    }

    /// The focused pane's echo is pending and under `ECHO_WAIT_MAX` old.
    fn echo_pending(&self, now: Duration) -> bool {
        self.echo
            .is_some_and(|echo| now.saturating_sub(echo.since) < ECHO_WAIT_MAX)
    }

    /// Whether a pending echo still holds back this due tick. The wait ends at
    /// the echo's paint, `ECHO_WAIT_MAX` after the first unanswered input, or
    /// once due ticks were held back `ECHO_WAIT_MAX` in all, so a fresh key
    /// after each answered echo cannot starve the deferred panes. An ended
    /// wait is dropped: the next input starts a new one.
    fn echo_holds(&mut self, now: Duration) -> bool {
        let Some(echo) = self.echo else {
            return false;
        };
        let held_since = *self.postponed_since.get_or_insert(now);
        if now.saturating_sub(echo.since) < ECHO_WAIT_MAX
            && now.saturating_sub(held_since) < ECHO_WAIT_MAX
        {
            return true;
        }
        self.echo = None;
        false
    }

    /// Drops routed times a full interval old: every rule answers the same
    /// with no entry (the fire's floor is below one interval).
    fn prune(&mut self, now: Duration) {
        self.last_routed
            .retain(|_, at| now.saturating_sub(*at) < UNFOCUSED_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::{HashMap, HashSet};

    /// 60 Hz.
    const R60: Duration = Duration::from_micros(16_667);

    /// `v` microseconds.
    fn us(v: u64) -> Duration {
        Duration::from_micros(v)
    }

    /// `v` milliseconds.
    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn an_isolated_unfocused_output_draws_now() {
        let mut p = WindowPacer::new();
        assert_eq!(p.on_output(1u8, false, ms(100)), Route::DrawNow);
        assert_eq!(
            p.on_output(1, false, ms(100) + UNFOCUSED_INTERVAL),
            Route::DrawNow,
            "a full interval later"
        );
        assert!(!p.needs_tick());
    }

    #[test]
    fn a_pane_is_tracked_while_deferred_or_animating() {
        let mut p = WindowPacer::new();
        assert!(!p.tracks(1u8));
        p.set_animating(1, true);
        assert!(p.tracks(1));
        p.set_animating(1, false);
        assert!(!p.tracks(1), "neither deferred nor animating");
        assert_eq!(p.on_output(1, false, ms(0)), Route::DrawNow);
        assert_eq!(p.on_output(1, false, ms(1)), Route::Deferred);
        p.set_animating(1, true);
        p.set_animating(1, false);
        assert!(p.tracks(1), "still deferred");
        p.forget(1);
        assert!(!p.tracks(1));
    }

    #[test]
    fn focused_output_always_draws_now() {
        let mut p = WindowPacer::new();
        for t in 0..10 {
            assert_eq!(p.on_output(1u8, true, ms(t)), Route::DrawNow);
        }
        assert!(!p.needs_tick());
    }

    #[test]
    fn output_faster_than_the_cap_is_deferred_once() {
        let mut p = WindowPacer::new();
        assert_eq!(p.on_output(1u8, false, ms(0)), Route::DrawNow);
        assert_eq!(p.on_output(1, false, ms(1)), Route::Deferred);
        assert_eq!(p.on_output(1, false, ms(2)), Route::Deferred);
        assert!(p.needs_tick());
        assert_eq!(p.tick(ms(34), R60).output, vec![1]);
        assert!(!p.needs_tick(), "the pane left the deferred set");
    }

    #[test]
    fn two_panes_deferred_at_different_times_fire_in_one_tick() {
        let mut p = WindowPacer::new();
        assert_eq!(p.on_output(1u8, false, ms(0)), Route::DrawNow);
        assert_eq!(p.on_output(2, false, ms(4)), Route::DrawNow);
        assert_eq!(p.on_output(1, false, ms(5)), Route::Deferred);
        assert_eq!(p.on_output(2, false, ms(6)), Route::Deferred);
        let fired = p.tick(us(33_333), R60);
        assert_eq!(fired.output, vec![1, 2]);
        assert!(fired.animate.is_empty());
    }

    #[test]
    fn nothing_deferred_needs_no_tick() {
        let mut p = WindowPacer::<u8>::new();
        assert!(!p.needs_tick());
        assert!(p.tick(ms(500), R60).is_empty());
        p.on_output(1, false, ms(1000));
        p.on_output(1, false, ms(1001));
        assert!(!p.tick(ms(1034), R60).is_empty());
        assert!(!p.needs_tick());
    }

    #[test]
    fn a_stalled_window_catches_up_once() {
        let mut p = WindowPacer::new();
        p.on_output(1u8, false, ms(0));
        p.on_output(1, false, ms(1));
        assert_eq!(
            p.tick(ms(1000), R60).output,
            vec![1],
            "no tick for a second"
        );
        p.on_output(1, false, ms(1001));
        assert!(
            p.tick(ms(1017), R60).is_empty(),
            "after a stall the next fire waits a full interval"
        );
        assert_eq!(p.tick(ms(1025), R60).output, vec![1]);
    }

    #[test]
    fn next_due_survives_an_empty_period() {
        let mut p = WindowPacer::new();
        p.on_output(1u8, false, ms(0));
        p.on_output(1, false, ms(1));
        assert_eq!(p.tick(ms(34), R60).output, vec![1]);
        // Quiet, then a leading edge and a refill right after it.
        assert_eq!(p.on_output(1, false, ms(500)), Route::DrawNow);
        assert_eq!(p.on_output(1, false, ms(501)), Route::Deferred);
        let mut t = ms(501);
        while p.tick(t, R60).is_empty() {
            t += ms(1);
            assert!(t < ms(600), "never routed");
        }
        assert_eq!(
            t,
            ms(525),
            "routed {:?} after its leading edge",
            t - ms(500)
        );
    }

    #[test]
    fn a_leading_edge_never_pushes_next_due_while_panes_wait() {
        let mut p = WindowPacer::new();
        p.on_output(1u8, false, ms(0));
        p.on_output(1, false, ms(5));
        assert_eq!(p.on_output(2, false, ms(20)), Route::DrawNow);
        assert_eq!(
            p.tick(ms(25), R60).output,
            vec![1],
            "the leading edge of pane 2 delayed pane 1"
        );
    }

    #[test]
    fn the_filter_keeps_a_recently_routed_pane_deferred() {
        let mut p = WindowPacer::new();
        p.on_output(1u8, false, ms(0));
        p.on_output(1, false, ms(1));
        assert_eq!(p.on_output(2, false, ms(10)), Route::DrawNow);
        p.on_output(2, false, ms(11));
        assert_eq!(p.tick(ms(25), R60).output, vec![1]);
        assert!(
            p.needs_tick(),
            "pane 2 was routed 15 ms ago and stays deferred"
        );
        assert!(p.tick(ms(42), R60).is_empty());
        assert_eq!(p.tick(ms(59), R60).output, vec![2]);
    }

    #[test]
    fn forget_clears_both_sets() {
        let mut p = WindowPacer::new();
        p.on_output(1u8, false, ms(0));
        p.on_output(1, false, ms(1));
        p.set_animating(2, true);
        assert!(p.forget(1));
        assert!(!p.forget(1), "already gone");
        assert!(p.needs_tick(), "pane 2 still animates");
        assert!(!p.forget(2), "pane 2 was animating, not deferred");
        assert!(!p.needs_tick());
        assert!(p.tick(ms(100), R60).is_empty());
    }

    #[test]
    fn focus_gain_forgets_the_pane_and_it_draws_now() {
        let mut p = WindowPacer::new();
        p.on_output(1u8, false, ms(0));
        p.on_output(1, false, ms(1));
        assert!(p.forget(1), "focus gain finds it deferred");
        assert_eq!(p.on_output(1, true, ms(2)), Route::DrawNow);
        assert!(!p.needs_tick());
    }

    #[test]
    fn an_animating_pane_is_returned_at_every_fire() {
        let mut p = WindowPacer::new();
        p.set_animating(1u8, true);
        assert!(p.needs_tick());
        let mut steps = 0;
        let mut t = ms(1000);
        while t < ms(2000) {
            if p.tick(t, R60).animate == vec![1] {
                steps += 1;
            }
            t += R60;
        }
        assert!(
            (28..=32).contains(&steps),
            "{steps} animation steps in one second"
        );
        p.set_animating(1, false);
        assert!(!p.needs_tick());
    }

    #[test]
    fn the_refresh_is_clamped_before_the_slack() {
        // 0 reads as 4 ms: slack 2 ms.
        let mut p = WindowPacer::new();
        p.on_output(1u8, false, ms(0));
        p.on_output(1, false, ms(1));
        assert!(p.tick(us(31_300), Duration::ZERO).is_empty());
        assert_eq!(p.tick(us(31_400), Duration::ZERO).output, vec![1]);
        // A second reads as 50 ms, then the interval wins: slack 16.67 ms.
        let mut p = WindowPacer::new();
        p.on_output(1u8, false, ms(0));
        p.on_output(1, false, ms(1));
        assert!(p.tick(us(16_600), Duration::from_secs(1)).is_empty());
        assert_eq!(p.tick(us(16_700), Duration::from_secs(1)).output, vec![1]);
    }

    #[test]
    fn routed_times_of_quiet_panes_are_dropped() {
        let mut p = WindowPacer::new();
        for pane in 0..200u32 {
            p.on_output(pane, false, ms(0));
        }
        assert_eq!(p.on_output(1000, false, ms(100)), Route::DrawNow);
        assert_eq!(
            p.last_routed.len(),
            1,
            "times a full interval old were kept"
        );
        assert_eq!(p.on_output(5, false, ms(100)), Route::DrawNow);
    }

    #[test]
    fn an_echo_postpones_a_due_tick_until_painted() {
        let mut p = WindowPacer::new();
        p.on_output(2u8, false, ms(0));
        p.on_output(2, false, ms(1));
        p.on_input(1, ms(20));
        assert!(
            p.tick(ms(34), R60).is_empty(),
            "the echo frame carried a paced pane"
        );
        p.on_echo_painted(1);
        assert_eq!(p.tick(ms(51), R60).output, vec![2]);
    }

    #[test]
    fn a_leading_edge_waits_for_a_pending_echo() {
        let mut p = WindowPacer::new();
        p.on_input(1u8, ms(0));
        assert_eq!(
            p.on_output(2, false, ms(5)),
            Route::Deferred,
            "a quiet pane drew in the echo's frame"
        );
        assert!(p.tick(ms(6), R60).is_empty(), "the echo still pending");
        p.on_echo_painted(1);
        assert_eq!(p.tick(ms(22), R60).output, vec![2]);
    }

    #[test]
    fn an_unanswered_echo_stops_holding_a_leading_edge_after_echo_wait_max() {
        let mut p = WindowPacer::new();
        p.on_input(1u8, ms(0));
        assert_eq!(p.on_output(2, false, ECHO_WAIT_MAX), Route::DrawNow);
    }

    #[test]
    fn an_unanswered_echo_holds_a_due_tick_for_echo_wait_max() {
        let mut p = WindowPacer::new();
        p.on_output(2u8, false, ms(0));
        p.on_output(2, false, ms(1));
        p.on_input(1, ms(20));
        let mut t = ms(34);
        while p.tick(t, R60).is_empty() {
            t += R60;
            assert!(t < ms(200), "never fired");
        }
        assert!(
            t >= ms(70) && t < ms(70) + R60,
            "fired at {t:?}, the wait ends at 70 ms"
        );
    }

    #[test]
    fn answered_echoes_cannot_postpone_a_due_tick_forever() {
        let mut p = WindowPacer::new();
        p.on_output(2u8, false, ms(0));
        p.on_output(2, false, ms(1));
        let mut t = ms(34);
        let fired_at = loop {
            // A key just before each tick, its echo painted just after.
            p.on_input(1, t - ms(1));
            if !p.tick(t, R60).is_empty() {
                break t;
            }
            p.on_echo_painted(1);
            t += R60;
            assert!(t < ms(500), "answered echoes starved the paced pane");
        };
        assert!(
            fired_at < ms(34) + ECHO_WAIT_MAX + R60,
            "fired at {fired_at:?}"
        );
    }

    #[test]
    fn an_unanswered_echo_from_an_emptied_window_cannot_cut_the_next_wait() {
        let mut p = WindowPacer::new();
        p.on_output(2u8, false, ms(0));
        p.on_output(2, false, ms(1));
        p.on_input(1, ms(20));
        assert!(p.tick(ms(34), R60).is_empty(), "the echo holds the tick");
        p.forget(2);
        assert!(!p.needs_tick());
        // Much later: a new flood, then a new key.
        assert_eq!(p.on_output(2, false, ms(1000)), Route::DrawNow);
        assert_eq!(p.on_output(2, false, ms(1001)), Route::Deferred);
        p.on_input(1, ms(1020));
        assert!(
            p.tick(ms(1034), R60).is_empty(),
            "the stale wait ended the new one at once"
        );
        assert!(p.tick(ms(1051), R60).is_empty());
        assert_eq!(p.tick(ms(1070), R60).output, vec![2]);
    }

    #[test]
    fn a_hold_from_an_emptied_window_cannot_cut_the_next_wait() {
        let mut p = WindowPacer::new();
        p.on_output(2u8, false, ms(0));
        p.on_output(2, false, ms(1));
        p.on_input(1, ms(20));
        assert!(p.tick(ms(34), R60).is_empty(), "the echo holds the tick");
        p.on_echo_painted(1);
        p.forget(2);
        assert!(!p.needs_tick());
        assert_eq!(p.on_output(2, false, ms(1000)), Route::DrawNow);
        assert_eq!(p.on_output(2, false, ms(1001)), Route::Deferred);
        p.on_input(1, ms(1020));
        assert!(
            p.tick(ms(1034), R60).is_empty(),
            "the old hold's start capped the new wait"
        );
        assert_eq!(p.tick(ms(1070), R60).output, vec![2]);
    }

    #[test]
    fn forget_ends_the_echo_wait() {
        let mut p = WindowPacer::new();
        p.on_output(2u8, false, ms(0));
        p.on_output(2, false, ms(1));
        p.on_input(1, ms(20));
        assert!(!p.forget(1), "pane 1 was not deferred");
        assert_eq!(p.tick(ms(34), R60).output, vec![2]);
    }

    /// Key repeat (one write every 33 ms) into a program that never echoes,
    /// beside a flooding pane: a slow tick still fires at least every
    /// `ECHO_WAIT_MAX + interval`, and the wait is timed from the first
    /// unanswered input, never refreshed by the next keys.
    #[test]
    fn pacer_echo_starvation() {
        let mut p = WindowPacer::new();
        let mut fires = Vec::new();
        let mut next_key = ms(100);
        let mut t = Duration::ZERO;
        while t < ms(3000) {
            p.on_output(2u8, false, t);
            if t >= next_key {
                p.on_input(1, t);
                next_key += ms(33);
            }
            if !p.tick(t, R60).is_empty() {
                fires.push(t);
            }
            t += R60;
        }
        let after: Vec<Duration> = fires.into_iter().filter(|f| *f >= ms(100)).collect();
        assert!(
            after[0] <= ms(100) + ECHO_WAIT_MAX + R60,
            "the first unanswered input held the tick until {:?}",
            after[0]
        );
        for pair in after.windows(2) {
            assert!(
                pair[1] - pair[0] <= ECHO_WAIT_MAX + UNFOCUSED_INTERVAL + R60,
                "no slow tick between {:?} and {:?}",
                pair[0],
                pair[1]
            );
        }
        assert!(after.len() >= 30, "{} slow ticks in 2.9 s", after.len());
    }

    /// The 60 Hz worked example: every paint is skipped and re-requested at
    /// once; the skip loop routes the pane once per fire.
    #[test]
    fn pacer_all_skip_60hz() {
        let mut p = WindowPacer::new();
        assert_eq!(p.on_output(1u8, false, us(0)), Route::DrawNow);
        assert_eq!(
            p.on_output(1, false, us(1_000)),
            Route::Deferred,
            "the skipped paint's re-request"
        );
        assert!(p.tick(us(8_333), R60).is_empty());
        assert_eq!(
            p.tick(us(25_000), R60).output,
            vec![1],
            "due at 33.3 ms less the 8.3 ms slack, routed 25 ms ago"
        );
        assert_eq!(p.on_output(1, false, us(26_000)), Route::Deferred);
        assert!(p.tick(us(41_667), R60).is_empty());
        assert_eq!(p.tick(us(58_333), R60).output, vec![1]);
        assert_eq!(p.on_output(1, false, us(59_000)), Route::Deferred);
        assert!(p.tick(us(75_000), R60).is_empty());
        assert_eq!(p.tick(us(91_667), R60).output, vec![1]);
        // Four routed draws in 91.7 ms: within ⌈91.7 / 33.3⌉ + 2.
        assert_bound(1, &[us(0), us(25_000), us(58_333), us(91_667)]);
    }

    /// A deferred pane's wait: when it began, whether an input could hold a
    /// tick back during it, and the first tick two intervals after it began.
    #[derive(Debug, Clone, Copy)]
    struct Wait {
        since: Duration,
        echo: bool,
        overdue_at: Option<Duration>,
    }

    /// One step of a window's life, as the GTK side drives the pacer.
    #[derive(Debug, Clone)]
    enum Op {
        /// That many µs pass; the frame clock ticks on the way.
        Wait(u32),
        /// New output of a pane, or the reveal of a hidden one.
        Output(u8),
        /// Input to the focused pane, if any.
        Input,
        /// The focused pane paints its echo.
        EchoPainted,
        /// The keyboard moves to a pane, or away from every pane.
        Focus(Option<u8>),
        /// A shown unfocused pane starts or stops animating.
        Animate(u8, bool),
        /// Hidden, moved away or closed.
        Hide(u8),
        /// From now on each routed draw of the pane gives up on the lock and
        /// asks again at once.
        SkipPaints(u8, bool),
    }

    /// One window on a fake clock: checks liveness at every tick and records
    /// each pane's routed draws while unfocused.
    struct Sim {
        pacer: WindowPacer<u8>,
        now: Duration,
        /// Each tick passes the next of these as its refresh; the next tick
        /// comes that much later.
        refresh: Vec<Duration>,
        next_tick: Duration,
        ticks: usize,
        focused: Option<u8>,
        hidden: HashSet<u8>,
        skipping: HashSet<u8>,
        routed: HashMap<u8, Vec<Duration>>,
        waiting: HashMap<u8, Wait>,
        last_input: Option<Duration>,
    }

    impl Sim {
        /// A window at time zero whose first tick comes `refresh[0]` later.
        fn new(refresh: Vec<Duration>) -> Self {
            Self {
                pacer: WindowPacer::new(),
                now: Duration::ZERO,
                next_tick: refresh[0],
                refresh,
                ticks: 0,
                focused: None,
                hidden: HashSet::new(),
                skipping: HashSet::new(),
                routed: HashMap::new(),
                waiting: HashMap::new(),
                last_input: None,
            }
        }

        /// Applies one step as the GTK side would.
        fn run(&mut self, op: &Op) {
            match *op {
                Op::Wait(micros) => self.wait(Duration::from_micros(u64::from(micros))),
                Op::Output(pane) => {
                    // A hidden pane's next draw is its reveal, never paced.
                    if !self.hidden.remove(&pane) {
                        self.output(pane, true);
                    }
                }
                Op::Input => {
                    if let Some(pane) = self.focused {
                        self.pacer.on_input(pane, self.now);
                        self.last_input = Some(self.now);
                        for wait in self.waiting.values_mut() {
                            wait.echo = true;
                        }
                    }
                }
                Op::EchoPainted => {
                    if let Some(pane) = self.focused {
                        self.pacer.on_echo_painted(pane);
                    }
                }
                Op::Focus(next) => self.focus(next),
                Op::Animate(pane, on) => {
                    if !self.hidden.contains(&pane) && self.focused != Some(pane) {
                        self.pacer.set_animating(pane, on);
                    }
                }
                Op::Hide(pane) => {
                    self.pacer.forget(pane);
                    self.hidden.insert(pane);
                    self.waiting.remove(&pane);
                }
                Op::SkipPaints(pane, on) => {
                    if on {
                        self.skipping.insert(pane);
                    } else {
                        self.skipping.remove(&pane);
                    }
                }
            }
        }

        /// Lets `span` pass, running every frame-clock tick on the way.
        fn wait(&mut self, span: Duration) {
            let end = self.now + span;
            while self.next_tick <= end {
                self.now = self.next_tick;
                let refresh = self.refresh[self.ticks % self.refresh.len()];
                self.ticks += 1;
                self.next_tick += refresh;
                self.tick(refresh);
            }
            self.now = end;
        }

        /// One frame-clock tick: routes what fired, then checks every waiting
        /// pane against the liveness bound.
        fn tick(&mut self, refresh: Duration) {
            let draws = self.pacer.tick(self.now, refresh);
            let mut routed: Vec<u8> = draws.output.iter().chain(&draws.animate).copied().collect();
            routed.sort_unstable();
            routed.dedup();
            for pane in routed {
                self.waiting.remove(&pane);
                self.routed_draw(pane, true);
            }
            let now = self.now;
            for (pane, wait) in &mut self.waiting {
                if wait.overdue_at.is_none() && now >= wait.since + UNFOCUSED_INTERVAL * 2 {
                    wait.overdue_at = Some(now);
                }
                if let Some(at) = wait.overdue_at {
                    let grace = if wait.echo {
                        ECHO_WAIT_MAX
                    } else {
                        Duration::ZERO
                    };
                    assert!(
                        now < at + grace,
                        "pane {pane} deferred at {:?} still waits at {now:?} ({wait:?})",
                        wait.since
                    );
                }
            }
        }

        /// Records a routed draw; a pane whose paints skip asks once more, as
        /// the re-request idle does.
        fn routed_draw(&mut self, pane: u8, may_skip: bool) {
            if self.focused != Some(pane) {
                self.routed.entry(pane).or_default().push(self.now);
            }
            if may_skip && self.skipping.contains(&pane) && !self.hidden.contains(&pane) {
                self.output(pane, false);
            }
        }

        /// New output of `pane` (or a skip's re-request when `may_skip` is false).
        fn output(&mut self, pane: u8, may_skip: bool) {
            let focused = self.focused == Some(pane);
            match self.pacer.on_output(pane, focused, self.now) {
                Route::DrawNow => {
                    self.waiting.remove(&pane);
                    self.routed_draw(pane, may_skip);
                }
                Route::Deferred => {
                    assert!(!focused, "focused output was deferred");
                    let echo = self
                        .last_input
                        .is_some_and(|at| self.now.saturating_sub(at) < ECHO_WAIT_MAX);
                    self.waiting.entry(pane).or_insert(Wait {
                        since: self.now,
                        echo,
                        overdue_at: None,
                    });
                }
            }
        }

        /// Moves the keyboard as a focus edge does on the GTK side.
        fn focus(&mut self, next: Option<u8>) {
            if next == self.focused {
                return;
            }
            if let Some(old) = self.focused {
                // Losing the keyboard ends the old pane's echo wait.
                self.pacer.on_echo_painted(old);
            }
            if let Some(pane) = next {
                // Gaining it: shown, forgotten by the pacer, drawn at once.
                self.hidden.remove(&pane);
                self.pacer.forget(pane);
                self.waiting.remove(&pane);
            }
            self.focused = next;
        }

        /// Stops every skipping paint and lets `span` pass with no new event.
        fn settle(&mut self, span: Duration) {
            self.skipping.clear();
            self.wait(span);
        }
    }

    /// Every run of n routed draws spanning T fits the cap:
    /// n ≤ ⌈T / interval⌉ + 2.
    fn assert_bound(pane: u8, times: &[Duration]) {
        let interval = UNFOCUSED_INTERVAL.as_micros();
        for (a, first) in times.iter().enumerate() {
            for (b, last) in times.iter().enumerate().skip(a) {
                let span = last.saturating_sub(*first).as_micros();
                let allowed = span.div_ceil(interval) + 2;
                let n = (b - a + 1) as u128;
                assert!(
                    n <= allowed,
                    "pane {pane}: {n} routed draws within {span} µs ({times:?})"
                );
            }
        }
    }

    /// One pane flooding before every frame for 3 s: the cap holds at 40, 60,
    /// 100 and 144 Hz, and the pane still draws at least 20 times a second.
    #[test]
    fn pacer_rates_40_60_100_144() {
        for hz in [40u64, 60, 100, 144] {
            let mut sim = Sim::new(vec![Duration::from_micros(1_000_000 / hz)]);
            while sim.now < Duration::from_secs(3) {
                sim.run(&Op::Output(0));
                let to_next = sim.next_tick - sim.now;
                sim.wait(to_next);
            }
            let times = sim.routed.get(&0).cloned().unwrap_or_default();
            assert_bound(0, &times);
            assert!(
                (60..=93).contains(&times.len()),
                "{hz} Hz: {} routed draws in 3 s",
                times.len()
            );
        }
    }

    /// Two panes flooding in turns, 50 ms each, out of phase: each one's
    /// leading edge lands while the other waits; both keep the cap and both
    /// stay live.
    #[test]
    fn pacer_bound_two_panes_out_of_phase() {
        let mut sim = Sim::new(vec![R60]);
        for step in 0..500u64 {
            let pane = u8::from((step * 4 / 50) % 2 == 1);
            sim.run(&Op::Output(pane));
            sim.run(&Op::Wait(4_000));
        }
        sim.settle(ms(200));
        assert!(sim.waiting.is_empty(), "{:?}", sim.waiting);
        for pane in 0..2u8 {
            let times = sim.routed.get(&pane).cloned().unwrap_or_default();
            assert!(
                times.len() >= 20,
                "pane {pane}: {} routed draws in 2 s",
                times.len()
            );
            assert_bound(pane, &times);
        }
    }

    /// One random step over `panes` panes, waits and outputs weighted most.
    fn op(panes: u8) -> impl Strategy<Value = Op> {
        let pane = 0..panes;
        prop_oneof![
            6 => (0u32..40_000).prop_map(Op::Wait),
            6 => pane.clone().prop_map(Op::Output),
            1 => Just(Op::Input),
            1 => Just(Op::EchoPainted),
            1 => proptest::option::of(pane.clone()).prop_map(Op::Focus),
            1 => (pane.clone(), any::<bool>()).prop_map(|(p, on)| Op::Animate(p, on)),
            1 => pane.clone().prop_map(Op::Hide),
            1 => (pane, any::<bool>()).prop_map(|(p, on)| Op::SkipPaints(p, on)),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// Any mix of outputs, inputs, echoes, focus moves, animation toggles,
        /// forgets and skip re-requests, refresh 4–50 ms (irregular when there
        /// are several), 1–8 panes: each unfocused pane's routed draws fit
        /// ⌈T / interval⌉ + 2, focused output always draws now, and every
        /// deferred pane is routed by the first tick two intervals after its
        /// wait began (that tick + `ECHO_WAIT_MAX` when an input could hold
        /// the tick back).
        #[test]
        fn pacer_bound(
            (panes, ops) in (1u8..=8).prop_flat_map(|n| (Just(n), prop::collection::vec(op(n), 1..300))),
            refresh in prop::collection::vec(4_000u64..=50_000, 1..5),
        ) {
            let mut sim = Sim::new(refresh.into_iter().map(Duration::from_micros).collect());
            for op in &ops {
                sim.run(op);
            }
            sim.settle(Duration::from_millis(300));
            prop_assert!(sim.waiting.is_empty(), "still deferred after 300 ms of quiet: {:?}", sim.waiting);
            for pane in 0..panes {
                if let Some(times) = sim.routed.get(&pane) {
                    assert_bound(pane, times);
                }
            }
        }
    }
}
