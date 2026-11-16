//! The id→widget seam: applying a `ChangeSummary` to the GTK view.
//!
//! The model (`Workspace`) holds only ids; this module resolves them against
//! `Application`'s registries and reparents live terminals. `plan_reconcile`
//! and `merge_summaries` are pure and unit-tested; `apply` is effectful.

use crate::application::Application;
use gtk4::prelude::*;
use tililix_core::{ChangeSummary, PaneId, TabId, WindowId};

/// One ordered view action derived from a `ChangeSummary`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReconcileStep {
    /// Build and register a window shell.
    CreateWindow(WindowId),
    /// Build, register, and append a tab.
    CreateTab(TabId),
    /// Rebuild a tab's `GtkPaned` tree from the model, reparenting terminals.
    RelayoutTab(TabId),
    /// Reconcile a window's tab membership, order, and `active`.
    RestripWindow(WindowId),
    /// Re-emit a tab's effective title (custom or automatic).
    Retitle(TabId),
    /// Update context badge + border visuals for a tab.
    RecontextTab(TabId),
    /// Re-apply one pane's scheme from its `leaf.profile`, then its context.
    ReprofilePane(TabId, PaneId),
    /// Re-resolve one pane's badge/border from `Tab::resolve_context`.
    RecontextPane(TabId, PaneId),
    /// Queue the focus grab for `layout.focused` and refresh focus visuals.
    RefocusTab(TabId),
    /// Re-apply wrapper visibility and focusability from `tab.maximized`.
    RemaximizeTab(TabId),
    /// Tear a tab down (terminals already reparented on a move).
    RemoveTab(TabId),
    /// Tear a window down.
    RemoveWindow(WindowId),
}

/// Orders the reconcile actions a summary implies.
///
/// Invariant order of the ten step kinds (each explained by the seam's
/// correctness needs): creates (windows before their tabs) → relayouts (a
/// tab must exist before its layout is read; a moved terminal must be
/// reparented into its new home before any teardown could destroy it) →
/// restrips → retitles → reprofiles (a pane's scheme settles before any
/// context pass, since context colours harmonize against that scheme) →
/// tab recontexts → pane recontexts → refocuses → remaximizes (focus and
/// maximize act on the final structural and visual tree; remaximize is the last
/// visibility write) → removes (tabs before windows) — removes last so a
/// terminal moved *out* of a tab is reparented by some relayout before any
/// teardown runs.
pub(crate) fn plan_reconcile(s: &ChangeSummary) -> Vec<ReconcileStep> {
    let mut steps = Vec::new();
    steps.extend(
        s.created_windows
            .iter()
            .copied()
            .map(ReconcileStep::CreateWindow),
    );
    steps.extend(s.created_tabs.iter().copied().map(ReconcileStep::CreateTab));
    steps.extend(s.relayout.iter().copied().map(ReconcileStep::RelayoutTab));
    steps.extend(s.restrip.iter().copied().map(ReconcileStep::RestripWindow));
    steps.extend(s.retitle.iter().copied().map(ReconcileStep::Retitle));
    steps.extend(
        s.reprofile
            .iter()
            .copied()
            .map(|(tid, pid)| ReconcileStep::ReprofilePane(tid, pid)),
    );
    steps.extend(s.recontext.iter().copied().map(ReconcileStep::RecontextTab));
    steps.extend(
        s.recontext_panes
            .iter()
            .copied()
            .map(|(tid, pid)| ReconcileStep::RecontextPane(tid, pid)),
    );
    steps.extend(s.refocus.iter().copied().map(ReconcileStep::RefocusTab));
    steps.extend(
        s.remaximize
            .iter()
            .copied()
            .map(ReconcileStep::RemaximizeTab),
    );
    steps.extend(s.removed_tabs.iter().copied().map(ReconcileStep::RemoveTab));
    steps.extend(
        s.removed_windows
            .iter()
            .copied()
            .map(ReconcileStep::RemoveWindow),
    );
    steps
}

