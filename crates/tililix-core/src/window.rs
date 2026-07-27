//! A window: an ordered list of session tabs plus the selected (`active`) tab.

use crate::ids::{SessionId, WindowId};
use serde::{Deserialize, Serialize};

/// A window holds an ordered, always-non-empty list of session tabs and the
/// currently-selected one. The `active` session is always a member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// This window's stable identifier.
    pub id: WindowId,
    /// Tab order; non-empty for as long as the window exists.
    pub sessions: Vec<SessionId>,
    /// The selected tab; always an element of `sessions`.
    pub active: SessionId,
}

impl Window {
    // These tab helpers are consumed by the `Workspace` operations added on top
    // of this module. The attribute keeps the library-only lint gate green until
    // those callers exist and can be removed once they do.
    /// Removes `session` from the tab list, reassigning `active` per the
    /// active-tab reassignment rule: if the removed tab was active and siblings
    /// remain, the new active is the tab at `min(removed_index, new_len - 1)`.
    /// Returns `true` when the window is now empty and the caller must remove
    /// it.
    #[allow(dead_code)]
    pub(crate) fn remove_session(&mut self, session: SessionId) -> bool {
        let Some(idx) = self.sessions.iter().position(|&s| s == session) else {
            return false;
        };
        self.sessions.remove(idx);
        if self.sessions.is_empty() {
            return true;
        }
        if self.active == session {
            self.active = self.sessions[idx.min(self.sessions.len() - 1)];
        }
        false
    }

    /// Inserts `session` at `index` (clamped to `[0, len]`) and makes it active
    /// (an arriving session becomes the active tab).
    #[allow(dead_code)]
    pub(crate) fn insert_session(&mut self, session: SessionId, index: usize) {
        let clamped = index.min(self.sessions.len());
        self.sessions.insert(clamped, session);
        self.active = session;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{SessionId, WindowId};

    fn sid(n: u128) -> SessionId {
        SessionId(uuid::Uuid::from_u128(n))
    }
    fn wid(n: u128) -> WindowId {
        WindowId(uuid::Uuid::from_u128(n))
    }

    #[test]
    fn remove_non_active_keeps_active() {
        let mut w = Window { id: wid(1), sessions: vec![sid(10), sid(11), sid(12)], active: sid(10) };
        assert!(!w.remove_session(sid(11)));
        assert_eq!(w.sessions, vec![sid(10), sid(12)]);
        assert_eq!(w.active, sid(10));
    }

    #[test]
    fn remove_active_reassigns_to_the_right_neighbor() {
        let mut w = Window { id: wid(1), sessions: vec![sid(10), sid(11), sid(12)], active: sid(11) };
        assert!(!w.remove_session(sid(11)));
        assert_eq!(w.active, sid(12), "min(removed_index=1, new_len-1=1) -> sid(12)");
    }

    #[test]
    fn remove_rightmost_active_falls_back_to_last() {
        let mut w = Window { id: wid(1), sessions: vec![sid(10), sid(11), sid(12)], active: sid(12) };
        w.remove_session(sid(12));
        assert_eq!(w.active, sid(11), "min(2, 1) -> sid(11)");
    }

    #[test]
    fn remove_last_member_reports_emptied() {
        let mut w = Window { id: wid(1), sessions: vec![sid(10)], active: sid(10) };
        assert!(w.remove_session(sid(10)));
        assert!(w.sessions.is_empty());
    }

    #[test]
    fn insert_session_clamps_and_activates() {
        let mut w = Window { id: wid(1), sessions: vec![sid(10), sid(11)], active: sid(10) };
        w.insert_session(sid(12), 99);
        assert_eq!(w.sessions, vec![sid(10), sid(11), sid(12)]);
        assert_eq!(w.active, sid(12), "an arriving session becomes active");
        w.insert_session(sid(13), 0);
        assert_eq!(w.sessions, vec![sid(13), sid(10), sid(11), sid(12)]);
        assert_eq!(w.active, sid(13));
    }
}
