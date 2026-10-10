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
/// sets, and one `next_due` kept across empty periods. Owned by its window on
/// the main thread.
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
        }
    }

    /// Focused → `DrawNow` always. Unfocused → `DrawNow` iff the pane's last
    /// routed draw is at least `UNFOCUSED_INTERVAL` ago (leading edge, no added
    /// latency), else `Deferred` (idempotent while deferred). Every `DrawNow`
    /// is recorded as a routed draw.
    pub fn on_output(&mut self, pane: K, focused: bool, now: Duration) -> Route {
        if self.last_routed.len() > PRUNE_AT {
            self.prune(now);
        }
        if focused {
            // A focused pane is never paced; a stale deferral would only redraw it.
            self.deferred.retain(|p| *p != pane);
            self.last_routed.insert(pane, now);
            return Route::DrawNow;
        }
        if self.deferred.contains(&pane) {
            return Route::Deferred;
        }
        if self.routed_within(pane, now, UNFOCUSED_INTERVAL) {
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
        }
    }

    /// Hidden, focused, moved to another window or closed: out of both sets.
    /// Its last routed time is kept, so leaving and coming back cannot beat
    /// the cap. True if it was deferred.
    pub fn forget(&mut self, pane: K) -> bool {
        self.animating.retain(|p| *p != pane);
        if self.animating.is_empty() {
            self.anchor_animation = false;
        }
        let before = self.deferred.len();
        self.deferred.retain(|p| *p != pane);
        self.deferred.len() != before
    }

    /// From the window tick callback, on the same clock as every other call
    /// (never the frame clock's frame time); `refresh` is clamped to 4–50 ms.
    /// Fires once `now` reaches `next_due` less half a refresh (at most half
    /// the interval); a fire returns every deferred or animating pane routed
    /// at least `interval − slack` ago, keeps the others deferred, and moves
    /// `next_due` one interval on (to `now + interval` when it fell behind:
    /// one catch-up, never a burst).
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
        let slack = refresh.clamp(REFRESH_MIN, REFRESH_MAX).min(UNFOCUSED_INTERVAL) / 2;
        if now + slack < self.next_due {
            return TickDraws {
                output: Vec::new(),
                animate: Vec::new(),
            };
        }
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

    /// Deferred ∪ animating ≠ ∅: the window keeps its slow tick only then.
    pub fn needs_tick(&self) -> bool {
        !self.deferred.is_empty() || !self.animating.is_empty()
    }

    /// Whether `pane` was routed less than `gap` before `now`.
    fn routed_within(&self, pane: K, now: Duration, gap: Duration) -> bool {
        self.last_routed
            .get(&pane)
            .is_some_and(|at| now.saturating_sub(*at) < gap)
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
        assert_eq!(p.tick(ms(1000), R60).output, vec![1], "no tick for a second");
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
        assert_eq!(t, ms(525), "routed {:?} after its leading edge", t - ms(500));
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
        assert!(p.needs_tick(), "pane 2 was routed 15 ms ago and stays deferred");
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
        assert!((28..=32).contains(&steps), "{steps} animation steps in one second");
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
        assert_eq!(p.last_routed.len(), 1, "times a full interval old were kept");
        assert_eq!(p.on_output(5, false, ms(100)), Route::DrawNow);
    }
}