/// Merges composed-gesture summaries into one, so a tab created by an
/// earlier op and removed by a later one (a transient) cancels and never
/// renders. `created` and `removed` are set-differenced; every other field is
/// unioned and deduped. It then applies the drop rules: every tab-keyed
/// entry whose tab is in the pre-difference union of `removed_tabs`,
/// and every `restrip` whose window is in the `removed_windows` union, is
/// dropped — so nothing is ever planned against a tab or window that some
/// part of the gesture tore down, transients included. `new_pane` follows the
/// same drop rule and then resolves last-wins among the survivors.
pub(crate) fn merge_summaries(parts: &[ChangeSummary]) -> ChangeSummary {
    use std::collections::HashSet;
    let mut created_windows: Vec<WindowId> = Vec::new();
    let mut removed_windows: Vec<WindowId> = Vec::new();
    let mut created_tabs: Vec<TabId> = Vec::new();
    let mut removed_tabs: Vec<TabId> = Vec::new();
    let mut relayout: Vec<TabId> = Vec::new();
    let mut restrip: Vec<WindowId> = Vec::new();
    let mut retitle: Vec<TabId> = Vec::new();
    let mut recontext: Vec<TabId> = Vec::new();
    let mut recontext_panes: Vec<(TabId, PaneId)> = Vec::new();
    let mut reprofile: Vec<(TabId, PaneId)> = Vec::new();
    let mut remaximize: Vec<TabId> = Vec::new();
    let mut refocus: Vec<TabId> = Vec::new();
    for p in parts {
        created_windows.extend(&p.created_windows);
        removed_windows.extend(&p.removed_windows);
        created_tabs.extend(&p.created_tabs);
        removed_tabs.extend(&p.removed_tabs);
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
    // on every tab/window any part removed, transients included.
    let removed_tab_union: HashSet<TabId> = removed_tabs.iter().copied().collect();
    let removed_window_union: HashSet<WindowId> = removed_windows.iter().copied().collect();
    let keep_tab = |s: &TabId| !removed_tab_union.contains(s);
    let keep_window = |w: &WindowId| !removed_window_union.contains(w);
    let keep_pane = |(s, _): &(TabId, PaneId)| keep_tab(s);

    // `new_pane`: first drop every part's entry whose tab is in the removed
    // union, then the last survivor wins (the later split is the one acted on).
    let new_pane = parts.iter().filter_map(|p| p.new_pane).rfind(keep_pane);

    // Cancel transients: an id both created and removed nets to nothing.
    let cw: HashSet<_> = created_windows.iter().copied().collect();
    let cs: HashSet<_> = created_tabs.iter().copied().collect();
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
        created_tabs: dedup(created_tabs.into_iter().filter(keep_tab).collect()),
        removed_tabs: dedup(
            removed_tabs
                .into_iter()
                .filter(|s| !cs.contains(s))
                .collect(),
        ),
        relayout: dedup(relayout.into_iter().filter(keep_tab).collect()),
        restrip: dedup(restrip.into_iter().filter(keep_window).collect()),
        retitle: dedup(retitle.into_iter().filter(keep_tab).collect()),
        recontext: dedup(recontext.into_iter().filter(keep_tab).collect()),
        recontext_panes: dedup(recontext_panes.into_iter().filter(keep_pane).collect()),
        reprofile: dedup(reprofile.into_iter().filter(keep_pane).collect()),
        remaximize: dedup(remaximize.into_iter().filter(keep_tab).collect()),
        refocus: dedup(refocus.into_iter().filter(keep_tab).collect()),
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

/// Re-emits the tab's effective title so its tab label and the header pick up a
/// changed custom title.
fn retitle_tab(app: &Application, tid: TabId) {
    if let Some(tab) = app.tab_widget(tid) {
        let title = tab.focused_title();
        tab.emit_by_name::<()>("focused-title-changed", &[&title]);
    }
}

/// Applies a `ChangeSummary` to the GTK view, resolving ids to widgets and
/// reparenting live terminals. Runs the steps `plan_reconcile` orders, then a
/// single workspace-membership orphan sweep that reaps closed panes and a
/// release of the public numbers of panes the model dropped. Holds no
/// `workspace`/registry borrow across a GTK call. Holds the `applying` guard
/// for its whole duration.
///
/// Queues an attention resync, so pane state follows the moved panes and
/// closed panes withdraw what they posted.
pub(crate) fn apply(app: &Application, summary: &ChangeSummary) {
    let _guard = ApplyGuard::enter(app.applying_flag());
    for step in plan_reconcile(summary) {
        match step {
            ReconcileStep::CreateWindow(wid) => create_window(app, wid),
            ReconcileStep::CreateTab(tid) => create_tab(app, tid),
            ReconcileStep::RelayoutTab(tid) => relayout_tab(app, tid),
            ReconcileStep::RestripWindow(wid) => restrip_window(app, wid),
            ReconcileStep::Retitle(tid) => retitle_tab(app, tid),
            ReconcileStep::RecontextTab(tid) => recontext_tab(app, tid),
            ReconcileStep::ReprofilePane(tid, pid) => reprofile_pane(app, tid, pid),
            ReconcileStep::RecontextPane(tid, pid) => recontext_pane(app, tid, pid),
            ReconcileStep::RefocusTab(tid) => refocus_tab(app, tid),
            ReconcileStep::RemaximizeTab(tid) => remaximize_tab(app, tid),
            ReconcileStep::RemoveTab(tid) => remove_tab(app, tid),
            ReconcileStep::RemoveWindow(wid) => remove_window(app, wid),
        }
    }
    orphan_sweep(app, summary);
    app.release_pane_numbers();
    crate::notifications::resync_soon(app);
}

/// Applies a graft `ChangeSummary` whose source tab is owned by the
/// tab-DnD transport, never by the reconciler.
///
/// Identical to [`apply`] — the same ordered step loop and the same closing
/// [`orphan_sweep`] — except the transport-owned source is left for the husk
/// (a tab drag) or the drop handler's `close_page` idle (a title drag) to
/// dispose:
///
/// - `RelayoutTab(target)` reparents the source's terminals into the target
///   via the cross-tab `find_terminal` → `lift_terminal` → `adopt_terminal`
///   branch of `reconcile_layout`; this is the reparent that empties the source.
/// - `RemoveTab(source)` only drops the registry entry
///   (`unregister_tab`) — the emptied `TabWidget` shell stays **alive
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
///
/// Queues an attention resync, so pane state follows the moved panes and
/// closed panes withdraw what they posted.
pub(crate) fn apply_graft(
    app: &Application,
    summary: &ChangeSummary,
    transport_owned_source: TabId,
) {
    let _guard = ApplyGuard::enter(app.applying_flag());
    for step in plan_reconcile(summary) {
        match step {
            ReconcileStep::CreateWindow(wid) => create_window(app, wid),
            ReconcileStep::CreateTab(tid) => create_tab(app, tid),
            ReconcileStep::RelayoutTab(tid) => relayout_tab(app, tid),
            // The source window belongs to the transport; never restrip it here.
            ReconcileStep::RestripWindow(_wid) => {}
            ReconcileStep::Retitle(tid) => retitle_tab(app, tid),
            ReconcileStep::RecontextTab(tid) => recontext_tab(app, tid),
            ReconcileStep::ReprofilePane(tid, pid) => reprofile_pane(app, tid, pid),
            ReconcileStep::RecontextPane(tid, pid) => recontext_pane(app, tid, pid),
            ReconcileStep::RefocusTab(tid) => refocus_tab(app, tid),
            ReconcileStep::RemaximizeTab(tid) => remaximize_tab(app, tid),
            ReconcileStep::RemoveTab(tid) => {
                if tid == transport_owned_source {
                    // Drop only the registry entry — the husk keeps the emptied
                    // shell alive on its detached page and owns its disposal.
                    app.unregister_tab(tid);
                } else {
                    remove_tab(app, tid);
                }
            }
            // The transport (husk / `close_if_empty` idle) owns the source window.
            ReconcileStep::RemoveWindow(_wid) => {}
        }
    }
    orphan_sweep(app, summary);
    app.release_pane_numbers();
    crate::notifications::resync_soon(app);
}

/// Applies a tear-off summary to a window libadwaita has **already created**.
///
/// The genuine tab tear-off (`create-window`) hands us a live window whose tab
/// strip already holds the torn-off tab's page: libadwaita transferred that
/// page — its `TabWidget`, its terminals, its still-registered `TabId`
/// — intact, with no reparent. So unlike [`apply`], this must NOT build another
/// window for `created_windows` (that would duplicate libadwaita's), and there
/// is no `CreateTab`/`RelayoutTab` for the moved tab (its widgets
/// never left their tab shell).
///
/// It therefore only:
/// - registers `new_window` under the `WindowId` that
///   `tear_off_tab_to_new_window` minted (so later reconciles resolve it),
///   and
/// - runs `RestripWindow(source)` to fix the *source* window's tab order and
///   `active` after the tab left.
///
/// The closing [`orphan_sweep`] reaps nothing: the torn-off tab still exists
/// in the model, so every one of its panes stays live in `pane_ids()` and
/// keeps its public number. Holds no `workspace`/registry borrow across a GTK
/// call. Holds the `applying` guard for its whole duration.
///
/// Queues an attention resync, so pane state follows the moved panes and
/// closed panes withdraw what they posted.
///
/// Returns `false`, touching nothing, if the summary names no new window
/// (never, for a summary from `tear_off_tab_to_new_window`): the caller must
/// then home the tab itself rather than leave it in an unregistered window.
#[must_use]
pub(crate) fn apply_tear_off(
    app: &Application,
    summary: &ChangeSummary,
    new_window: &crate::window::Window,
) -> bool {
    // The torn-off tab's TabWidget moved intact with the libadwaita page
    // transfer, so there is no CreateTab/relayout for it; and libadwaita
    // already built the window, so CreateWindow must NOT build another.
    let Some(new_wid) = summary.created_windows.first().copied() else {
        debug_assert!(
            !summary.created_windows.is_empty(),
            "a tear-off summary always creates a window"
        );
        log::error!("apply_tear_off: summary created no window");
        return false;
    };
    let _guard = ApplyGuard::enter(app.applying_flag());
    new_window.set_window_id(new_wid);
    app.register_window(new_wid, new_window);
    new_window.refresh_active_tab(app);
    for step in plan_reconcile(summary) {
        match step {
            ReconcileStep::CreateWindow(_wid) => { /* libadwaita already made it; registered above */
            }
            ReconcileStep::CreateTab(tid) => create_tab(app, tid), // none expected, but safe
            ReconcileStep::RelayoutTab(tid) => relayout_tab(app, tid), // none expected
            ReconcileStep::RestripWindow(wid) => restrip_window(app, wid), // fixes the source strip
            ReconcileStep::Retitle(tid) => retitle_tab(app, tid),
            ReconcileStep::RecontextTab(tid) => recontext_tab(app, tid),
            ReconcileStep::ReprofilePane(tid, pid) => reprofile_pane(app, tid, pid),
            ReconcileStep::RecontextPane(tid, pid) => recontext_pane(app, tid, pid),
            ReconcileStep::RefocusTab(tid) => refocus_tab(app, tid),
            ReconcileStep::RemaximizeTab(tid) => remaximize_tab(app, tid),
            ReconcileStep::RemoveTab(tid) => remove_tab(app, tid),
            ReconcileStep::RemoveWindow(wid) => remove_window(app, wid),
        }
    }
    orphan_sweep(app, summary);
    app.release_pane_numbers();
    crate::notifications::resync_soon(app);
    true
}

/// Whether `tid` is the `active` tab of the window that holds it.
fn tab_is_active(app: &Application, tid: TabId) -> bool {
    let ws = app.workspace();
    let ws = ws.borrow();
    ws.windows().iter().any(|w| w.active == tid)
}

/// The window that lists `tid`, per the model.
fn window_of_tab(app: &Application, tid: TabId) -> Option<WindowId> {
    let ws = app.workspace();
    let ws = ws.borrow();
    ws.windows()
        .iter()
        .find(|w| w.tabs.contains(&tid))
        .map(|w| w.id)
}

/// Queues a keyboard-focus grab on `pane`'s terminal under the single
/// focus-grab gate and the idle-write rule.
///
/// Nothing is queued unless `tid` is its window's `active` tab. The idle
/// closure captures ids only; when it runs it re-reads the model (the gate,
/// and that `pane` is still `layout.focused`), releases the borrow, and grabs.
/// A background tab never steals focus, and a tab that lost `active` between
/// queue and idle does not either. The handler the grab fires then finds the
/// guard clear and its `focus_pane` is a `NoOp`.
///
/// The grab is unconditional, even when the terminal already is the focus
/// widget: a relayout that re-parents the focused terminal leaves GTK's focus
/// widget pointing at it but schedules a focus move for the next after-paint,
/// which hands focus to some other widget. Only a grab on the current focus
/// widget cancels that pending move (and it is otherwise a no-op), so skipping
/// it would strand the keyboard focus whenever this idle beats the frame.
/// A pane whose find card has the keys gets them back in the card's entry.
pub(crate) fn queue_focus_grab(app: &Application, tid: TabId, pane: PaneId) {
    if !tab_is_active(app, tid) {
        log::debug!("focus grab for {tid:?}/{pane} skipped: not the active tab");
        return;
    }
    let app = app.clone();
    glib::idle_add_local_once(move || {
        let still_valid = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.windows().iter().any(|w| w.active == tid)
                && ws.tab(tid).is_some_and(|s| s.layout.focused() == pane)
        };
        if !still_valid {
            return;
        }
        let Some(tab) = app.tab_widget(tid) else {
            return;
        };
        let Some(terminal) = tab.terminal_for(pane) else {
            return;
        };
        terminal.grab_keyboard_focus();
    });
}

/// Queues `set_selected_page` for `tid` in window `wid` under the idle-write
/// rule: ids only, model re-read at idle time (`window.active == tid`), write
/// only if the selected page differs. The `selected-page` handler that fires
/// then finds the guard clear and its `activate_tab` is a `NoOp`.
pub(crate) fn queue_select_page(app: &Application, wid: WindowId, tid: TabId) {
    let app = app.clone();
    glib::idle_add_local_once(move || {
        let still_active = {
            let ws = app.workspace();
            let ws = ws.borrow();
            ws.window(wid).is_some_and(|w| w.active == tid)
        };
        if !still_active {
            return;
        }
        let (Some(window), Some(tab)) = (app.window_widget(wid), app.tab_widget(tid)) else {
            return;
        };
        window.select_tab_page_if_needed(&tab);
    });
}

/// Builds, registers, and presents a real (realized) window shell for `wid`,
/// then reconciles its tab strip from the model: a tab that already has a
/// page elsewhere is transferred in; tabs that arrive as later
/// `CreateTab` steps are skipped (the strip reconcile is idempotent and
/// re-runs from those steps).
fn create_window(app: &Application, wid: WindowId) {
    let window = crate::window::Window::new_empty(app);
    window.set_window_id(wid);
    app.register_window(wid, &window);
    window.present();
    restrip_window(app, wid);
}

/// Appends the tab's page (queuing its selection to idle when the model
/// names it `active`), then **immediately** relayouts it.
///
/// The core ops emit `created_tabs` without a paired `relayout`, so the
/// freshly-built empty `TabWidget` gets its pane tree here from
/// `workspace.tab(tid).layout` — otherwise a new tab / torn-off pane opens
/// blank. A brand-new tab's single pane has a fresh id, so the relayout's
/// `find_terminal` misses and spawns a fresh shell; a torn-off pane's id is live
/// under the source tab, so it is located and reparented in.
fn create_tab(app: &Application, tid: TabId) {
    let Some(win_id) = window_of_tab(app, tid) else {
        log::warn!("create_tab: no model window holds the tab");
        return;
    };
    let Some(window) = app.window_widget(win_id) else {
        log::warn!("create_tab: window widget not registered");
        return;
    };
    window.append_registered_tab(app, tid);
    if tab_is_active(app, tid) {
        queue_select_page(app, win_id, tid);
    }

    // Does this fresh tab adopt a live pane (a tear-off) or spawn its own?
    // A torn-off pane's terminal is still registered under its source tab, so
    // `find_terminal` resolves it; a brand-new tab's pane id is fresh and resolves
    // nowhere. Check before the relayout below reparents it into this tab.
    let leaves = {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.tab(tid).map(|s| s.layout.leaves()).unwrap_or_default()
    };
    let adopts_a_live_pane = leaves
        .iter()
        .any(|id| crate::tab::find_terminal(*id).is_some());

    relayout_tab(app, tid);
    window.refresh_active_tab(app);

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
            relayout_tab(&app, tid);
            if let Some(sw) = app.tab_widget(tid) {
                sw.force_repaint_all();
            }
        });
    }
}

