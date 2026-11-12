//! Drag-and-drop infrastructure for pane and tab rearrangement.
//!
//! Provides drop zone overlay drawing for the TabWidget's pane wrappers,
//! and the transport for dragging a whole tab between windows.

use std::cell::Cell;
use std::rc::Rc;
use tililix_core::{DragQuadrant, OpError, PaneDropOutcome, PaneId};

use gtk4::prelude::*;
use libadwaita as adw;

/// Payload identifying the tab being dragged, by its ordinal number.
///
/// A dedicated boxed type rather than a MIME string: `AdwTabBar`'s extra
/// drop target is typed on `GType`, not on content formats. Being its own
/// type also means no other drop target — least of all a terminal, which
/// would happily swallow text — can mistake this for something it wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, glib::Boxed)]
#[boxed_type(name = "TililixTabDrag")]
pub(crate) struct TabDrag(pub(crate) u32);

thread_local! {
    /// The tab number currently being dragged from a window title.
    ///
    /// A tab drag identifies its source through the `AdwTabPage` it carries,
    /// but a `DropTarget`'s motion callback is handed no value — so the one
    /// refusal rule that needs the source's identity during motion (a tab
    /// dropped onto one of its own panes) reads it from here instead. Mirrors
    /// `tab::DRAGGING_PANE_GLOBAL`.
    static DRAGGING_TAB_GLOBAL: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Returns the tab number currently being dragged by its window title.
pub(crate) fn dragging_tab_global() -> Option<u32> {
    DRAGGING_TAB_GLOBAL.get()
}

/// Switches every window's tab drop surface on or off.
///
/// The surface is inert at rest so it cannot swallow pane drags or clicks.
pub(crate) fn set_tab_drop_surfaces_active(active: bool) {
    let Some(app) =
        gio::Application::default().and_then(|a| a.downcast::<gtk4::Application>().ok())
    else {
        return;
    };
    for window in app.windows() {
        let Ok(window) = window.downcast::<crate::window::Window>() else {
            continue;
        };
        window.set_drop_surface_active(active);
    }
}

/// Locates the tab view and page hosting a given tab number.
///
/// Searches every window of the running application, so it resolves a
/// tab dragged out of a *different* window than the drop target.
fn find_tab_page(tab_number: u32) -> Option<(adw::TabView, adw::TabPage)> {
    let app = gio::Application::default()?
        .downcast::<gtk4::Application>()
        .ok()?;

    for window in app.windows() {
        let Ok(window) = window.downcast::<crate::window::Window>() else {
            continue;
        };
        let view = window.tab_view().clone();
        for i in 0..view.n_pages() {
            let page = view.nth_page(i);
            if let Some(tab) = page.child().downcast_ref::<crate::tab::TabWidget>() {
                if tab.tab_number() == tab_number {
                    return Some((view, page));
                }
            }
        }
    }
    None
}

/// Forces every other window's tab bar visible, or restores automatic hiding.
///
/// A window showing a single tab normally hides its tab bar, which would
/// leave it with no drop target at all. libadwaita reveals the bar by itself
/// during *its own* tab transfers, but cannot know about ours, so the reveal
/// is driven manually for the duration of the drag.
///
/// `skip` omits one window. A tab drag passes its source window: revealing
/// that bar would hide the title the drag started on, yanking the grab point
/// out from under the pointer and blanking the drag icon painted from it. A
/// pane drag passes `None` — its icon comes from the terminal, and skipping
/// would leave a single-tab window unable to receive its own panes.
pub(crate) fn force_tab_bars_visible(visible: bool, skip: Option<&crate::window::Window>) {
    let Some(app) =
        gio::Application::default().and_then(|a| a.downcast::<gtk4::Application>().ok())
    else {
        return;
    };

    for window in app.windows() {
        let Ok(window) = window.downcast::<crate::window::Window>() else {
            continue;
        };
        if skip.is_some_and(|s| *s == window) {
            continue;
        }
        if let Some(bar) = window.tab_bar() {
            bar.set_autohide(!visible);
        }
        window.update_header_content();
    }
}

/// Installs the drag handle that lets a lone tab be dragged to another
/// window.
///
/// With one tab the tab bar is hidden and the window title stands in
/// for it, so the title becomes the grab point. The source is attached to
/// the title widget rather than the header box because a `GtkWindowHandle`
/// runs its own drag gesture: whichever region this covers stops moving
/// the window, so it is kept to the title's own (centered) extent.
pub(crate) fn install_tab_drag_handle(
    title_widget: &adw::WindowTitle,
    window: &crate::window::Window,
) {
    let drag_source = gtk4::DragSource::new();
    drag_source.set_actions(gdk4::DragAction::MOVE);

    let win_weak = window.downgrade();
    drag_source.connect_prepare(move |_src, _x, _y| {
        let window = win_weak.upgrade()?;
        let page = window.tab_view().selected_page()?;
        let tab = page.child().downcast::<crate::tab::TabWidget>().ok()?;
        Some(gdk4::ContentProvider::for_value(
            &TabDrag(tab.tab_number()).to_value(),
        ))
    });

    let title_weak = title_widget.downgrade();
    let win_weak = window.downgrade();
    drag_source.connect_drag_begin(move |src, _drag| {
        if let Some(title) = title_weak.upgrade() {
            let paintable = gtk4::WidgetPaintable::new(Some(&title));
            src.set_icon(Some(&paintable), 0, 0);
        }
        if let Some(window) = win_weak.upgrade() {
            force_tab_bars_visible(true, Some(&window));
            if let Some(page) = window.tab_view().selected_page() {
                if let Some(tab) = page.child().downcast_ref::<crate::tab::TabWidget>() {
                    DRAGGING_TAB_GLOBAL.set(Some(tab.tab_number()));
                }
            }
            set_tab_drop_surfaces_active(true);
        }
    });

    drag_source.connect_drag_end(move |_src, _drag, _delete| {
        DRAGGING_TAB_GLOBAL.set(None);
        set_tab_drop_surfaces_active(false);
        force_tab_bars_visible(false, None);
    });

    drag_source.connect_drag_cancel(move |_src, _drag, _reason| {
        DRAGGING_TAB_GLOBAL.set(None);
        set_tab_drop_surfaces_active(false);
        force_tab_bars_visible(false, None);
        false
    });

    title_widget.add_controller(drag_source);
}

/// Teaches a tab bar to accept a tab dragged from another window.
///
/// A plain `GtkDropTarget` on the bar itself, deliberately *not*
/// libadwaita's extra-drop-target hook. That hook attaches per tab, so it
/// only accepts a drop landing precisely on a tab, and it gates every
/// motion on the `extra-drag-value` signal: with no handler connected the
/// accumulated action comes back as zero and the drop is silently refused.
/// A drop target of our own accepts across the whole bar and needs none of
/// that machinery.
///
/// This is also the only channel available to us. libadwaita's native tab
/// drop target honours only drags it started itself, recognised by a
/// private origin marker on the `GdkDrag`.
///
/// The drop routes the whole-tab move through the [`Workspace`]: it runs
/// `move_tab_to_window` and applies the summary, whose `RestripWindow(dest)`
/// physically transfers the page via `reconcile_tab_strip`. It deliberately does
/// **not** also `transfer_page` — that would move the page twice. A same-window
/// drop (`OpError::NoOp`) is accepted as a handled no-op. An unregistered
/// tab or an id-less window is refused with an error log.
///
/// [`Workspace`]: tililix_core::Workspace
pub(crate) fn setup_tab_drop_target(tab_bar: &adw::TabBar) {
    let drop_target = gtk4::DropTarget::new(TabDrag::static_type(), gdk4::DragAction::MOVE);

    let bar_weak = tab_bar.downgrade();
    drop_target.connect_drop(move |_target, value, _x, _y| {
        let Ok(TabDrag(tab_number)) = value.get::<TabDrag>() else {
            return false;
        };
        let Some(target_view) = bar_weak.upgrade().and_then(|bar| bar.view()) else {
            return false;
        };
        let Some((source_view, source_page)) = find_tab_page(tab_number) else {
            return false;
        };
        // Dropping a tab back onto its own window is a no-op, but still
        // counts as handled so it doesn't read as a failed drag.
        if source_view == target_view {
            return true;
        }

        // Registered path: route the whole-tab move through the `Workspace`
        // so the reconcile owns the physical page transfer. When the source
        // tab, the destination window, and the app all resolve, drive
        // `move_tab_to_window` and let the summary's `RestripWindow(dest)`
        // move the page via `reconcile_tab_strip`. Calling `transfer_page` here
        // as well would double-move it.
        if let (Some(src_tid), Some(dst_window_id), Some(app)) = (
            source_page
                .child()
                .downcast_ref::<crate::tab::TabWidget>()
                .and_then(|s| s.tab_id()),
            target_view
                .ancestor(crate::window::Window::static_type())
                .and_then(|w| w.downcast::<crate::window::Window>().ok())
                .and_then(|w| w.window_id()),
            gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok()),
        ) {
            // A plain property getter, read before the borrow for hygiene.
            let index = target_view.n_pages() as usize;
            // Borrow dropped at the semicolon, before `apply` re-enters GTK.
            let summary =
                app.workspace()
                    .borrow_mut()
                    .move_tab_to_window(src_tid, dst_window_id, index);
            match summary {
                Ok(summary) => {
                    crate::reconcile::apply(&app, &summary);
                    return true;
                }
                // A same-position move changes nothing, but the drag succeeded.
                Err(OpError::NoOp) => return true,
                // Any other refusal means the drop cannot proceed.
                Err(e) => {
                    log::error!("tab drop: move_tab_to_window refused ({e}); drop refused");
                    return false;
                }
            }
        }

        log::error!("tab drop: neither tab nor window is registered; drop refused");
        false
    });

    tab_bar.add_controller(drop_target);
}

