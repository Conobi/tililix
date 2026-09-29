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
    /// Re-emit a session's effective title (custom or automatic).
    Retitle(SessionId),
    /// Update context badge + border visuals for a session.
    RecontextSession(SessionId),
    /// Re-apply one pane's scheme from its `leaf.profile`, then its context.
    ReprofilePane(SessionId, PaneId),
    /// Re-resolve one pane's badge/border from `Session::resolve_context`.
    RecontextPane(SessionId, PaneId),
    /// Queue the focus grab for `layout.focused` and refresh focus visuals.
    RefocusSession(SessionId),
    /// Re-apply wrapper visibility and focusability from `session.maximized`.
    RemaximizeSession(SessionId),
    /// Tear a session tab down (terminals already reparented on a move).
    RemoveSession(SessionId),
    /// Tear a window down.
    RemoveWindow(WindowId),
}

/// Orders the reconcile actions a summary implies.
///
/// Invariant order of the ten step kinds (each explained by the seam's
/// correctness needs): creates (windows before their sessions) → relayouts (a
/// session must exist before its layout is read; a moved terminal must be
/// reparented into its new home before any teardown could destroy it) →
/// restrips → retitles → reprofiles (a pane's scheme settles before any
/// context pass, since context colours harmonize against that scheme) →
/// session recontexts → pane recontexts → refocuses → remaximizes (focus and
/// maximize act on the final structural and visual tree; remaximize is the last
/// visibility write) → removes (sessions before windows) — removes last so a
/// terminal moved *out* of a session is reparented by some relayout before any
/// teardown runs.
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
        s.reprofile
            .iter()
            .copied()
            .map(|(sid, pid)| ReconcileStep::ReprofilePane(sid, pid)),
    );
    steps.extend(
        s.recontext
            .iter()
            .copied()
            .map(ReconcileStep::RecontextSession),
    );
    steps.extend(
        s.recontext_panes
            .iter()
            .copied()
            .map(|(sid, pid)| ReconcileStep::RecontextPane(sid, pid)),
    );
    steps.extend(s.refocus.iter().copied().map(ReconcileStep::RefocusSession));
    steps.extend(
        s.remaximize
            .iter()
            .copied()
            .map(ReconcileStep::RemaximizeSession),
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
/// unioned and deduped. It then applies the drop rules: every session-keyed
/// entry whose session is in the pre-difference union of `removed_sessions`,
/// and every `restrip` whose window is in the `removed_windows` union, is
/// dropped — so nothing is ever planned against a session or window that some
/// part of the gesture tore down, transients included. `new_pane` follows the
/// same drop rule and then resolves last-wins among the survivors.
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
    let mut recontext_panes: Vec<(SessionId, PaneId)> = Vec::new();
    let mut reprofile: Vec<(SessionId, PaneId)> = Vec::new();
    let mut remaximize: Vec<SessionId> = Vec::new();
    let mut refocus: Vec<SessionId> = Vec::new();
    for p in parts {
        created_windows.extend(&p.created_windows);
        removed_windows.extend(&p.removed_windows);
        created_sessions.extend(&p.created_sessions);
        removed_sessions.extend(&p.removed_sessions);
        relayout.extend(&p.relayout);
        restrip.extend(&p.restrip);
        retitle.extend(&p.retitle);
        recontext.extend(&p.recontext);
        recontext_panes.extend(&p.recontext_panes);
        reprofile.extend(&p.reprofile);
        remaximize.extend(&p.remaximize);
        refocus.extend(&p.refocus);
    }
    // Removal unions computed *before* the set-difference: the drop rules key
    // on every session/window any part removed, transients included.
    let removed_session_union: HashSet<SessionId> = removed_sessions.iter().copied().collect();
    let removed_window_union: HashSet<WindowId> = removed_windows.iter().copied().collect();
    let keep_session = |s: &SessionId| !removed_session_union.contains(s);
    let keep_window = |w: &WindowId| !removed_window_union.contains(w);
    let keep_pane = |(s, _): &(SessionId, PaneId)| keep_session(s);

    // `new_pane`: first drop every part's entry whose session is in the removed
    // union, then the last survivor wins (the later split is the one acted on).
    let new_pane = parts.iter().filter_map(|p| p.new_pane).rfind(keep_pane);

    // Cancel transients: an id both created and removed nets to nothing.
    let cw: HashSet<_> = created_windows.iter().copied().collect();
    let cs: HashSet<_> = created_sessions.iter().copied().collect();
    fn dedup<T: Copy + std::hash::Hash + Eq>(mut v: Vec<T>) -> Vec<T> {
        let mut seen = HashSet::new();
        v.retain(|x| seen.insert(*x));
        v
    }
    ChangeSummary {
        created_windows: dedup(created_windows.into_iter().filter(keep_window).collect()),
        removed_windows: dedup(
            removed_windows
                .into_iter()
                .filter(|w| !cw.contains(w))
                .collect(),
        ),
        created_sessions: dedup(created_sessions.into_iter().filter(keep_session).collect()),
        removed_sessions: dedup(
            removed_sessions
                .into_iter()
                .filter(|s| !cs.contains(s))
                .collect(),
        ),
        relayout: dedup(relayout.into_iter().filter(keep_session).collect()),
        restrip: dedup(restrip.into_iter().filter(keep_window).collect()),
        retitle: dedup(retitle.into_iter().filter(keep_session).collect()),
        recontext: dedup(recontext.into_iter().filter(keep_session).collect()),
        recontext_panes: dedup(recontext_panes.into_iter().filter(keep_pane).collect()),
        reprofile: dedup(reprofile.into_iter().filter(keep_pane).collect()),
        remaximize: dedup(remaximize.into_iter().filter(keep_session).collect()),
        refocus: dedup(refocus.into_iter().filter(keep_session).collect()),
        new_pane,
    }
}