/// Rebuilds a tab's `GtkPaned` tree from the model's layout (relayout
/// (a′)–(d) grow here in later steps), then queues the gated focus grab.
fn relayout_tab(app: &Application, tid: TabId) {
    let Some((widget, tab)) = step_tab(app, "relayout", tid) else {
        return;
    };
    widget.reconcile_layout(&tab.layout);
    widget.ensure_pane_schemes(&tab.layout);
    widget.update_context_visuals();
    widget.apply_maximize_visibility(tab.maximized);
    widget.refresh_maximize_buttons(tab.maximized);
    queue_focus_grab(app, tid, tab.layout.focused());
}

/// Reconciles a window's tab strip (membership, order, and `active`), then
/// repaints every tab's indicator and runs the active-tab hook.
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
    for tid in &model_window.tabs {
        if let Some(tab) = app.tab_widget(*tid) {
            tab.update_tab_indicator();
        }
    }
    window.refresh_active_tab(app);
    // Every tab operation that ends a cycle in the core restrips its window.
    window.sync_cycle_with_core();
}

/// Updates context visuals for a tab (tab-wide indicator + per pane)
/// and the window-owned title mark, which reads the same `tab.context`.
fn recontext_tab(app: &Application, tid: TabId) {
    let Some((widget, tab)) = step_tab(app, "recontext", tid) else {
        return;
    };
    widget.update_context_visuals();
    widget.sync_projection(&tab.layout);
    refresh_title_mark(app, tid);
}