/// Why an in-flight pane drag cannot be resolved against a tab bar at all.
///
/// Distinct from [`PaneDropOutcome::Inert`], which knows exactly which pane is
/// being dragged and decides it has nowhere useful to go. These three mean the
/// drag could not be traced to a pane in the first place.
enum PaneDropRefusal {
    /// No pane drag is in flight — the thread-local is empty.
    NoDrag,
    /// The tab bar is not inside a Tililix window.
    NoWindow,
    /// The dragged pane belongs to no tab of any window.
    UnknownSource(PaneId),
}

/// What dropping the in-flight pane on a tab bar would do, and on what.
struct PaneDropPlan {
    /// The pane being dragged.
    source_id: PaneId,
    /// The window whose tab bar is under the cursor.
    drop_window: crate::window::Window,
    /// The tab the pane currently lives in.
    src_tab: crate::tab::TabWidget,
    /// What the drop should do.
    outcome: PaneDropOutcome,
}

/// Resolves the in-flight pane drag against the tab bar under the cursor.
///
/// Both the motion handler and the drop handler ask this question, and they
/// must get the same answer: the cursor may not promise a move that the
/// release then declines to make. One function, so the two cannot drift.
///
/// Deliberately silent — motion fires at pointer-event rate, so logging here
/// would flood. The drop handler names the refusal it got instead.
///
/// The pane count handed to [`PaneDropOutcome::resolve`] is answered by the
/// source tab's terminal registry, not by its tree. `pane_count()` counts
/// the leaves of a tree whose root always exists, so it never returns zero and
/// cannot tell a live tab apart from one whose terminals have all gone;
/// [`TabWidget::has_live_panes`] reads the registry, which is the side that
/// can actually be empty. Reporting zero for an emptied tab is what makes
/// `resolve`'s degenerate arm reachable, and stops a pane being grafted out of
/// a tab that no longer holds it.
///
/// [`TabWidget::has_live_panes`]: crate::tab::TabWidget::has_live_panes
fn resolve_pane_drop(bar: &adw::TabBar) -> Result<PaneDropPlan, PaneDropRefusal> {
    let source_id = crate::tab::dragging_pane_global().ok_or(PaneDropRefusal::NoDrag)?;
    let drop_window = bar
        .ancestor(crate::window::Window::static_type())
        .and_then(|w| w.downcast::<crate::window::Window>().ok())
        .ok_or(PaneDropRefusal::NoWindow)?;
    let (src_window, src_tab) =
        crate::tab::find_pane_source(source_id).ok_or(PaneDropRefusal::UnknownSource(source_id))?;

    let live_pane_count = if src_tab.has_live_panes() {
        src_tab.pane_count()
    } else {
        0
    };
    let outcome = PaneDropOutcome::resolve(src_window == drop_window, live_pane_count);

    Ok(PaneDropPlan {
        source_id,
        drop_window,
        src_tab,
        outcome,
    })
}

