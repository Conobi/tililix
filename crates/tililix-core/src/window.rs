//! A window: an ordered list of tabs, the selected (`active`) tab, and the
//! recently-used history that drives recent-order tab cycling.

use crate::ids::{TabId, WindowId};
use serde::{Deserialize, Serialize};

/// A window holds an ordered, always-non-empty list of tabs and the
/// currently-selected one. The `active` tab is always a member.
///
/// `recent` lists the same tabs, most recently used first. Invariant, checked
/// by tests after every operation: `recent` is a permutation of `tabs`;
/// `recent[0] == active`, always. A running cycle only moves a *candidate*
/// through the history: `recent_cycle` is `Some(i)` with `i < recent.len()`,
/// `recent[i]` being the candidate (index 0 is the active tab itself, reached
/// by wrapping). The active tab changes only when the cycle is committed.
///
/// `recent` and `recent_cycle` are not serialized: a deserialized window has
/// an empty history, which is acceptable only because the workspace is never
/// loaded from disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// This window's stable identifier.
    pub id: WindowId,
    /// Tab order; non-empty for as long as the window exists.
    pub tabs: Vec<TabId>,
    /// The selected tab; always an element of `tabs`.
    pub active: TabId,
    /// Tabs, most recently used first; see the struct invariant.
    #[serde(skip)]
    pub(crate) recent: Vec<TabId>,
    /// Index in `recent` of the running cycle's candidate; `None` when no
    /// cycle runs.
    #[serde(skip)]
    pub(crate) recent_cycle: Option<usize>,
}

impl Window {
    /// Builds a window whose history starts as `active`, then the other tabs
    /// in tab-bar order. `active` must be one of `tabs`.
    pub fn new(id: WindowId, tabs: Vec<TabId>, active: TabId) -> Window {
        debug_assert!(tabs.contains(&active), "active must be one of the tabs");
        let mut recent = Vec::with_capacity(tabs.len());
        recent.push(active);
        recent.extend(tabs.iter().copied().filter(|&t| t != active));
        Window {
            id,
            tabs,
            active,
            recent,
            recent_cycle: None,
        }
    }

    /// The tabs, most recently used first; the first is the active tab, also
    /// while a cycle runs.
    pub fn recent(&self) -> &[TabId] {
        &self.recent
    }

    /// Whether a recent-order cycle is running.
    pub fn is_cycling(&self) -> bool {
        self.recent_cycle.is_some()
    }

    /// The tab a release would activate; `None` when no cycle runs. Equals
    /// the active tab when the cycle wrapped all the way round.
    pub fn cycle_candidate(&self) -> Option<TabId> {
        self.recent_cycle.map(|i| self.recent[i])
    }

    /// Panics unless the struct invariant holds. Test-only.
    #[cfg(test)]
    pub(crate) fn assert_recent_invariant(&self) {
        let mut tabs = self.tabs.clone();
        let mut recent = self.recent.clone();
        tabs.sort();
        recent.sort();
        assert_eq!(tabs, recent, "recent must be a permutation of tabs");
        assert_eq!(
            self.recent.first(),
            Some(&self.active),
            "recent[0] must be the active tab"
        );
        if let Some(i) = self.recent_cycle {
            assert!(i < self.recent.len(), "candidate index {i} out of range");
        }
    }

    /// Removes `tab` from the tab list, reassigning `active` per the
    /// active-tab reassignment rule: if the removed tab was active and siblings
    /// remain, the new active is the tab at `min(removed_index, new_len - 1)`.
    /// Any running cycle is cancelled first, the tab leaves the history, and
    /// a newly chosen active tab moves to the front of it. Returns `true` when the window is now empty and the caller must
    /// remove it.
    pub(crate) fn remove_tab(&mut self, tab: TabId) -> bool {
        let Some(idx) = self.tabs.iter().position(|&s| s == tab) else {
            return false;
        };
        self.cancel_cycle();
        self.tabs.remove(idx);
        self.recent.retain(|&s| s != tab);
        if self.tabs.is_empty() {
            return true;
        }
        if self.active == tab {
            self.active = self.tabs[idx.min(self.tabs.len() - 1)];
            self.move_to_front(self.active);
        }
        false
    }