/// Repaints the title mark of the window holding `tid` (no-op for a tab
/// that is not that window's `active`, since the mark reads only `active`).
fn refresh_title_mark(app: &Application, tid: TabId) {
    if let Some(window) = window_of_tab(app, tid).and_then(|wid| app.window_widget(wid)) {
        window.refresh_title_mark(app);
    }
}

/// Resolves a tab-keyed step's target under the logged-no-op rule:
/// the tab must exist in the workspace and have a registered widget;
/// otherwise the step logs at debug level and touches nothing. Returns a
/// clone of the model tab so no `workspace` borrow outlives this call.
fn step_tab(
    app: &Application,
    step: &str,
    tid: TabId,
) -> Option<(crate::tab::TabWidget, tililix_core::Tab)> {
    let tab = {
        let ws = app.workspace();
        let ws = ws.borrow();
        ws.tab(tid).cloned()
    };
    let Some(tab) = tab else {
        log::debug!("{step}: tab {tid:?} is absent from the workspace; no-op");
        return None;
    };
    let Some(widget) = app.tab_widget(tid) else {
        log::debug!("{step}: tab {tid:?} has no registered widget; no-op");
        return None;
    };
    Some((widget, tab))
}

/// As [`step_tab`], additionally requiring `pane` to be a leaf of the
/// tab (the pane-keyed half of the logged-no-op rule).
fn step_pane(
    app: &Application,
    step: &str,
    tid: TabId,
    pane: PaneId,
) -> Option<(crate::tab::TabWidget, tililix_core::Tab)> {
    let (widget, tab) = step_tab(app, step, tid)?;
    if tab.layout.find_leaf(pane).is_none() {
        log::debug!("{step}: pane {pane} is not a leaf of tab {tid:?}; no-op");
        return None;
    }
    Some((widget, tab))
}

