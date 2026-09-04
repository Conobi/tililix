//! The id→widget seam: applying a `ChangeSummary` to the GTK view.
//!
//! The model (`Workspace`) holds only ids; this module resolves them against
//! `Application`'s registries and reparents live terminals. `plan_reconcile`
//! and `merge_summaries` are pure and unit-tested; `apply` is effectful.

use crate::application::Application;
use gtk4::prelude::*;
use tililix_core::{ChangeSummary, PaneId, SessionId, WindowId};

/// One ordered view action derived from a `ChangeSummary`.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// Update context badge + border visuals for a session.
    RecontextSession(SessionId),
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
/// home before any teardown could destroy it) → restrips → retitles →
/// recontexts → removes (sessions before windows) — removes last so a terminal
/// moved *out* of a session is reparented by some relayout before any teardown
/// runs.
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
        s.recontext
            .iter()
            .copied()
            .map(ReconcileStep::RecontextSession),
    );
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
pub(crate) fn merge_summaries(parts: &[ChangeSummary]) -> ChangeSummary {
    use std::collections::HashSet;
    let mut created_windows: Vec<WindowId> = Vec::new();
    let mut removed_windows: Vec<WindowId> = Vec::new();
    let mut created_sessions: Vec<SessionId> = Vec::new();
    let mut removed_sessions: Vec<SessionId> = Vec::new();
    let mut relayout: Vec<SessionId> = Vec::new();
    let mut restrip: Vec<WindowId> = Vec::new();
    let mut retitle: Vec<SessionId> = Vec::new();
    let mut recontext: Vec<SessionId> = Vec::new();
    let mut new_pane = None;
    for p in parts {
        created_windows.extend(&p.created_windows);
        removed_windows.extend(&p.removed_windows);
        created_sessions.extend(&p.created_sessions);
        removed_sessions.extend(&p.removed_sessions);
        relayout.extend(&p.relayout);
        restrip.extend(&p.restrip);
        retitle.extend(&p.retitle);
        recontext.extend(&p.recontext);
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
        recontext: dedup(recontext),
        new_pane,
        ..Default::default()
    }
}

/// Applies a `ChangeSummary` to the GTK view, resolving ids to widgets and
/// reparenting live terminals. Runs the steps `plan_reconcile` orders, then a
/// single workspace-membership orphan sweep that reaps closed panes. Holds no
/// `workspace`/registry borrow across a GTK call.
pub(crate) fn apply(app: &Application, summary: &ChangeSummary) {
    for step in plan_reconcile(summary) {
        match step {
            ReconcileStep::CreateWindow(wid) => create_window(app, wid),
            ReconcileStep::CreateSession(sid) => create_session(app, sid),
            ReconcileStep::RelayoutSession(sid) => relayout_session(app, sid),
            ReconcileStep::RestripWindow(wid) => restrip_window(app, wid),
            ReconcileStep::Retitle(_sid) => { /* title overrides land in a later phase. */ }
            ReconcileStep::RecontextSession(sid) => recontext_session(app, sid),
            ReconcileStep::RemoveSession(sid) => remove_session(app, sid),
            ReconcileStep::RemoveWindow(wid) => remove_window(app, wid),
        }
    }
    orphan_sweep(app, summary);
}

