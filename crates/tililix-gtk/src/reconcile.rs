//! The id→widget seam: applying a `ChangeSummary` to the GTK view.
//!
//! The model (`Workspace`) holds only ids; this module resolves them against
//! `Application`'s registries and reparents live terminals. `plan_reconcile`
//! and `merge_summaries` are pure and unit-tested; `apply` is effectful.

use tililix_core::{ChangeSummary, SessionId, WindowId};

/// One ordered view action derived from a `ChangeSummary`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // consumed by the effectful reconciler.
pub(crate) enum ReconcileStep {
    /// Build and register a window shell.
    CreateWindow(WindowId),
    /// Build, register, and append a session tab.
    CreateSession(SessionId),
    /// Rebuild a session's `GtkPaned` tree from the model, reparenting terminals.
    RelayoutSession(SessionId),
    /// Reconcile a window's tab membership, order, and `active`.
    RestripWindow(WindowId),
    /// Recompute a session's effective title (no-op until title overrides land).
    Retitle(SessionId),
    /// Tear a session tab down (terminals already reparented on a move).
    RemoveSession(SessionId),
    /// Tear a window down.
    RemoveWindow(WindowId),
}

/// Orders the reconcile actions a summary implies.
///
/// Invariant order (each explained by the seam's correctness needs):
/// creates (windows before their sessions) → relayouts (a session must exist
/// before its layout is read; a moved terminal must be reparented into its new
/// home before any teardown could destroy it) → restrips → retitles → removes
/// (sessions before windows) — removes last so a terminal moved *out* of a
/// session is reparented by some relayout before any teardown runs.
#[allow(dead_code)] // consumed by the effectful reconciler.
pub(crate) fn plan_reconcile(s: &ChangeSummary) -> Vec<ReconcileStep> {
    let mut steps = Vec::new();
    steps.extend(
        s.created_windows
            .iter()
            .copied()
            .map(ReconcileStep::CreateWindow),
    );
    steps.extend(
        s.created_sessions
            .iter()
            .copied()
            .map(ReconcileStep::CreateSession),
    );
    steps.extend(
        s.relayout
            .iter()
            .copied()
            .map(ReconcileStep::RelayoutSession),
    );
    steps.extend(s.restrip.iter().copied().map(ReconcileStep::RestripWindow));
    steps.extend(s.retitle.iter().copied().map(ReconcileStep::Retitle));
    steps.extend(
        s.removed_sessions
            .iter()
            .copied()
            .map(ReconcileStep::RemoveSession),
    );
    steps.extend(
        s.removed_windows
            .iter()
            .copied()
            .map(ReconcileStep::RemoveWindow),
    );
    steps
}