/// Re-applies one pane's scheme from `leaf.profile`, then its context.
fn reprofile_pane(app: &Application, tid: TabId, pane: PaneId) {
    let Some((widget, tab)) = step_pane(app, "reprofile", tid, pane) else {
        return;
    };
    widget.sync_projection(&tab.layout);
    let profile = tab
        .layout
        .find_leaf(pane)
        .and_then(|leaf| leaf.profile.clone());
    widget.ensure_pane_scheme(pane, profile.as_deref());
    if tab.layout.focused() == pane {
        widget.sync_profile_action_state(pane);
    }
    widget.refresh_window_chrome();
    widget.update_pane_context_visual(pane);
    if tab.layout.leaves().first() == Some(&pane) {
        // The tab-wide indicator is harmonized against the first leaf's
        // scheme, which just changed.
        widget.update_context_visuals();
        refresh_title_mark(app, tid);
    }
}

/// Re-resolves one pane's badge/border visuals and refreshes the tab
/// indicator — a pane's color change shifts the tab's color distribution.
fn recontext_pane(app: &Application, tid: TabId, pane: PaneId) {
    let Some((widget, tab)) = step_pane(app, "recontext_panes", tid, pane) else {
        return;
    };
    widget.sync_projection(&tab.layout);
    widget.update_pane_context_visual(pane);
    widget.update_tab_indicator();
    refresh_title_mark(app, tid);
}