/// Applies a graft `ChangeSummary` whose source session is owned by the
/// tab-DnD transport, never by the reconciler.
///
/// Identical to [`apply`] — the same ordered step loop and the same closing
/// [`orphan_sweep`] — except the transport-owned source is left for the husk
/// (a tab drag) or the drop handler's `close_page` idle (a title drag) to
/// dispose:
///
/// - `RelayoutSession(target)` reparents the source's terminals into the target
///   via the cross-session `find_terminal` → `lift_terminal` → `adopt_terminal`
///   branch of `reconcile_layout`; this is the reparent that empties the source.
/// - `RemoveSession(source)` only drops the registry entry
///   (`unregister_session`) — the emptied `SessionWidget` shell stays **alive
///   and parented** on its detached page, which the husk owns. It is never
///   gtk-destroyed or `close_page`d here.
/// - `RestripWindow(source_win)` / `RemoveWindow(source_win)` are no-ops: the
///   graft summary names no window but the source's, and the husk / the
///   `close_if_empty` idle owns that window.
///
/// The orphan sweep finds nothing to reap for a graft — every source pane is
/// now live under `target` ⇒ present in `pane_ids()` — so it cannot destroy a
/// grafted shell. Holds no `workspace`/registry borrow across a GTK call.
pub(crate) fn apply_graft(
    app: &Application,
    summary: &ChangeSummary,
    transport_owned_source: SessionId,
) {
    for step in plan_reconcile(summary) {
        match step {
            ReconcileStep::CreateWindow(wid) => create_window(app, wid),
            ReconcileStep::CreateSession(sid) => create_session(app, sid),
            ReconcileStep::RelayoutSession(sid) => relayout_session(app, sid),
            // The source window belongs to the transport; never restrip it here.
            ReconcileStep::RestripWindow(_wid) => {}
            ReconcileStep::Retitle(_sid) => { /* title overrides land in a later phase. */ }
            ReconcileStep::RecontextSession(sid) => recontext_session(app, sid),
            ReconcileStep::RemoveSession(sid) => {
                if sid == transport_owned_source {
                    // Drop only the registry entry — the husk keeps the emptied
                    // shell alive on its detached page and owns its disposal.
                    app.unregister_session(sid);
                } else {
                    remove_session(app, sid);
                }
            }
            // The transport (husk / `close_if_empty` idle) owns the source window.
            ReconcileStep::RemoveWindow(_wid) => {}
        }
    }
    orphan_sweep(app, summary);
}

/// Applies a tear-off summary to a window libadwaita has **already created**.
///
/// The genuine tab tear-off (`create-window`) hands us a live window whose tab
/// strip already holds the torn-off session's page: libadwaita transferred that
/// page — its `SessionWidget`, its terminals, its still-registered `SessionId`
/// — intact, with no reparent. So unlike [`apply`], this must NOT build another
/// window for `created_windows` (that would duplicate libadwaita's), and there
/// is no `CreateSession`/`RelayoutSession` for the moved session (its widgets
/// never left their session shell).
///
/// It therefore only:
/// - registers `new_window` under the `WindowId` that
///   `tear_off_session_to_new_window` minted (so later reconciles resolve it),
///   and
/// - runs `RestripWindow(source)` to fix the *source* window's tab order and
///   `active` after the tab left.
///
/// The closing [`orphan_sweep`] reaps nothing: the torn-off session still exists
/// in the model, so every one of its panes stays live in `pane_ids()`. Holds no
/// `workspace`/registry borrow across a GTK call.
pub(crate) fn apply_tear_off(
    app: &Application,
    summary: &ChangeSummary,
    new_window: &crate::window::Window,
) {
    // The torn-off session's SessionWidget moved intact with the libadwaita page
    // transfer, so there is no CreateSession/relayout for it; and libadwaita
    // already built the window, so CreateWindow must NOT build another.
    let Some(new_wid) = summary.created_windows.first().copied() else {
        log::error!("apply_tear_off: summary created no window; presenting as-is");
        return;
    };
    new_window.set_window_id(new_wid);
    app.register_window(new_wid, new_window);
    for step in plan_reconcile(summary) {
        match step {
            ReconcileStep::CreateWindow(_wid) => { /* libadwaita already made it; registered above */
            }
            ReconcileStep::CreateSession(sid) => create_session(app, sid), // none expected, but safe
            ReconcileStep::RelayoutSession(sid) => relayout_session(app, sid), // none expected
            ReconcileStep::RestripWindow(wid) => restrip_window(app, wid), // fixes the source strip
            ReconcileStep::Retitle(_sid) => {}
            ReconcileStep::RecontextSession(sid) => recontext_session(app, sid),
            ReconcileStep::RemoveSession(sid) => remove_session(app, sid),
            ReconcileStep::RemoveWindow(wid) => remove_window(app, wid),
        }
    }
    orphan_sweep(app, summary);
}