    /// Inserts `tab` at `index` (clamped to `[0, len]`) and makes it active
    /// (an arriving tab becomes the active tab). Any running cycle is cancelled;
    /// the tab goes to the front of the history. `tab` must not be a member.
    pub(crate) fn insert_tab(&mut self, tab: TabId, index: usize) {
        debug_assert!(!self.tabs.contains(&tab), "tab is already in the window");
        self.cancel_cycle();
        let clamped = index.min(self.tabs.len());
        self.tabs.insert(clamped, tab);
        self.active = tab;
        self.recent.insert(0, tab);
    }

    /// Moves the candidate one step through the history (older when
    /// `backwards` is false), starting a cycle at the active tab if none runs
    /// and wrapping over the whole list. Returns `false` (nothing changed)
    /// with fewer than two tabs.
    pub(crate) fn cycle_step(&mut self, backwards: bool) -> bool {
        let len = self.recent.len();
        if len < 2 {
            return false;
        }
        let current = self.recent_cycle.unwrap_or(0);
        let step = if backwards { len - 1 } else { 1 };
        self.recent_cycle = Some((current + step) % len);
        true
    }

    /// Puts the running cycle's candidate on `recent[index]`. Returns `false`
    /// (nothing changed) when no cycle runs or `index` is past the history.
    pub(crate) fn set_candidate(&mut self, index: usize) -> bool {
        if self.recent_cycle.is_none() || index >= self.recent.len() {
            return false;
        }
        self.recent_cycle = Some(index);
        true
    }

    /// Ends a running cycle, making its candidate the active tab. `None`
    /// when no cycle ran; otherwise whether the active tab changed (it does
    /// not when the candidate is the active tab itself).
    pub(crate) fn commit_cycle(&mut self) -> Option<bool> {
        let candidate = self.cycle_candidate()?;
        self.recent_cycle = None;
        let changed = candidate != self.active;
        self.active = candidate;
        self.move_to_front(candidate);
        Some(changed)
    }

    /// Ends a running cycle leaving the active tab and the history as they
    /// were. Returns `false` when no cycle was running.
    pub(crate) fn cancel_cycle(&mut self) -> bool {
        self.recent_cycle.take().is_some()
    }

    /// Makes `tab` (a member, not already active) the active tab: cancels any
    /// running cycle, then moves `tab` to the front of the history.
    pub(crate) fn activate(&mut self, tab: TabId) {
        self.cancel_cycle();
        self.active = tab;
        self.move_to_front(tab);
    }