/// Queues the focus grab for `layout.focused` and refreshes focus visuals.
fn refocus_tab(app: &Application, tid: TabId) {
    let Some((widget, tab)) = step_tab(app, "refocus", tid) else {
        return;
    };
    widget.sync_projection(&tab.layout);
    widget.refresh_focus_visuals(tab.layout.focused());
    queue_focus_grab(app, tid, tab.layout.focused());
}

/// Re-applies wrapper visibility, focusability and the maximize-button icons
/// from `tab.maximized`, re-syncs the affected terminals' allocation (and so
/// their PTY size), and queues the gated focus grab.
fn remaximize_tab(app: &Application, tid: TabId) {
    let Some((widget, tab)) = step_tab(app, "remaximize", tid) else {
        return;
    };
    widget.sync_projection(&tab.layout);
    widget.apply_maximize_visibility(tab.maximized);
    widget.refresh_maximize_buttons(tab.maximized);
    // The now-alone (or newly restored) terminals get a fresh allocation, which
    // re-runs their resize sync and the PTY resize.
    match tab.maximized {
        Some(z) => {
            if let Some(terminal) = widget.terminal_for(z) {
                terminal.force_repaint();
            }
        }
        None => widget.force_repaint_all(),
    }
    widget.refresh_window_chrome();
    queue_focus_grab(app, tid, tab.layout.focused());
    if let Some(window) = window_of_tab(app, tid).and_then(|wid| app.window_widget(wid)) {
        window.refresh_active_tab(app);
    }
}