/// Builds, registers, and presents a real (realized) window shell for `wid`.
///
/// Its sessions arrive as separate `CreateSession` steps.
fn create_window(app: &Application, wid: WindowId) {
    let window = crate::window::Window::new_empty(app);
    window.set_window_id(wid);
    app.register_window(wid, &window);
    window.present();
}

/// Appends the session's tab, then **immediately** relayouts it.
///
/// The core ops emit `created_sessions` without a paired `relayout`, so the
/// freshly-built empty `SessionWidget` gets its pane tree here from
/// `workspace.session(sid).layout` — otherwise a new tab / torn-off pane opens
/// blank. A brand-new session's single pane has a fresh id, so the relayout's
/// `find_terminal` misses and spawns a fresh shell; a torn-off pane's id is live
/// under the source session, so it is located and reparented in.
fn create_session(app: &Application, sid: SessionId) {
    let win_id = {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.windows()
            .iter()
            .find(|w| w.sessions.contains(&sid))
            .map(|w| w.id)
    };
    let Some(win_id) = win_id else {
        log::warn!("create_session: no model window holds the session");
        return;
    };
    let Some(window) = app.window_widget(win_id) else {
        log::warn!("create_session: window widget not registered");
        return;
    };
    window.append_registered_session(app, sid);

    // Does this fresh session adopt a live pane (a tear-off) or spawn its own?
    // A torn-off pane's terminal is still registered under its source session, so
    // `find_terminal` resolves it; a brand-new tab's pane id is fresh and resolves
    // nowhere. Check before the relayout below reparents it into this session.
    let leaves = {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.session(sid)
            .map(|s| s.layout.leaves())
            .unwrap_or_default()
    };
    let adopts_a_live_pane = leaves
        .iter()
        .any(|id| crate::session::find_terminal(*id).is_some());

    relayout_session(app, sid);

    // Only the adopt case needs the idle re-attach: the adopted wrapper attaches
    // during the relayout above but is then detached from the page as the drop
    // and tab machinery settle. Re-running the layout on the next idle — once the
    // drop has settled and the page has a size — lets the reconcile's REUSE path
    // re-attach the still-registered wrapper into the now-mapped page, which then
    // allocates and paints normally. A freshly spawned terminal is unaffected, so
    // a plain new tab skips this redundant second reconcile + repaint.
    if adopts_a_live_pane {
        let app = app.clone();
        glib::idle_add_local_once(move || {
            relayout_session(&app, sid);
            if let Some(sw) = app.session_widget(sid) {
                sw.force_repaint_all();
            }
        });
    }
}

/// Rebuilds a session's `GtkPaned` tree from the model's layout.
fn relayout_session(app: &Application, sid: SessionId) {
    let layout = {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.session(sid).map(|s| s.layout.clone())
    };
    if let (Some(layout), Some(sw)) = (layout, app.session_widget(sid)) {
        sw.reconcile_layout(&layout);
    }
}

/// Reconciles a window's tab strip (membership, order, and `active`).
fn restrip_window(app: &Application, wid: WindowId) {
    let model_window = {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.window(wid).cloned()
    };
    if let (Some(model_window), Some(window)) = (model_window, app.window_widget(wid)) {
        window.reconcile_tab_strip(&model_window, app);
    }
}

/// Updates context badge and border visuals for a session.
fn recontext_session(app: &Application, sid: SessionId) {
    if let Some(session) = app.session_widget(sid) {
        session.update_context_visuals();
    }
}