/// Teaches a tab bar to accept a pane dragged out of a tab.
///
/// The pane becomes a tab of its own, appended to this window's tab strip.
/// `AdwTabBox` exposes no public mapping from an x coordinate to an insertion
/// index, so the position is always the end — matching `create_tab` and
/// the tab drop above.
///
/// A drop that would achieve nothing is refused while the pointer is still
/// moving, not after the button comes up, so the cursor shows "no drop" instead
/// of inviting a gesture that does nothing. Refusing at motion means the
/// release finds no target and the drag is cancelled — the source's
/// `drag-cancel` handler then sees `NoTarget`, whose tear-off-to-new-window
/// path is itself guarded by `pane_count() <= 1`, exactly the case refused
/// here.
///
/// Must be added to the bar *after* [`setup_tab_drop_target`]. GTK runs
/// controllers last-added-first and stops at the first one that claims the
/// event, and this target is the broader matcher of the two.
pub(crate) fn setup_pane_drop_target(tab_bar: &adw::TabBar) {
    let formats = gdk4::ContentFormats::new(&[crate::tab::PANE_DND_MIME]);
    let drop_target = gtk4::DropTargetAsync::new(Some(formats), gdk4::DragAction::MOVE);

    let bar_weak = tab_bar.downgrade();
    drop_target.connect_drag_motion(move |_target, _drop, _x, _y| {
        let accepted = bar_weak
            .upgrade()
            .and_then(|bar| resolve_pane_drop(&bar).ok())
            .is_some_and(|plan| plan.outcome != PaneDropOutcome::Inert);
        if accepted {
            gdk4::DragAction::MOVE
        } else {
            gdk4::DragAction::empty()
        }
    });

    let bar_weak = tab_bar.downgrade();
    drop_target.connect_drop(move |_target, drop, _x, _y| {
        let Some(bar) = bar_weak.upgrade() else {
            return false;
        };
        let plan = match resolve_pane_drop(&bar) {
            Ok(plan) => plan,
            Err(PaneDropRefusal::NoDrag) => {
                log::warn!("tab bar drop: no dragging pane in thread-local");
                return false;
            }
            Err(PaneDropRefusal::NoWindow) => return false,
            Err(PaneDropRefusal::UnknownSource(source_id)) => {
                log::warn!("tab bar drop: source pane {source_id} not found in any tab");
                return false;
            }
        };
        let PaneDropPlan {
            source_id,
            drop_window,
            src_tab,
            outcome,
        } = plan;

        if outcome == PaneDropOutcome::Inert {
            // Kept, but no longer expected to run: the motion handler refuses
            // this same outcome, so a release over the bar finds no target and
            // never reaches here. It stays because the refusal depends on GDK
            // actually withholding the drop from a target that reported no
            // action — cheap insurance against that assumption, and against a
            // future caller wiring the drop without the motion guard.
            //
            // Two very different situations share this outcome, and only one
            // of them is ordinary. Say which, or the day a tab is found
            // holding a pane it has no terminal for the log will claim
            // everything was fine.
            if !src_tab.has_live_panes() {
                log::warn!(
                    "tab bar drop: source tab of {source_id} has no live terminals \
                     though its tree still lists the pane — refusing"
                );
            } else {
                log::info!(
                    "tab bar drop: {source_id} would rebuild its own tab in place, ignoring"
                );
            }
            drop.finish(gdk4::DragAction::MOVE);
            return true;
        }

        // Registered path: route through the `Workspace` so the reconcile owns
        // the widget tree. A tab with ≥2 panes tears the pane off into a new
        // tab (`NewTab`); a sole pane dropped on another window moves the
        // whole tab there (`MoveTab`). In neither case is the pane
        // detached by hand — that would strand its shell — the reconcile moves
        // the terminal (tear-off reparents it; a whole-tab move transfers its
        // page intact).
        if let (Some(src_tid), Some(drop_window_id), Some(app)) = (
            src_tab.tab_id(),
            drop_window.window_id(),
            gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok()),
        ) {
            // A plain property getter, read before the borrow for hygiene.
            let end = drop_window.tab_view().n_pages() as usize;
            // Borrow dropped at the semicolon, before `apply` re-enters GTK.
            let summary = {
                let ws = app.workspace();
                let mut ws = ws.borrow_mut();
                match outcome {
                    PaneDropOutcome::MoveTab => ws.move_tab_to_window(src_tid, drop_window_id, end),
                    // `Inert` is handled above; a ≥2-pane drop is a tear-off.
                    _ => ws.tear_off_pane_to_new_tab(src_tid, source_id, drop_window_id, end),
                }
            };
            // A refusal is reported to GDK as a rejected drop (no `finish`,
            // `false`) so the drag returns the pane to its source instead of
            // pretending a move happened — mirroring `move_pane_here_from`.
            // A maximized tab refusing is ordinary; anything else is a
            // registry/model mismatch worth a warning.
            return match summary {
                Ok(summary) => {
                    crate::reconcile::apply(&app, &summary);
                    log::info!("tab bar drop: pane {source_id} routed through the workspace");
                    drop.finish(gdk4::DragAction::MOVE);
                    true
                }
                Err(OpError::Maximized(tid)) => {
                    log::debug!("tab bar drop: tab {tid:?} is maximized; drop refused");
                    false
                }
                Err(e) => {
                    log::warn!("tab bar drop: workspace refused the drop ({e}); drop refused");
                    false
                }
            };
        }

        log::error!("tab bar drop: pane {source_id} not registered with workspace; drop refused");
        false
    });

    tab_bar.add_controller(drop_target);
}