/// Reaps the panes a summary's relayouts left orphaned.
///
/// A pane strands only when a leaf is closed out of a tab that itself
/// survives — a `relayout` target whose terminal is still registered but has
/// left `pane_ids()`. Everything else orphans nothing: a moved pane stays live
/// (kept for its destination to reparent), and a removed tab's terminals are
/// torn down by `remove_tab`. So a summary with no `relayout` needs no sweep,
/// and one with a relayout only needs to scan those tabs — which keeps rapid
/// tab creation off the old whole-app scan. Still distinguishes closed from moved
/// against authoritative workspace membership; holds no borrow across `drop_pane`.
///
/// Depends on an invariant every current op upholds: any op that closes a pane
/// while keeping its tab alive names that tab in `relayout`. A future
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
    for tid in &summary.relayout {
        let Some(tab) = app.tab_widget(*tid) else {
            continue;
        };
        // `registered_pane_ids` ends its borrow before `drop_pane` re-enters GTK.
        for id in tab.registered_pane_ids() {
            if !live.contains(&id) {
                tab.drop_pane(id);
            }
        }
    }
}

/// Removes a tab's page: tears the widget down (dropping its terminals reaps
/// their shells), drops it from the registry, and closes its `adw::TabPage` —
/// **unless** the origin guard says a user tab-close is already completing it.
///
/// A *moved* tab never reaches here (its terminals were `lift`ed out, and a
/// transport-owned graft source is handled by [`apply_graft`]); by a real close
/// its registries hold only the shells this teardown reaps.
///
/// The page close is skipped when `app.closing_from_ui() == Some(tid)`:
/// libadwaita is finishing the user's close via `close_page_finish`, so calling
/// `close_page` again would double-close/loop. For a model-originated removal
/// (last pane closed, window emptied) the guard is unset and the page is closed
/// here with the `close-page` handler blocked by signal id, so a
/// model-originated close never re-enters it; the user-initiated path
/// (`closing_from_ui` + `close_page_finish`) is unchanged. The page is located
/// by iterating every view (never `tab_view.page(widget)`, which panics on a
/// non-child). No `RefCell`/registry borrow is held across a GTK call.
fn remove_tab(app: &Application, tid: TabId) {
    let Some(tab) = app.tab_widget(tid) else {
        // Already unregistered — a transport-owned graft source, or a double
        // removal. Nothing to tear down.
        return;
    };
    let close_the_page = app.closing_from_ui() != Some(tid);

    tab.tear_down();
    app.unregister_tab(tid);

    if close_the_page {
        let widget = tab.upcast_ref::<gtk4::Widget>();
        if let Some((window, page)) = crate::window::find_page_owner(widget) {
            window.close_page_silently(&page);
        } else {
            log::debug!("remove_tab: no page found for {tid:?} (already detached)");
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
    use tililix_core::{ChangeSummary, PaneId, TabId, WindowId};
    use uuid::Uuid;

    fn tid(n: u128) -> TabId {
        TabId(Uuid::from_u128(n))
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
            created_tabs: vec![tid(2)],
            relayout: vec![tid(3)],
            restrip: vec![wid(4)],
            retitle: vec![tid(5)],
            reprofile: vec![(tid(9), pid(1))],
            recontext: vec![tid(8)],
            recontext_panes: vec![(tid(10), pid(2))],
            refocus: vec![tid(11)],
            remaximize: vec![tid(12)],
            removed_tabs: vec![tid(6)],
            removed_windows: vec![wid(7)],
            ..Default::default()
        };
        let steps = plan_reconcile(&summary);
        let at = |k: fn(&ReconcileStep) -> bool| steps.iter().position(k).expect("present");
        let create_win = at(|s| matches!(s, ReconcileStep::CreateWindow(_)));
        let create_tab = at(|s| matches!(s, ReconcileStep::CreateTab(_)));
        let relayout = at(|s| matches!(s, ReconcileStep::RelayoutTab(_)));
        let restrip = at(|s| matches!(s, ReconcileStep::RestripWindow(_)));
        let retitle = at(|s| matches!(s, ReconcileStep::Retitle(_)));
        let reprofile = at(|s| matches!(s, ReconcileStep::ReprofilePane(..)));
        let recontext = at(|s| matches!(s, ReconcileStep::RecontextTab(_)));
        let recontext_pane = at(|s| matches!(s, ReconcileStep::RecontextPane(..)));
        let refocus = at(|s| matches!(s, ReconcileStep::RefocusTab(_)));
        let remaximize = at(|s| matches!(s, ReconcileStep::RemaximizeTab(_)));
        let rem_tab = at(|s| matches!(s, ReconcileStep::RemoveTab(_)));
        let rem_win = at(|s| matches!(s, ReconcileStep::RemoveWindow(_)));
        assert!(create_win < create_tab, "windows before their tabs");
        assert!(
            create_tab < relayout,
            "a tab exists before its layout reconciles"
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
            remaximize < rem_tab,
            "removes come last so moved terminals reparent first"
        );
        assert!(rem_tab < rem_win, "tabs torn down before their window");
        assert_eq!(steps.len(), 12, "one step per entry, none dropped");
    }

    #[test]
    fn merge_unions_and_dedups_attribute_fields() {
        let a = ChangeSummary {
            recontext_panes: vec![(tid(1), pid(1))],
            reprofile: vec![(tid(1), pid(1))],
            remaximize: vec![tid(1)],
            refocus: vec![tid(1)],
            ..Default::default()
        };
        let b = a.clone();
        let m = merge_summaries(&[a, b]);
        assert_eq!(m.recontext_panes, vec![(tid(1), pid(1))]);
        assert_eq!(m.reprofile, vec![(tid(1), pid(1))]);
        assert_eq!(m.remaximize, vec![tid(1)]);
        assert_eq!(m.refocus, vec![tid(1)]);
    }

    #[test]
    fn merge_drops_entries_keyed_on_removed_tabs_and_windows() {
        // Tab 1 is a transient (created by `a`, removed by `b`): every
        // entry keyed on it must vanish — including the ones `a` emitted —
        // because the drop rules key on the union of removals *before* the
        // created/removed set-difference cancels the transient. Window 5 is
        // removed by `b`, so its restrip goes too.
        let a = ChangeSummary {
            created_tabs: vec![tid(1)],
            relayout: vec![tid(1), tid(2)],
            retitle: vec![tid(1)],
            recontext: vec![tid(1)],
            recontext_panes: vec![(tid(1), pid(10)), (tid(2), pid(20))],
            reprofile: vec![(tid(1), pid(10))],
            remaximize: vec![tid(1)],
            refocus: vec![tid(1), tid(2)],
            restrip: vec![wid(5), wid(6)],
            ..Default::default()
        };
        let b = ChangeSummary {
            removed_tabs: vec![tid(1)],
            removed_windows: vec![wid(5)],
            ..Default::default()
        };
        let m = merge_summaries(&[a, b]);
        assert!(!m.created_tabs.contains(&tid(1)));
        assert!(!m.removed_tabs.contains(&tid(1)), "transient nets out");
        assert_eq!(m.relayout, vec![tid(2)]);
        assert!(m.retitle.is_empty());
        assert!(m.recontext.is_empty());
        assert_eq!(m.recontext_panes, vec![(tid(2), pid(20))]);
        assert!(m.reprofile.is_empty());
        assert!(m.remaximize.is_empty());
        assert_eq!(m.refocus, vec![tid(2)]);
        assert_eq!(m.restrip, vec![wid(6)]);
        assert_eq!(m.removed_windows, vec![wid(5)], "a real removal survives");
    }

    #[test]
    fn merge_new_pane_drops_removed_tab_then_last_wins() {
        let removed_split = ChangeSummary {
            new_pane: Some((tid(1), pid(1))),
            created_tabs: vec![tid(1)],
            ..Default::default()
        };
        let live_split_a = ChangeSummary {
            new_pane: Some((tid(2), pid(2))),
            removed_tabs: vec![tid(1)],
            ..Default::default()
        };
        let live_split_b = ChangeSummary {
            new_pane: Some((tid(3), pid(3))),
            ..Default::default()
        };
        let m = merge_summaries(&[removed_split.clone(), live_split_a.clone(), live_split_b]);
        assert_eq!(m.new_pane, Some((tid(3), pid(3))), "last survivor wins");
        let m = merge_summaries(&[removed_split, live_split_a]);
        assert_eq!(
            m.new_pane,
            Some((tid(2), pid(2))),
            "a split in a removed tab is dropped before last-wins is applied"
        );
    }

    #[test]
    fn merge_prefers_created_minus_removed() {
        // A transient tab that is created then removed within one composed
        // gesture must net to neither create nor remove, so no tab flickers.
        let a = ChangeSummary {
            created_tabs: vec![tid(1)],
            restrip: vec![wid(9)],
            ..Default::default()
        };
        let b = ChangeSummary {
            removed_tabs: vec![tid(1)],
            relayout: vec![tid(2)],
            restrip: vec![wid(9)],
            ..Default::default()
        };
        let m = merge_summaries(&[a, b]);
        assert!(
            !m.created_tabs.contains(&tid(1)),
            "created-then-removed cancels"
        );
        assert!(!m.removed_tabs.contains(&tid(1)));
        assert!(m.relayout.contains(&tid(2)));
        assert_eq!(
            m.restrip.iter().filter(|w| **w == wid(9)).count(),
            1,
            "restrip deduped"
        );
    }
}