/// RAII holder of the reconcile re-entrancy guard: set for the whole duration
/// of a reconcile so every view→model signal handler returns early. Restores
/// the previous value on drop, so a nested apply (an idle-queued apply running
/// inside another) cannot clear the outer guard early.
pub(crate) struct ApplyGuard<'a> {
    flag: &'a std::cell::Cell<bool>,
    was: bool,
}

impl<'a> ApplyGuard<'a> {
    /// Sets `flag` and remembers its previous value.
    pub(crate) fn enter(flag: &'a std::cell::Cell<bool>) -> Self {
        let was = flag.get();
        flag.set(true);
        Self { flag, was }
    }
}

impl Drop for ApplyGuard<'_> {
    fn drop(&mut self) {
        self.flag.set(self.was);
    }
}

/// Re-emits the session's effective title so its tab and the header pick up a
/// changed custom title.
fn retitle_session(app: &Application, sid: SessionId) {
    if let Some(session) = app.session_widget(sid) {
        let title = session.focused_title();
        session.emit_by_name::<()>("focused-title-changed", &[&title]);
    }
}

/// Applies a `ChangeSummary` to the GTK view, resolving ids to widgets and
/// reparenting live terminals. Runs the steps `plan_reconcile` orders, then a
/// single workspace-membership orphan sweep that reaps closed panes and a
/// release of the public numbers of panes the model dropped. Holds no
/// `workspace`/registry borrow across a GTK call. Holds the `applying` guard
/// for its whole duration.
pub(crate) fn apply(app: &Application, summary: &ChangeSummary) {
    let _guard = ApplyGuard::enter(app.applying_flag());
    for step in plan_reconcile(summary) {
        match step {
            ReconcileStep::CreateWindow(wid) => create_window(app, wid),
            ReconcileStep::CreateSession(sid) => create_session(app, sid),
            ReconcileStep::RelayoutSession(sid) => relayout_session(app, sid),
            ReconcileStep::RestripWindow(wid) => restrip_window(app, wid),
            ReconcileStep::Retitle(sid) => retitle_session(app, sid),
            ReconcileStep::RecontextSession(sid) => recontext_session(app, sid),
            ReconcileStep::ReprofilePane(sid, pid) => reprofile_pane(app, sid, pid),
            ReconcileStep::RecontextPane(sid, pid) => recontext_pane(app, sid, pid),
            ReconcileStep::RefocusSession(sid) => refocus_session(app, sid),
            ReconcileStep::RemaximizeSession(sid) => remaximize_session(app, sid),
            ReconcileStep::RemoveSession(sid) => remove_session(app, sid),
            ReconcileStep::RemoveWindow(wid) => remove_window(app, wid),
        }
    }
    orphan_sweep(app, summary);
    app.release_pane_numbers();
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
/// grafted shell. Pane numbers are released as in [`apply`]; grafted panes
/// keep theirs. Holds no `workspace`/registry borrow across a GTK call.
/// Holds the `applying` guard for its whole duration.
pub(crate) fn apply_graft(
    app: &Application,
    summary: &ChangeSummary,
    transport_owned_source: SessionId,
) {
    let _guard = ApplyGuard::enter(app.applying_flag());
    for step in plan_reconcile(summary) {
        match step {
            ReconcileStep::CreateWindow(wid) => create_window(app, wid),
            ReconcileStep::CreateSession(sid) => create_session(app, sid),
            ReconcileStep::RelayoutSession(sid) => relayout_session(app, sid),
            // The source window belongs to the transport; never restrip it here.
            ReconcileStep::RestripWindow(_wid) => {}
            ReconcileStep::Retitle(sid) => retitle_session(app, sid),
            ReconcileStep::RecontextSession(sid) => recontext_session(app, sid),
            ReconcileStep::ReprofilePane(sid, pid) => reprofile_pane(app, sid, pid),
            ReconcileStep::RecontextPane(sid, pid) => recontext_pane(app, sid, pid),
            ReconcileStep::RefocusSession(sid) => refocus_session(app, sid),
            ReconcileStep::RemaximizeSession(sid) => remaximize_session(app, sid),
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
    app.release_pane_numbers();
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
/// in the model, so every one of its panes stays live in `pane_ids()` and
/// keeps its public number. Holds no `workspace`/registry borrow across a GTK
/// call. Holds the `applying` guard for its whole duration.
pub(crate) fn apply_tear_off(
    app: &Application,
    summary: &ChangeSummary,
    new_window: &crate::window::Window,
) {
    let _guard = ApplyGuard::enter(app.applying_flag());
    // The torn-off session's SessionWidget moved intact with the libadwaita page
    // transfer, so there is no CreateSession/relayout for it; and libadwaita
    // already built the window, so CreateWindow must NOT build another.
    let Some(new_wid) = summary.created_windows.first().copied() else {
        log::error!("apply_tear_off: summary created no window; presenting as-is");
        return;
    };
    new_window.set_window_id(new_wid);
    app.register_window(new_wid, new_window);
    new_window.refresh_active_session(app);
    for step in plan_reconcile(summary) {
        match step {
            ReconcileStep::CreateWindow(_wid) => { /* libadwaita already made it; registered above */
            }
            ReconcileStep::CreateSession(sid) => create_session(app, sid), // none expected, but safe
            ReconcileStep::RelayoutSession(sid) => relayout_session(app, sid), // none expected
            ReconcileStep::RestripWindow(wid) => restrip_window(app, wid), // fixes the source strip
            ReconcileStep::Retitle(sid) => retitle_session(app, sid),
            ReconcileStep::RecontextSession(sid) => recontext_session(app, sid),
            ReconcileStep::ReprofilePane(sid, pid) => reprofile_pane(app, sid, pid),
            ReconcileStep::RecontextPane(sid, pid) => recontext_pane(app, sid, pid),
            ReconcileStep::RefocusSession(sid) => refocus_session(app, sid),
            ReconcileStep::RemaximizeSession(sid) => remaximize_session(app, sid),
            ReconcileStep::RemoveSession(sid) => remove_session(app, sid),
            ReconcileStep::RemoveWindow(wid) => remove_window(app, wid),
        }
    }
    orphan_sweep(app, summary);
    app.release_pane_numbers();
}

/// Whether `sid` is the `active` tab of the window that holds it.
fn session_is_active(app: &Application, sid: SessionId) -> bool {
    let ws = app.workspace();
    let ws = ws.borrow();
    ws.windows().iter().any(|w| w.active == sid)
}

/// The window that lists `sid`, per the model.
fn window_of_session(app: &Application, sid: SessionId) -> Option<WindowId> {
    let ws = app.workspace();
    let ws = ws.borrow();
    ws.windows()
        .iter()
        .find(|w| w.sessions.contains(&sid))
        .map(|w| w.id)
}

/// Queues a keyboard-focus grab on `pane`'s terminal under the single
/// focus-grab gate and the idle-write rule.
///
/// Nothing is queued unless `sid` is its window's `active` session. The idle
/// closure captures ids only; when it runs it re-reads the model (the gate,
/// and that `pane` is still `layout.focused`), releases the borrow, and grabs
/// only if the terminal is not already the focus widget. A background tab
/// never steals focus, and a tab that lost `active` between queue and idle
/// does not either. The handler the grab fires then finds the guard clear and
/// its `focus_pane` is a `NoOp`.
pub(crate) fn queue_focus_grab(app: &Application, sid: SessionId, pane: PaneId) {
    if !session_is_active(app, sid) {
        log::debug!("focus grab for {sid:?}/{pane} skipped: not the active tab");
        return;
    }
    let app = app.clone();
    glib::idle_add_local_once(move || {
        let still_valid = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows().iter().any(|w| w.active == sid)
                && ws.session(sid).is_some_and(|s| s.layout.focused() == pane)
        };
        if !still_valid {
            return;
        }
        let Some(session) = app.session_widget(sid) else {
            return;
        };
        let Some(terminal) = session.terminal_for(pane) else {
            return;
        };
        if !terminal.is_focus() {
            terminal.grab_focus();
        }
    });
}

/// Queues `set_selected_page` for `sid` in window `wid` under the idle-write
/// rule: ids only, model re-read at idle time (`window.active == sid`), write
/// only if the selected page differs. The `selected-page` handler that fires
/// then finds the guard clear and its `activate_session` is a `NoOp`.
pub(crate) fn queue_select_page(app: &Application, wid: WindowId, sid: SessionId) {
    let app = app.clone();
    glib::idle_add_local_once(move || {
        let still_active = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.window(wid).is_some_and(|w| w.active == sid)
        };
        if !still_active {
            return;
        }
        let (Some(window), Some(session)) = (app.window_widget(wid), app.session_widget(sid))
        else {
            return;
        };
        window.select_session_page_if_needed(&session);
    });
}

/// Builds, registers, and presents a real (realized) window shell for `wid`,
/// then reconciles its tab strip from the model: a session that already has a
/// page elsewhere is transferred in; sessions that arrive as later
/// `CreateSession` steps are skipped (the strip reconcile is idempotent and
/// re-runs from those steps).
fn create_window(app: &Application, wid: WindowId) {
    let window = crate::window::Window::new_empty(app);
    window.set_window_id(wid);
    app.register_window(wid, &window);
    window.present();
    restrip_window(app, wid);
}

/// Appends the session's tab (queuing its selection to idle when the model
/// names it `active`), then **immediately** relayouts it.
///
/// The core ops emit `created_sessions` without a paired `relayout`, so the
/// freshly-built empty `SessionWidget` gets its pane tree here from
/// `workspace.session(sid).layout` — otherwise a new tab / torn-off pane opens
/// blank. A brand-new session's single pane has a fresh id, so the relayout's
/// `find_terminal` misses and spawns a fresh shell; a torn-off pane's id is live
/// under the source session, so it is located and reparented in.
fn create_session(app: &Application, sid: SessionId) {
    let Some(win_id) = window_of_session(app, sid) else {
        log::warn!("create_session: no model window holds the session");
        return;
    };
    let Some(window) = app.window_widget(win_id) else {
        log::warn!("create_session: window widget not registered");
        return;
    };
    window.append_registered_session(app, sid);
    if session_is_active(app, sid) {
        queue_select_page(app, win_id, sid);
    }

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
    window.refresh_active_session(app);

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

/// Rebuilds a session's `GtkPaned` tree from the model's layout (relayout
/// (a′)–(d) grow here in later steps), then queues the gated focus grab.
fn relayout_session(app: &Application, sid: SessionId) {
    let Some((widget, session)) = step_session(app, "relayout", sid) else {
        return;
    };
    widget.reconcile_layout(&session.layout);
    widget.ensure_pane_schemes(&session.layout);
    widget.update_context_visuals();
    widget.apply_maximize_visibility(session.maximized);
    widget.refresh_maximize_buttons(session.maximized);
    queue_focus_grab(app, sid, session.layout.focused());
}

/// Reconciles a window's tab strip (membership, order, and `active`), then
/// repaints every session's indicator and runs the active-session hook.
fn restrip_window(app: &Application, wid: WindowId) {
    let model_window = {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.window(wid).cloned()
    };
    let (Some(model_window), Some(window)) = (model_window, app.window_widget(wid)) else {
        log::debug!("restrip: window {wid:?} absent or unregistered; no-op");
        return;
    };
    window.reconcile_tab_strip(&model_window, app);
    if let Some(bar) = window.tab_bar() {
        crate::tab_bar::apply_tab_colors(&bar);
    }
    for sid in &model_window.sessions {
        if let Some(session) = app.session_widget(*sid) {
            session.update_session_indicator();
        }
    }
    window.refresh_active_session(app);
}

/// Updates context visuals for a session (session-wide indicator + per pane)
/// and the window-owned title mark, which reads the same `session.context`.
fn recontext_session(app: &Application, sid: SessionId) {
    let Some((widget, session)) = step_session(app, "recontext", sid) else {
        return;
    };
    widget.update_context_visuals();
    widget.sync_projection(&session.layout);
    refresh_title_mark(app, sid);
}

/// Repaints the title mark of the window holding `sid` (no-op for a session
/// that is not that window's `active`, since the mark reads only `active`).
fn refresh_title_mark(app: &Application, sid: SessionId) {
    if let Some(window) = window_of_session(app, sid).and_then(|wid| app.window_widget(wid)) {
        window.refresh_title_mark(app);
    }
}

/// Resolves a session-keyed step's target under the logged-no-op rule:
/// the session must exist in the workspace and have a registered widget;
/// otherwise the step logs at debug level and touches nothing. Returns a
/// clone of the model session so no `workspace` borrow outlives this call.
fn step_session(
    app: &Application,
    step: &str,
    sid: SessionId,
) -> Option<(crate::session::SessionWidget, tililix_core::Session)> {
    let session = {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.session(sid).cloned()
    };
    let Some(session) = session else {
        log::debug!("{step}: session {sid:?} is absent from the workspace; no-op");
        return None;
    };
    let Some(widget) = app.session_widget(sid) else {
        log::debug!("{step}: session {sid:?} has no registered widget; no-op");
        return None;
    };
    Some((widget, session))
}

/// As [`step_session`], additionally requiring `pane` to be a leaf of the
/// session (the pane-keyed half of the logged-no-op rule).
fn step_pane(
    app: &Application,
    step: &str,
    sid: SessionId,
    pane: PaneId,
) -> Option<(crate::session::SessionWidget, tililix_core::Session)> {
    let (widget, session) = step_session(app, step, sid)?;
    if session.layout.find_leaf(pane).is_none() {
        log::debug!("{step}: pane {pane} is not a leaf of session {sid:?}; no-op");
        return None;
    }
    Some((widget, session))
}

/// Re-applies one pane's scheme from `leaf.profile`, then its context.
fn reprofile_pane(app: &Application, sid: SessionId, pane: PaneId) {
    let Some((widget, session)) = step_pane(app, "reprofile", sid, pane) else {
        return;
    };
    widget.sync_projection(&session.layout);
    let profile = session
        .layout
        .find_leaf(pane)
        .and_then(|leaf| leaf.profile.clone());
    widget.ensure_pane_scheme(pane, profile.as_deref());
    if session.layout.focused() == pane {
        widget.sync_profile_action_state(pane);
    }
    widget.recompute_header_gradient();
    widget.update_pane_context_visual(pane);
    if session.layout.leaves().first() == Some(&pane) {
        // The session-wide indicator is harmonized against the first leaf's
        // scheme, which just changed.
        widget.update_context_visuals();
        refresh_title_mark(app, sid);
    }
}

/// Re-resolves one pane's badge/border visuals and refreshes the session
/// indicator — a pane's color change shifts the session's color distribution.
fn recontext_pane(app: &Application, sid: SessionId, pane: PaneId) {
    let Some((widget, session)) = step_pane(app, "recontext_panes", sid, pane) else {
        return;
    };
    widget.sync_projection(&session.layout);
    widget.update_pane_context_visual(pane);
    widget.update_session_indicator();
    refresh_title_mark(app, sid);
}

/// Queues the focus grab for `layout.focused` and refreshes focus visuals.
fn refocus_session(app: &Application, sid: SessionId) {
    let Some((widget, session)) = step_session(app, "refocus", sid) else {
        return;
    };
    widget.sync_projection(&session.layout);
    widget.refresh_focus_visuals(session.layout.focused());
    queue_focus_grab(app, sid, session.layout.focused());
}

/// Re-applies wrapper visibility, focusability and the maximize-button icons
/// from `session.maximized`, re-syncs the affected terminals' allocation (and so
/// their PTY size), and queues the gated focus grab.
fn remaximize_session(app: &Application, sid: SessionId) {
    let Some((widget, session)) = step_session(app, "remaximize", sid) else {
        return;
    };
    widget.sync_projection(&session.layout);
    widget.apply_maximize_visibility(session.maximized);
    widget.refresh_maximize_buttons(session.maximized);
    // The now-alone (or newly restored) terminals get a fresh allocation, which
    // re-runs their resize sync and the PTY resize.
    match session.maximized {
        Some(z) => {
            if let Some(terminal) = widget.terminal_for(z) {
                terminal.force_repaint();
            }
        }
        None => widget.force_repaint_all(),
    }
    widget.recompute_header_gradient();
    queue_focus_grab(app, sid, session.layout.focused());
    if let Some(window) = window_of_session(app, sid).and_then(|wid| app.window_widget(wid)) {
        window.refresh_active_session(app);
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
/// here with the `close-page` handler blocked by signal id, so a
/// model-originated close never re-enters it; the user-initiated path
/// (`closing_from_ui` + `close_page_finish`) is unchanged. The page is located
/// by iterating every view (never `tab_view.page(widget)`, which panics on a
/// non-child). No `RefCell`/registry borrow is held across a GTK call.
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
        if let Some((window, page)) = crate::window::find_page_owner(widget) {
            window.close_page_silently(&page);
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
    use tililix_core::{ChangeSummary, PaneId, SessionId, WindowId};
    use uuid::Uuid;

    fn sid(n: u128) -> SessionId {
        SessionId(Uuid::from_u128(n))
    }
    fn wid(n: u128) -> WindowId {
        WindowId(Uuid::from_u128(n))
    }

    fn pid(n: u128) -> PaneId {
        PaneId(Uuid::from_u128(n))
    }

    #[test]
    fn apply_guard_sets_and_restores_flag_even_when_nested() {
        let flag = std::cell::Cell::new(false);
        {
            let _outer = ApplyGuard::enter(&flag);
            assert!(flag.get(), "set on entry");
            {
                let _inner = ApplyGuard::enter(&flag);
                assert!(flag.get());
            }
            assert!(flag.get(), "an inner exit keeps the outer guard set");
        }
        assert!(!flag.get(), "cleared on the outermost exit");
    }

    #[test]
    fn steps_are_ordered_per_spec() {
        // creates → relayout → restrip → retitle → reprofile → recontext →
        // recontext_panes → refocus → remaximize → removes. Profiles settle before
        // every context pass (colours harmonize against a scheme); focus and
        // maximize act on the final tree; removes stay last so moved terminals are
        // reparented before any teardown.
        let summary = ChangeSummary {
            created_windows: vec![wid(1)],
            created_sessions: vec![sid(2)],
            relayout: vec![sid(3)],
            restrip: vec![wid(4)],
            retitle: vec![sid(5)],
            reprofile: vec![(sid(9), pid(1))],
            recontext: vec![sid(8)],
            recontext_panes: vec![(sid(10), pid(2))],
            refocus: vec![sid(11)],
            remaximize: vec![sid(12)],
            removed_sessions: vec![sid(6)],
            removed_windows: vec![wid(7)],
            ..Default::default()
        };
        let steps = plan_reconcile(&summary);
        let at = |k: fn(&ReconcileStep) -> bool| steps.iter().position(k).expect("present");
        let create_win = at(|s| matches!(s, ReconcileStep::CreateWindow(_)));
        let create_ses = at(|s| matches!(s, ReconcileStep::CreateSession(_)));
        let relayout = at(|s| matches!(s, ReconcileStep::RelayoutSession(_)));
        let restrip = at(|s| matches!(s, ReconcileStep::RestripWindow(_)));
        let retitle = at(|s| matches!(s, ReconcileStep::Retitle(_)));
        let reprofile = at(|s| matches!(s, ReconcileStep::ReprofilePane(..)));
        let recontext = at(|s| matches!(s, ReconcileStep::RecontextSession(_)));
        let recontext_pane = at(|s| matches!(s, ReconcileStep::RecontextPane(..)));
        let refocus = at(|s| matches!(s, ReconcileStep::RefocusSession(_)));
        let remaximize = at(|s| matches!(s, ReconcileStep::RemaximizeSession(_)));
        let rem_ses = at(|s| matches!(s, ReconcileStep::RemoveSession(_)));
        let rem_win = at(|s| matches!(s, ReconcileStep::RemoveWindow(_)));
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
        assert!(retitle < reprofile);
        assert!(
            reprofile < recontext,
            "reprofile before recontext: colours harmonize against the new scheme"
        );
        assert!(recontext < recontext_pane);
        assert!(
            recontext_pane < refocus,
            "focus acts on the final visual tree"
        );
        assert!(
            refocus < remaximize,
            "remaximize is the last visibility write"
        );
        assert!(
            remaximize < rem_ses,
            "removes come last so moved terminals reparent first"
        );
        assert!(rem_ses < rem_win, "sessions torn down before their window");
        assert_eq!(steps.len(), 12, "one step per entry, none dropped");
    }

    #[test]
    fn merge_unions_and_dedups_attribute_fields() {
        let a = ChangeSummary {
            recontext_panes: vec![(sid(1), pid(1))],
            reprofile: vec![(sid(1), pid(1))],
            remaximize: vec![sid(1)],
            refocus: vec![sid(1)],
            ..Default::default()
        };
        let b = a.clone();
        let m = merge_summaries(&[a, b]);
        assert_eq!(m.recontext_panes, vec![(sid(1), pid(1))]);
        assert_eq!(m.reprofile, vec![(sid(1), pid(1))]);
        assert_eq!(m.remaximize, vec![sid(1)]);
        assert_eq!(m.refocus, vec![sid(1)]);
    }

    #[test]
    fn merge_drops_entries_keyed_on_removed_sessions_and_windows() {
        // Session 1 is a transient (created by `a`, removed by `b`): every
        // entry keyed on it must vanish — including the ones `a` emitted —
        // because the drop rules key on the union of removals *before* the
        // created/removed set-difference cancels the transient. Window 5 is
        // removed by `b`, so its restrip goes too.
        let a = ChangeSummary {
            created_sessions: vec![sid(1)],
            relayout: vec![sid(1), sid(2)],
            retitle: vec![sid(1)],
            recontext: vec![sid(1)],
            recontext_panes: vec![(sid(1), pid(10)), (sid(2), pid(20))],
            reprofile: vec![(sid(1), pid(10))],
            remaximize: vec![sid(1)],
            refocus: vec![sid(1), sid(2)],
            restrip: vec![wid(5), wid(6)],
            ..Default::default()
        };
        let b = ChangeSummary {
            removed_sessions: vec![sid(1)],
            removed_windows: vec![wid(5)],
            ..Default::default()
        };
        let m = merge_summaries(&[a, b]);
        assert!(!m.created_sessions.contains(&sid(1)));
        assert!(!m.removed_sessions.contains(&sid(1)), "transient nets out");
        assert_eq!(m.relayout, vec![sid(2)]);
        assert!(m.retitle.is_empty());
        assert!(m.recontext.is_empty());
        assert_eq!(m.recontext_panes, vec![(sid(2), pid(20))]);
        assert!(m.reprofile.is_empty());
        assert!(m.remaximize.is_empty());
        assert_eq!(m.refocus, vec![sid(2)]);
        assert_eq!(m.restrip, vec![wid(6)]);
        assert_eq!(m.removed_windows, vec![wid(5)], "a real removal survives");
    }

    #[test]
    fn merge_new_pane_drops_removed_session_then_last_wins() {
        let removed_split = ChangeSummary {
            new_pane: Some((sid(1), pid(1))),
            created_sessions: vec![sid(1)],
            ..Default::default()
        };
        let live_split_a = ChangeSummary {
            new_pane: Some((sid(2), pid(2))),
            removed_sessions: vec![sid(1)],
            ..Default::default()
        };
        let live_split_b = ChangeSummary {
            new_pane: Some((sid(3), pid(3))),
            ..Default::default()
        };
        let m = merge_summaries(&[removed_split.clone(), live_split_a.clone(), live_split_b]);
        assert_eq!(m.new_pane, Some((sid(3), pid(3))), "last survivor wins");
        let m = merge_summaries(&[removed_split, live_split_a]);
        assert_eq!(
            m.new_pane,
            Some((sid(2), pid(2))),
            "a split in a removed session is dropped before last-wins is applied"
        );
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