/// Highlight state for a window's tab drop surface.
///
/// Held by the surface's draw/motion closures and by the owning `Window`
/// (which clears it when a drag ends), so it is RETURNED from
/// [`create_tab_drop_surface`] and stored on the window — mirroring
/// [`DropZoneState`], never attached to the widget via qdata.
pub(crate) struct SurfaceState {
    pub active: Cell<bool>,
    pub rect: Cell<(f64, f64, f64, f64)>,
    pub quadrant: Cell<DragQuadrant>,
}

impl Default for SurfaceState {
    fn default() -> Self {
        Self {
            active: Cell::new(false),
            rect: Cell::new((0.0, 0.0, 0.0, 0.0)),
            quadrant: Cell::new(DragQuadrant::Right),
        }
    }
}

/// Builds the transparent surface that receives tab drops, its drop
/// target, and the shared highlight state (returned so the window can clear
/// it — no widget qdata, no `unsafe`).
///
/// The surface spans the window's content area only — the header and tab bar
/// are outside it, so tab-bar drops are untouched. It resolves the pane under
/// the cursor by scanning wrapper rectangles rather than by GTK hit-testing,
/// because hit-testing is exactly what libadwaita disables for page content
/// during a transfer.
pub(crate) fn create_tab_drop_surface(
    window: &crate::window::Window,
) -> (gtk4::DrawingArea, gtk4::DropTarget, Rc<SurfaceState>) {
    let surface = gtk4::DrawingArea::new();
    surface.set_can_target(false);
    surface.set_visible(false);
    surface.set_hexpand(true);
    surface.set_vexpand(true);

    let state = Rc::new(SurfaceState::default());

    let draw_state = state.clone();
    surface.set_draw_func(move |_area, cr, _w, _h| {
        if !draw_state.active.get() {
            return;
        }
        let (x, y, w, h) = draw_state.rect.get();
        let (qx, qy, qw, qh) = match draw_state.quadrant.get() {
            DragQuadrant::Left => (x, y, w / 2.0, h),
            DragQuadrant::Right => (x + w / 2.0, y, w / 2.0, h),
            DragQuadrant::Top => (x, y, w, h / 2.0),
            DragQuadrant::Bottom => (x, y + h / 2.0, w, h / 2.0),
        };
        cr.set_source_rgba(0.21, 0.52, 0.89, 0.3);
        cr.rectangle(qx, qy, qw, qh);
        let _ = cr.fill();
    });

    let target = gtk4::DropTarget::new(glib::Type::INVALID, gdk4::DragAction::MOVE);
    target.set_types(&[adw::TabPage::static_type(), TabDrag::static_type()]);

    let motion_state = state.clone();
    let motion_surface = surface.downgrade();
    let motion_window = window.downgrade();
    target.connect_motion(move |_t, x, y| {
        let (Some(surface), Some(window)) = (motion_surface.upgrade(), motion_window.upgrade())
        else {
            return gdk4::DragAction::empty();
        };
        match resolve_drop(&window, &surface, x, y) {
            Some((_tab, _pane, rect, quadrant)) => {
                motion_state.active.set(true);
                motion_state.rect.set(rect);
                motion_state.quadrant.set(quadrant);
                surface.queue_draw();
                gdk4::DragAction::MOVE
            }
            None => {
                motion_state.active.set(false);
                surface.queue_draw();
                gdk4::DragAction::empty()
            }
        }
    });

    let leave_state = state.clone();
    let leave_surface = surface.downgrade();
    target.connect_leave(move |_t| {
        leave_state.active.set(false);
        if let Some(s) = leave_surface.upgrade() {
            s.queue_draw();
        }
    });

    let drop_state = state.clone();
    let drop_surface = surface.downgrade();
    let drop_window = window.downgrade();
    target.connect_drop(move |_t, value, x, y| {
        let (Some(surface), Some(window)) = (drop_surface.upgrade(), drop_window.upgrade()) else {
            return false;
        };
        // Clear the highlight regardless of outcome.
        drop_state.active.set(false);
        surface.queue_draw();

        let Some((target_tab, target_pane, _rect, quadrant)) =
            resolve_drop(&window, &surface, x, y)
        else {
            return false;
        };
        let Some(source_tab) = source_tab_from(value) else {
            return false;
        };
        if source_tab == target_tab {
            return false;
        }

        if !graft_tab_onto(&source_tab, &target_tab, target_pane, quadrant) {
            return false;
        }

        // A window-title drag leaves its page attached, so close it here. A
        // tab drag's page is already detached and re-homed by libadwaita into
        // the husk window from `create-window`, whose own idle disposes it —
        // window and page together.
        //
        // Re-resolve the page *inside* the idle rather than closing a handle
        // captured now: if the husk's idle ran first and destroyed it (the
        // typical FIFO order — it is scheduled during the drag, this one only
        // at drop), the page is already gone and `find_tab_page` returns
        // None, so `close_page` never touches a destroyed view. Interim, tied
        // to the husk path — see GTK #8098 and the note in `window.rs`; the
        // model refactor that removes the husk removes this guard too.
        let source_number = source_tab.tab_number();
        glib::idle_add_local_once(move || {
            if let Some((view, page)) = find_tab_page(source_number) {
                view.close_page(&page);
            }
        });

        true
    });

    (surface, target, state)
}

