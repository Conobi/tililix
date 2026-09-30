//! A window: an ordered list of tabs plus the selected (`active`) tab.

use crate::ids::{TabId, WindowId};
use serde::{Deserialize, Serialize};

/// A window holds an ordered, always-non-empty list of tabs and the
/// currently-selected one. The `active` tab is always a member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// This window's stable identifier.
    pub id: WindowId,
    /// Tab order; non-empty for as long as the window exists.
    pub tabs: Vec<TabId>,
    /// The selected tab; always an element of `tabs`.
    pub active: TabId,
}

impl Window {
    /// Removes `tab` from the tab list, reassigning `active` per the
    /// active-tab reassignment rule: if the removed tab was active and siblings
    /// remain, the new active is the tab at `min(removed_index, new_len - 1)`.
    /// Returns `true` when the window is now empty and the caller must remove
    /// it.
    pub(crate) fn remove_tab(&mut self, tab: TabId) -> bool {
        let Some(idx) = self.tabs.iter().position(|&s| s == tab) else {
            return false;
        };
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            return true;
        }
        if self.active == tab {
            self.active = self.tabs[idx.min(self.tabs.len() - 1)];
        }
        false
    }

    /// Inserts `tab` at `index` (clamped to `[0, len]`) and makes it active
    /// (an arriving tab becomes the active tab).
    pub(crate) fn insert_tab(&mut self, tab: TabId, index: usize) {
        let clamped = index.min(self.tabs.len());
        self.tabs.insert(clamped, tab);
        self.active = tab;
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
        let mut w = Window {
            id: wid(1),
            tabs: vec![tid(10), tid(11), tid(12)],
            active: tid(10),
        };
        assert!(!w.remove_tab(tid(11)));
        assert_eq!(w.tabs, vec![tid(10), tid(12)]);
        assert_eq!(w.active, tid(10));
    }

    #[test]
    fn remove_active_reassigns_to_the_right_neighbor() {
        let mut w = Window {
            id: wid(1),
            tabs: vec![tid(10), tid(11), tid(12)],
            active: tid(11),
        };
        assert!(!w.remove_tab(tid(11)));
        assert_eq!(
            w.active,
            tid(12),
            "min(removed_index=1, new_len-1=1) -> tid(12)"
        );
    }

    #[test]
    fn remove_rightmost_active_falls_back_to_last() {
        let mut w = Window {
            id: wid(1),
            tabs: vec![tid(10), tid(11), tid(12)],
            active: tid(12),
        };
        w.remove_tab(tid(12));
        assert_eq!(w.active, tid(11), "min(2, 1) -> tid(11)");
    }

    #[test]
    fn remove_last_member_reports_emptied() {
        let mut w = Window {
            id: wid(1),
            tabs: vec![tid(10)],
            active: tid(10),
        };
        assert!(w.remove_tab(tid(10)));
        assert!(w.tabs.is_empty());
    }

    #[test]
    fn insert_tab_clamps_and_activates() {
        let mut w = Window {
            id: wid(1),
            tabs: vec![tid(10), tid(11)],
            active: tid(10),
        };
        w.insert_tab(tid(12), 99);
        assert_eq!(w.tabs, vec![tid(10), tid(11), tid(12)]);
        assert_eq!(w.active, tid(12), "an arriving tab becomes active");
        w.insert_tab(tid(13), 0);
        assert_eq!(w.tabs, vec![tid(13), tid(10), tid(11), tid(12)]);
        assert_eq!(w.active, tid(13));
    }
}