    /// Moves `tab` to the front of the history; a non-member is ignored.
    fn move_to_front(&mut self, tab: TabId) {
        if let Some(pos) = self.recent.iter().position(|&t| t == tab) {
            let moved = self.recent.remove(pos);
            self.recent.insert(0, moved);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{TabId, WindowId};

    fn tid(n: u128) -> TabId {
        TabId(uuid::Uuid::from_u128(n))
    }
    fn wid(n: u128) -> WindowId {
        WindowId(uuid::Uuid::from_u128(n))
    }

    #[test]
    fn remove_non_active_keeps_active() {
        let mut w = Window::new(wid(1), vec![tid(10), tid(11), tid(12)], tid(10));
        assert!(!w.remove_tab(tid(11)));
        assert_eq!(w.tabs, vec![tid(10), tid(12)]);
        assert_eq!(w.active, tid(10));
    }

    #[test]
    fn remove_active_reassigns_to_the_right_neighbor() {
        let mut w = Window::new(wid(1), vec![tid(10), tid(11), tid(12)], tid(11));
        assert!(!w.remove_tab(tid(11)));
        assert_eq!(
            w.active,
            tid(12),
            "min(removed_index=1, new_len-1=1) -> tid(12)"
        );
    }

    #[test]
    fn remove_rightmost_active_falls_back_to_last() {
        let mut w = Window::new(wid(1), vec![tid(10), tid(11), tid(12)], tid(12));
        w.remove_tab(tid(12));
        assert_eq!(w.active, tid(11), "min(2, 1) -> tid(11)");
    }

    #[test]
    fn remove_last_member_reports_emptied() {
        let mut w = Window::new(wid(1), vec![tid(10)], tid(10));
        assert!(w.remove_tab(tid(10)));
        assert!(w.tabs.is_empty());
    }

    #[test]
    fn insert_tab_clamps_and_activates() {
        let mut w = Window::new(wid(1), vec![tid(10), tid(11)], tid(10));
        w.insert_tab(tid(12), 99);
        assert_eq!(w.tabs, vec![tid(10), tid(11), tid(12)]);
        assert_eq!(w.active, tid(12), "an arriving tab becomes active");
        w.insert_tab(tid(13), 0);
        assert_eq!(w.tabs, vec![tid(13), tid(10), tid(11), tid(12)]);
        assert_eq!(w.active, tid(13));
    }

    #[test]
    fn new_seeds_the_history_active_first_then_bar_order() {
        let w = Window::new(wid(1), vec![tid(10), tid(11), tid(12)], tid(11));
        assert_eq!(w.recent(), &[tid(11), tid(10), tid(12)]);
        assert!(!w.is_cycling());
        w.assert_recent_invariant();
    }

    #[test]
    #[should_panic(expected = "permutation")]
    fn the_invariant_check_rejects_a_missing_tab() {
        let mut w = Window::new(wid(1), vec![tid(10), tid(11)], tid(10));
        w.recent.pop();
        w.assert_recent_invariant();
    }

    #[test]
    #[should_panic(expected = "recent[0]")]
    fn the_invariant_check_rejects_a_stale_front() {
        let mut w = Window::new(wid(1), vec![tid(10), tid(11)], tid(10));
        w.recent.swap(0, 1);
        w.assert_recent_invariant();
    }

    #[test]
    #[should_panic(expected = "out of range")]
    fn the_invariant_check_rejects_a_candidate_index_out_of_range() {
        let mut w = Window::new(wid(1), vec![tid(10), tid(11), tid(12)], tid(10));
        w.recent_cycle = Some(3);
        w.assert_recent_invariant();
    }

    /// Tabs A..D = 10..13 in bar order, history C, A, D, B (the spec's example).
    fn spec_window() -> Window {
        let mut w = Window::new(wid(1), vec![tid(10), tid(11), tid(12), tid(13)], tid(11));
        for tab in [tid(13), tid(10), tid(12)] {
            w.activate(tab);
        }
        assert_eq!(w.recent(), &[tid(12), tid(10), tid(13), tid(11)]);
        w.assert_recent_invariant();
        w
    }

    #[test]
    fn remove_active_moves_the_new_active_to_the_front() {
        let mut w = Window::new(wid(1), vec![tid(10), tid(11), tid(12)], tid(11));
        assert!(!w.remove_tab(tid(11)));
        assert_eq!(w.active, tid(12));
        assert_eq!(w.recent(), &[tid(12), tid(10)]);
        w.assert_recent_invariant();
    }

    #[test]
    fn remove_other_tab_only_drops_it_from_the_history() {
        let mut w = spec_window();
        assert!(!w.remove_tab(tid(13)));
        assert_eq!(w.recent(), &[tid(12), tid(10), tid(11)]);
        assert_eq!(w.active, tid(12));
        w.assert_recent_invariant();
    }

    #[test]
    fn remove_unknown_tab_changes_nothing_and_keeps_a_cycle() {
        let mut w = spec_window();
        assert!(w.cycle_step(false));
        let before = w.clone();
        assert!(!w.remove_tab(tid(99)));
        assert_eq!(w, before);
    }

    #[test]
    fn insert_puts_the_new_tab_at_the_front() {
        let mut w = Window::new(wid(1), vec![tid(10), tid(11)], tid(10));
        w.insert_tab(tid(12), 0);
        assert_eq!(w.recent(), &[tid(12), tid(10), tid(11)]);
        w.assert_recent_invariant();
    }

    #[test]
    fn cycle_step_moves_the_candidate_only() {
        let mut w = spec_window();
        for expected in [tid(10), tid(13), tid(11), tid(12)] {
            assert!(w.cycle_step(false));
            assert_eq!(w.cycle_candidate(), Some(expected));
            assert!(w.is_cycling());
            assert_eq!(w.active, tid(12), "the active tab never moves mid-cycle");
            assert_eq!(w.recent(), &[tid(12), tid(10), tid(13), tid(11)]);
            w.assert_recent_invariant();
        }
    }

    #[test]
    fn cycle_step_backwards_wraps_to_the_oldest() {
        let mut w = spec_window();
        assert!(w.cycle_step(true));
        assert_eq!(w.cycle_candidate(), Some(tid(11)));
        assert!(w.cycle_step(true));
        assert_eq!(w.cycle_candidate(), Some(tid(13)));
        assert!(w.cycle_step(false));
        assert_eq!(w.cycle_candidate(), Some(tid(11)), "forward undoes back");
        w.assert_recent_invariant();
    }

    #[test]
    fn cycle_step_refuses_a_single_tab() {
        let mut w = Window::new(wid(1), vec![tid(10)], tid(10));
        assert!(!w.cycle_step(false));
        assert!(!w.cycle_step(true));
        assert!(!w.is_cycling());
        assert_eq!(w.cycle_candidate(), None);
    }

    #[test]
    fn set_candidate_jumps_within_a_running_cycle() {
        let mut w = spec_window();
        assert!(!w.set_candidate(1), "no cycle runs");
        w.cycle_step(false);
        assert!(w.set_candidate(3));
        assert_eq!(w.cycle_candidate(), Some(tid(11)));
        assert!(w.set_candidate(0));
        assert_eq!(w.cycle_candidate(), Some(tid(12)));
        assert!(!w.set_candidate(4), "past the history");
        assert_eq!(w.cycle_candidate(), Some(tid(12)));
        assert_eq!(w.active, tid(12));
        w.assert_recent_invariant();
        assert!(w.set_candidate(2));
        assert_eq!(w.commit_cycle(), Some(true));
        assert_eq!(w.active, tid(13));
    }

    #[test]
    fn commit_cycle_activates_the_candidate() {
        let mut w = spec_window();
        w.cycle_step(false);
        w.cycle_step(false);
        assert_eq!(w.commit_cycle(), Some(true));
        assert!(!w.is_cycling());
        assert_eq!(w.active, tid(13));
        assert_eq!(w.recent(), &[tid(13), tid(12), tid(10), tid(11)]);
        w.assert_recent_invariant();
        assert_eq!(w.commit_cycle(), None, "nothing left to commit");
    }

    #[test]
    fn commit_of_the_wrapped_candidate_changes_nothing() {
        let mut w = spec_window();
        let before = w.recent().to_vec();
        for _ in 0..4 {
            w.cycle_step(false);
        }
        assert_eq!(w.commit_cycle(), Some(false));
        assert_eq!(w.active, tid(12));
        assert_eq!(w.recent(), &before[..]);
        w.assert_recent_invariant();
    }

    #[test]
    fn cancel_cycle_leaves_active_and_history() {
        let mut w = spec_window();
        w.cycle_step(false);
        assert!(w.cancel_cycle());
        assert!(!w.is_cycling());
        assert_eq!(w.active, tid(12));
        assert_eq!(w.recent(), &[tid(12), tid(10), tid(13), tid(11)]);
        assert!(!w.cancel_cycle());
    }

    #[test]
    fn removing_the_candidate_mid_cycle_cancels_it() {
        let mut w = spec_window();
        w.cycle_step(false);
        w.cycle_step(false);
        assert_eq!(w.cycle_candidate(), Some(tid(13)));
        assert!(!w.remove_tab(tid(13)));
        assert!(!w.is_cycling());
        assert_eq!(w.active, tid(12), "the active tab is untouched");
        assert_eq!(w.recent(), &[tid(12), tid(10), tid(11)]);
        w.assert_recent_invariant();
    }

    #[test]
    fn removing_the_active_tab_mid_cycle_uses_the_index_rule() {
        let mut w = spec_window();
        w.cycle_step(false);
        assert!(!w.remove_tab(tid(12)));
        assert!(!w.is_cycling());
        assert_eq!(w.active, tid(13), "min(2, 2) -> the tab at index 2");
        assert_eq!(w.recent(), &[tid(13), tid(10), tid(11)]);
        w.assert_recent_invariant();
    }

    #[test]
    fn inserting_mid_cycle_cancels_it_and_fronts_the_new_tab() {
        let mut w = spec_window();
        w.cycle_step(false);
        w.insert_tab(tid(14), 4);
        assert!(!w.is_cycling());
        assert_eq!(w.active, tid(14));
        assert_eq!(w.recent(), &[tid(14), tid(12), tid(10), tid(13), tid(11)]);
        w.assert_recent_invariant();
    }

    #[test]
    fn activate_cancels_a_cycle_then_fronts_the_tab() {
        let mut w = spec_window();
        w.cycle_step(false);
        w.activate(tid(11));
        assert!(!w.is_cycling());
        assert_eq!(w.active, tid(11));
        assert_eq!(w.recent(), &[tid(11), tid(12), tid(10), tid(13)]);
        w.assert_recent_invariant();
    }
}