/// Grafts `source_tab`'s whole tree next to `target_pane` of `target_tab`, on
/// its `side` of the screen; returns whether it happened.
///
/// Both tabs must carry a registered id; if either is missing, the split floor
/// refuses ([`crate::tab::TabWidget::refuse_cramped_split`]) or the model op
/// refuses (e.g. a raced `UnknownPane`), the drop is declined. The emptied
/// source `TabWidget` stays alive and parented: closing its page is the
/// caller's.
pub(crate) fn graft_tab_onto(
    source_tab: &crate::tab::TabWidget,
    target_tab: &crate::tab::TabWidget,
    target_pane: tililix_core::PaneId,
    side: DragQuadrant,
) -> bool {
    let quadrant = crate::tab::tree_quadrant(side, target_tab.direction());
    match (
        source_tab.tab_id(),
        target_tab.tab_id(),
        gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok()),
    ) {
        (Some(_), Some(_), Some(_))
            if !target_tab.is_maximized()
                && target_tab.refuse_cramped_split(target_pane, quadrant.split_direction()) =>
        {
            false
        }
        (Some(src_tid), Some(tgt_tid), Some(app)) => {
            // Borrow dropped at the semicolon, before `apply_graft` re-enters
            // GTK.
            let result = app.workspace().borrow_mut().graft_tab_into_pane(
                src_tid,
                tgt_tid,
                target_pane,
                quadrant,
            );
            match result {
                Ok(summary) => {
                    // The reconcile empties the source (reparents its
                    // terminals into the target) and drops it from
                    // bookkeeping, but leaves the emptied `TabWidget`
                    // alive and parented — the husk / `close_page` idle owns
                    // disposal.
                    crate::reconcile::apply_graft(&app, &summary, src_tid);
                    true
                }
                Err(err) => {
                    log::error!("tab drop: graft op refused ({err}); drop refused");
                    false
                }
            }
        }
        _ => {
            log::error!("tab drop: a tab or window is not registered; drop refused");
            false
        }
    }
}