/// Merges composed-gesture summaries into one, so a session created by an
/// earlier op and removed by a later one (a transient) cancels and never
/// renders. `created` and `removed` are set-differenced; every other field is
/// unioned and deduped.
#[allow(dead_code)] // used by the composed drag gestures.
pub(crate) fn merge_summaries(parts: &[ChangeSummary]) -> ChangeSummary {
    use std::collections::HashSet;
    let mut created_windows: Vec<WindowId> = Vec::new();
    let mut removed_windows: Vec<WindowId> = Vec::new();
    let mut created_sessions: Vec<SessionId> = Vec::new();
    let mut removed_sessions: Vec<SessionId> = Vec::new();
    let mut relayout: Vec<SessionId> = Vec::new();
    let mut restrip: Vec<WindowId> = Vec::new();
    let mut retitle: Vec<SessionId> = Vec::new();
    let mut new_pane = None;
    for p in parts {
        created_windows.extend(&p.created_windows);
        removed_windows.extend(&p.removed_windows);
        created_sessions.extend(&p.created_sessions);
        removed_sessions.extend(&p.removed_sessions);
        relayout.extend(&p.relayout);
        restrip.extend(&p.restrip);
        retitle.extend(&p.retitle);
        new_pane = new_pane.or(p.new_pane);
    }
    // Cancel transients: an id both created and removed nets to nothing.
    let cw: HashSet<_> = created_windows.iter().copied().collect();
    let rw: HashSet<_> = removed_windows.iter().copied().collect();
    let cs: HashSet<_> = created_sessions.iter().copied().collect();
    let rs: HashSet<_> = removed_sessions.iter().copied().collect();
    fn dedup<T: Copy + std::hash::Hash + Eq>(mut v: Vec<T>) -> Vec<T> {
        let mut seen = HashSet::new();
        v.retain(|x| seen.insert(*x));
        v
    }
    ChangeSummary {
        created_windows: dedup(
            created_windows
                .into_iter()
                .filter(|w| !rw.contains(w))
                .collect(),
        ),
        removed_windows: dedup(
            removed_windows
                .into_iter()
                .filter(|w| !cw.contains(w))
                .collect(),
        ),
        created_sessions: dedup(
            created_sessions
                .into_iter()
                .filter(|s| !rs.contains(s))
                .collect(),
        ),
        removed_sessions: dedup(
            removed_sessions
                .into_iter()
                .filter(|s| !cs.contains(s))
                .collect(),
        ),
        relayout: dedup(relayout),
        restrip: dedup(restrip),
        retitle: dedup(retitle),
        new_pane,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tililix_core::{ChangeSummary, SessionId, WindowId};
    use uuid::Uuid;

    fn sid(n: u128) -> SessionId {
        SessionId(Uuid::from_u128(n))
    }
    fn wid(n: u128) -> WindowId {
        WindowId(Uuid::from_u128(n))
    }

    #[test]
    fn steps_are_ordered_create_before_relayout_before_remove() {
        // A cross-window move-then-empty summary: dest window/session created,
        // target relaid out, source window removed. Creates must precede the
        // relayout that reparents into them; removes must come last so a moved
        // terminal is reparented out before any teardown runs.
        let summary = ChangeSummary {
            created_windows: vec![wid(1)],
            created_sessions: vec![sid(2)],
            relayout: vec![sid(3)],
            restrip: vec![wid(4)],
            retitle: vec![sid(5)],
            removed_sessions: vec![sid(6)],
            removed_windows: vec![wid(7)],
            ..Default::default()
        };
        let steps = plan_reconcile(&summary);
        let kind_index = |k: fn(&ReconcileStep) -> bool| steps.iter().position(k).expect("present");
        let create_win = kind_index(|s| matches!(s, ReconcileStep::CreateWindow(_)));
        let create_ses = kind_index(|s| matches!(s, ReconcileStep::CreateSession(_)));
        let relayout = kind_index(|s| matches!(s, ReconcileStep::RelayoutSession(_)));
        let restrip = kind_index(|s| matches!(s, ReconcileStep::RestripWindow(_)));
        let retitle = kind_index(|s| matches!(s, ReconcileStep::Retitle(_)));
        let rem_ses = kind_index(|s| matches!(s, ReconcileStep::RemoveSession(_)));
        let rem_win = kind_index(|s| matches!(s, ReconcileStep::RemoveWindow(_)));
        assert!(create_win < create_ses, "windows before their sessions");
        assert!(
            create_ses < relayout,
            "a session exists before its layout reconciles"
        );
        assert!(
            relayout < restrip,
            "panes reparented before the strip is reordered"
        );
        assert!(restrip < retitle);
        assert!(
            retitle < rem_ses,
            "removes come last so moved terminals reparent first"
        );
        assert!(rem_ses < rem_win, "sessions torn down before their window");
    }

    #[test]
    fn merge_prefers_created_minus_removed() {
        // A transient session that is created then removed within one composed
        // gesture must net to neither create nor remove, so no tab flickers.
        let a = ChangeSummary {
            created_sessions: vec![sid(1)],
            restrip: vec![wid(9)],
            ..Default::default()
        };
        let b = ChangeSummary {
            removed_sessions: vec![sid(1)],
            relayout: vec![sid(2)],
            restrip: vec![wid(9)],
            ..Default::default()
        };
        let m = merge_summaries(&[a, b]);
        assert!(
            !m.created_sessions.contains(&sid(1)),
            "created-then-removed cancels"
        );
        assert!(!m.removed_sessions.contains(&sid(1)));
        assert!(m.relayout.contains(&sid(2)));
        assert_eq!(
            m.restrip.iter().filter(|w| **w == wid(9)).count(),
            1,
            "restrip deduped"
        );
    }
}