/// Reaps the panes a summary's relayouts left orphaned.
///
/// A pane strands only when a leaf is closed out of a session that itself
/// survives — a `relayout` target whose terminal is still registered but has
/// left `pane_ids()`. Everything else orphans nothing: a moved pane stays live
/// (kept for its destination to reparent), and a removed session's terminals are
/// torn down by `remove_session`. So a summary with no `relayout` needs no sweep,
/// and one with a relayout only needs to scan those sessions — which keeps rapid
/// tab creation off the old whole-app scan. Still distinguishes closed from moved
/// against authoritative workspace membership; holds no borrow across `drop_pane`.
///
/// Depends on an invariant every current op upholds: any op that closes a pane
/// while keeping its session alive names that session in `relayout`. A future
/// pane-closing op that omits its `relayout` entry would leak that shell here —
/// keep the entry, or widen this sweep.
fn orphan_sweep(app: &Application, summary: &ChangeSummary) {
    if summary.relayout.is_empty() {
        return;
    }
    let live: std::collections::HashSet<PaneId> = {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.pane_ids().into_iter().collect()
    };
    for sid in &summary.relayout {
        let Some(session) = app.session_widget(*sid) else {
            continue;
        };
        // `registered_pane_ids` ends its borrow before `drop_pane` re-enters GTK.
        let mut reaped_any = false;
        for id in session.registered_pane_ids() {
            if !live.contains(&id) {
                session.drop_pane(id);
                reaped_any = true;
            }
        }
        // A reaped pane leaves a gap in the survivors' accessible numbering
        // (`reconcile_layout`'s re-index ran before this sweep removed the
        // orphan), so re-index whenever this session actually lost a pane.
        if reaped_any {
            session.update_pane_accessible_indices();
        }
    }
}

/// Removes a session's tab: tears the widget down (dropping its terminals reaps
/// their shells), drops it from the registry, and closes its `adw::TabPage` —
/// **unless** the origin guard says a user tab-close is already completing it.
///
/// A *moved* session never reaches here (its terminals were `lift`ed out, and a
/// transport-owned graft source is handled by [`apply_graft`]); by a real close
/// its registries hold only the shells this teardown reaps.
///
/// The page close is skipped when `app.closing_from_ui() == Some(sid)`:
/// libadwaita is finishing the user's close via `close_page_finish`, so calling
/// `close_page` again would double-close/loop. For a model-originated removal
/// (last pane closed, window emptied) the guard is unset and the page is closed
/// here; that `close_page` re-enters `connect_close_page`, which finds the
/// session already gone from the workspace and just completes it. The page is
/// located by iterating every view (never `tab_view.page(widget)`, which panics
/// on a non-child). No `RefCell`/registry borrow is held across a GTK call.
fn remove_session(app: &Application, sid: SessionId) {
    let Some(session) = app.session_widget(sid) else {
        // Already unregistered — a transport-owned graft source, or a double
        // removal. Nothing to tear down.
        return;
    };
    let close_the_page = app.closing_from_ui() != Some(sid);

    session.tear_down();
    app.unregister_session(sid);

    if close_the_page {
        let widget = session.upcast_ref::<gtk4::Widget>();
        if let Some((view, page)) = crate::window::find_page_in_any_view(widget) {
            view.close_page(&page);
        } else {
            log::debug!("remove_session: no page found for {sid:?} (already detached)");
        }
    }
}

/// Tears a window down: drops it from the registry and closes it. When the model
/// reaches zero windows the last GTK window closes and GApplication quits
/// (workspace-emptiness = quit).
///
/// A no-op when the window is already unregistered — a WM close-request removes
/// the window from the registry before it applies, so the window's own GTK close
/// is already in flight and `remove_window` must not re-enter it. No
/// `RefCell`/registry borrow is held across the GTK close.
fn remove_window(app: &Application, wid: WindowId) {
    let Some(window) = app.window_widget(wid) else {
        log::debug!("remove_window: window {wid:?} not registered (close already in flight)");
        return;
    };
    app.unregister_window(wid);
    window.tear_down();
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
            recontext: vec![sid(8)],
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
        let recontext = kind_index(|s| matches!(s, ReconcileStep::RecontextSession(_)));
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
        assert!(retitle < recontext, "recontext comes after retitle");
        assert!(recontext < rem_ses, "recontext comes before removes");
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