/// Resolves the pane under a point on the drop surface.
#[allow(clippy::type_complexity)]
fn resolve_drop(
    window: &crate::window::Window,
    surface: &gtk4::DrawingArea,
    x: f64,
    y: f64,
) -> Option<(
    crate::tab::TabWidget,
    tililix_core::PaneId,
    (f64, f64, f64, f64),
    DragQuadrant,
)> {
    let tab = window.selected_tab()?;

    // A tab dropped onto one of its own panes has no meaning: the target
    // sits inside the tree being grafted.
    if dragging_tab_global() == Some(tab.tab_number()) {
        return None;
    }

    let rects = tab.pane_rects(surface.upcast_ref::<gtk4::Widget>());
    let (pane, quadrant) = tililix_core::hit_test_panes(&rects, x, y)?;
    let r = rects.iter().find(|r| r.id == pane)?;
    Some((tab, pane, (r.x, r.y, r.width, r.height), quadrant))
}

/// Extracts the source tab from either tab drag payload.
fn source_tab_from(value: &glib::Value) -> Option<crate::tab::TabWidget> {
    if let Ok(page) = value.get::<adw::TabPage>() {
        return page.child().downcast::<crate::tab::TabWidget>().ok();
    }
    if let Ok(TabDrag(number)) = value.get::<TabDrag>() {
        let (_view, page) = find_tab_page(number)?;
        return page.child().downcast::<crate::tab::TabWidget>().ok();
    }
    None
}

/// Shared state for a pane's drop zone overlay.
///
/// Tracks the current quadrant during drag-over so the DrawingArea
/// can render the appropriate highlight region.
pub(crate) struct DropZoneState {
    /// Whether a drag is currently hovering over this pane.
    pub active: Cell<bool>,
    /// Which quadrant the cursor is in.
    pub quadrant: Cell<DragQuadrant>,
}

impl Default for DropZoneState {
    fn default() -> Self {
        Self {
            active: Cell::new(false),
            quadrant: Cell::new(DragQuadrant::Right),
        }
    }
}

/// Creates a DrawingArea overlay that renders the drop zone highlight.
///
/// Returns the DrawingArea and the shared state that controls its appearance.
/// The DrawingArea should be added as an overlay child of the pane wrapper.
pub(crate) fn create_drop_zone_overlay() -> (gtk4::DrawingArea, Rc<DropZoneState>) {
    use gtk4::prelude::*;

    let state = Rc::new(DropZoneState::default());
    let drawing = gtk4::DrawingArea::new();
    drawing.set_halign(gtk4::Align::Fill);
    drawing.set_valign(gtk4::Align::Fill);
    drawing.set_hexpand(true);
    drawing.set_vexpand(true);
    drawing.set_can_target(false);
    drawing.set_visible(false);

    let state_ref = state.clone();
    drawing.set_draw_func(move |_area, cr, width, height| {
        if !state_ref.active.get() {
            return;
        }

        let q = state_ref.quadrant.get();
        let w = width as f64;
        let h = height as f64;

        let (x, y, rw, rh) = match q {
            DragQuadrant::Left => (0.0, 0.0, w / 2.0, h),
            DragQuadrant::Right => (w / 2.0, 0.0, w / 2.0, h),
            DragQuadrant::Top => (0.0, 0.0, w, h / 2.0),
            DragQuadrant::Bottom => (0.0, h / 2.0, w, h / 2.0),
        };

        // Accent color at 30% opacity.
        cr.set_source_rgba(0.21, 0.52, 0.89, 0.3);
        cr.rectangle(x, y, rw, rh);
        let _ = cr.fill();
    });

    (drawing, state)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dragged-tab thread-local must follow set → get → clear, so a
    /// pane can tell whether the tab being dragged is its own.
    #[test]
    fn dragging_tab_global_lifecycle() {
        DRAGGING_TAB_GLOBAL.set(None);
        assert_eq!(dragging_tab_global(), None);

        DRAGGING_TAB_GLOBAL.set(Some(7));
        assert_eq!(dragging_tab_global(), Some(7));

        DRAGGING_TAB_GLOBAL.set(None);
        assert_eq!(
            dragging_tab_global(),
            None,
            "a stale value would refuse every later drop onto that tab"
        );
    }

    /// The two tab-bar drop controllers must not both claim the same drag.
    ///
    /// Both payloads come from the real content providers rather than being
    /// spelled out here. What matters is what the drag sources actually put on
    /// the wire, and a payload rebuilt by hand would go on answering yes long
    /// after the production one changed — a tab drag that started
    /// advertising a mime type would break arbitration silently.
    ///
    /// `ContentFormats::match_` is `gdk_content_formats_match`, the predicate
    /// GTK itself uses to decide whether a target wants a drop.
    #[test]
    fn tab_bar_drop_payloads_are_disjoint() {
        // Exactly as `tab::create_pane_wrapper` and
        // `install_tab_drag_handle` build them.
        let pane_payload = gdk4::ContentProvider::for_bytes(
            crate::tab::PANE_DND_MIME,
            &glib::Bytes::from_static(b"1"),
        )
        .formats();
        let tab_payload = gdk4::ContentProvider::for_value(&TabDrag(1).to_value()).formats();

        // The formats each target is built from: a mime type for the pane
        // target (`DropTargetAsync`), a GType for the tab one
        // (`DropTarget`). The controllers themselves cannot be constructed
        // here — every `gtk4` constructor demands an initialized main thread,
        // which demands a display.
        let pane_target = gdk4::ContentFormats::new(&[crate::tab::PANE_DND_MIME]);
        let tab_target = gdk4::ContentFormats::for_type(TabDrag::static_type());

        assert!(
            pane_payload.match_(&pane_target),
            "the pane drag must still match the pane target, or no pane drops at all"
        );
        assert!(
            tab_payload.contains_type(TabDrag::static_type()),
            "the tab drag must still carry its GType, or no tab drops at all"
        );
        assert!(
            !tab_payload.match_(&pane_target),
            "a tab drag must not match the pane target, which is added last \
             and would therefore claim the drop first"
        );
        assert!(
            !pane_payload.match_(&tab_target),
            "a pane drag must not match the tab target"
        );
    }
}
