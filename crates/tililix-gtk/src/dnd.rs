//! Drag-and-drop infrastructure for pane and session rearrangement.
//!
//! Provides drop zone overlay drawing for the SessionWidget's pane wrappers,
//! and the transport for dragging a whole session between windows.

use tililix_core::{DragQuadrant, PaneDropOutcome, PaneId};
use std::cell::Cell;
use std::rc::Rc;

use gtk4::prelude::*;
use libadwaita as adw;

/// Payload identifying the session being dragged, by its ordinal number.
///
/// A dedicated boxed type rather than a MIME string: `AdwTabBar`'s extra
/// drop target is typed on `GType`, not on content formats. Being its own
/// type also means no other drop target — least of all a terminal, which
/// would happily swallow text — can mistake this for something it wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, glib::Boxed)]
#[boxed_type(name = "TililixSessionDrag")]
pub(crate) struct SessionDrag(pub(crate) u32);

/// Locates the tab view and page hosting a given session number.
///
/// Searches every window of the running application, so it resolves a
/// session dragged out of a *different* window than the drop target.
fn find_session_page(session_number: u32) -> Option<(adw::TabView, adw::TabPage)> {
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
            if let Some(session) = page.child().downcast_ref::<crate::session::SessionWidget>() {
                if session.session_number() == session_number {
                    return Some((view, page));
                }
            }
        }
    }
    None
}

/// Forces every other window's tab bar visible, or restores automatic hiding.
///
/// A window showing a single session normally hides its tab bar, which would
/// leave it with no drop target at all. libadwaita reveals the bar by itself
/// during *its own* tab transfers, but cannot know about ours, so the reveal
/// is driven manually for the duration of the drag.
///
/// `skip` omits one window. A session drag passes its source window: revealing
/// that bar would hide the title the drag started on, yanking the grab point
/// out from under the pointer and blanking the drag icon painted from it. A
/// pane drag passes `None` — its icon comes from the terminal, and skipping
/// would leave a single-session window unable to receive its own panes.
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

/// Installs the drag handle that lets a lone session be dragged to another
/// window.
///
/// With one session the tab bar is hidden and the window title stands in
/// for it, so the title becomes the grab point. The source is attached to
/// the title widget rather than the header box because a `GtkWindowHandle`
/// runs its own drag gesture: whichever region this covers stops moving
/// the window, so it is kept to the title's own (centered) extent.
pub(crate) fn install_session_drag_handle(
    title_widget: &adw::WindowTitle,
    window: &crate::window::Window,
) {
    let drag_source = gtk4::DragSource::new();
    drag_source.set_actions(gdk4::DragAction::MOVE);

    let win_weak = window.downgrade();
    drag_source.connect_prepare(move |_src, _x, _y| {
        let window = win_weak.upgrade()?;
        let page = window.tab_view().selected_page()?;
        let session = page
            .child()
            .downcast::<crate::session::SessionWidget>()
            .ok()?;
        Some(gdk4::ContentProvider::for_value(
            &SessionDrag(session.session_number()).to_value(),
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
        }
    });

    let win_weak = window.downgrade();
    drag_source.connect_drag_end(move |_src, _drag, _delete| {
        if let Some(window) = win_weak.upgrade() {
            force_tab_bars_visible(false, Some(&window));
        }
    });

    // Dropping on empty space is deliberately inert. Detaching a lone
    // session into a new window would only move the window it already
    // has to itself, so there is nothing useful to do here.
    let win_weak = window.downgrade();
    drag_source.connect_drag_cancel(move |_src, _drag, _reason| {
        if let Some(window) = win_weak.upgrade() {
            force_tab_bars_visible(false, Some(&window));
        }
        false
    });

    title_widget.add_controller(drag_source);
}

/// Teaches a tab bar to accept a session dragged from another window.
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
pub(crate) fn setup_session_drop_target(tab_bar: &adw::TabBar) {
    let drop_target = gtk4::DropTarget::new(SessionDrag::static_type(), gdk4::DragAction::MOVE);

    let bar_weak = tab_bar.downgrade();
    drop_target.connect_drop(move |_target, value, _x, _y| {
        let Ok(SessionDrag(session_number)) = value.get::<SessionDrag>() else {
            return false;
        };
        let Some(target_view) = bar_weak.upgrade().and_then(|bar| bar.view()) else {
            return false;
        };
        let Some((source_view, source_page)) = find_session_page(session_number) else {
            return false;
        };
        // Dropping a session back onto its own window is a no-op, but still
        // counts as handled so it doesn't read as a failed drag.
        if source_view == target_view {
            return true;
        }

        source_view.transfer_page(&source_page, &target_view, target_view.n_pages());
        target_view.set_selected_page(&source_page);
        true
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
    /// The dragged pane belongs to no session of any window.
    UnknownSource(PaneId),
}

/// What dropping the in-flight pane on a tab bar would do, and on what.
struct PaneDropPlan {
    /// The pane being dragged.
    source_id: PaneId,
    /// The window whose tab bar is under the cursor.
    drop_window: crate::window::Window,
    /// The window the pane currently lives in.
    src_window: crate::window::Window,
    /// The session the pane currently lives in.
    src_session: crate::session::SessionWidget,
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
/// source session's terminal registry, not by its tree. `pane_count()` counts
/// the leaves of a tree whose root always exists, so it never returns zero and
/// cannot tell a live session apart from one whose terminals have all gone;
/// [`SessionWidget::has_live_panes`] reads the registry, which is the side that
/// can actually be empty. Reporting zero for an emptied session is what makes
/// `resolve`'s degenerate arm reachable, and stops a pane being grafted out of
/// a session that no longer holds it.
///
/// [`SessionWidget::has_live_panes`]: crate::session::SessionWidget::has_live_panes
fn resolve_pane_drop(bar: &adw::TabBar) -> Result<PaneDropPlan, PaneDropRefusal> {
    let source_id = crate::session::dragging_pane_global().ok_or(PaneDropRefusal::NoDrag)?;
    let drop_window = bar
        .ancestor(crate::window::Window::static_type())
        .and_then(|w| w.downcast::<crate::window::Window>().ok())
        .ok_or(PaneDropRefusal::NoWindow)?;
    let (src_window, src_session) = crate::session::find_pane_source(source_id)
        .ok_or(PaneDropRefusal::UnknownSource(source_id))?;

    let live_pane_count = if src_session.has_live_panes() {
        src_session.pane_count()
    } else {
        0
    };
    let outcome = PaneDropOutcome::resolve(src_window == drop_window, live_pane_count);

    Ok(PaneDropPlan {
        source_id,
        drop_window,
        src_window,
        src_session,
        outcome,
    })
}

/// Teaches a tab bar to accept a pane dragged out of a session.
///
/// The pane becomes a session of its own, appended to this window's tab strip.
/// `AdwTabBox` exposes no public mapping from an x coordinate to an insertion
/// index, so the position is always the end — matching `create_session` and
/// the session drop above.
///
/// A drop that would achieve nothing is refused while the pointer is still
/// moving, not after the button comes up, so the cursor shows "no drop" instead
/// of inviting a gesture that does nothing. Refusing at motion means the
/// release finds no target and the drag is cancelled — the source's
/// `drag-cancel` handler then sees `NoTarget`, whose tear-off-to-new-window
/// path is itself guarded by `pane_count() <= 1`, exactly the case refused
/// here.
///
/// Must be added to the bar *after* [`setup_session_drop_target`]. GTK runs
/// controllers last-added-first and stops at the first one that claims the
/// event, and this target is the broader matcher of the two.
pub(crate) fn setup_pane_drop_target(tab_bar: &adw::TabBar) {
    let formats = gdk4::ContentFormats::new(&[crate::session::PANE_DND_MIME]);
    let drop_target = gtk4::DropTargetAsync::new(Some(formats), gdk4::DragAction::MOVE);

    let bar_weak = tab_bar.downgrade();
    drop_target.connect_drag_motion(move |_target, _drop, _x, _y| {
        let accepted = bar_weak
            .upgrade()
            .and_then(|bar| resolve_pane_drop(&bar).ok())
            .is_some_and(|plan| plan.outcome == PaneDropOutcome::NewSession);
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
                log::warn!("tab bar drop: source pane {source_id} not found in any session");
                return false;
            }
        };
        let PaneDropPlan {
            source_id,
            drop_window,
            src_window,
            src_session,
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
            // of them is ordinary. Say which, or the day a session is found
            // holding a pane it has no terminal for the log will claim
            // everything was fine.
            if !src_session.has_live_panes() {
                log::warn!(
                    "tab bar drop: source session of {source_id} has no live terminals \
                     though its tree still lists the pane — refusing"
                );
            } else {
                log::info!(
                    "tab bar drop: {source_id} would rebuild its own session in place, ignoring"
                );
            }
            drop.finish(gdk4::DragAction::MOVE);
            return true;
        }

        // Build the destination BEFORE detaching. Reversed, a failure here
        // would strand an already-detached terminal with nowhere to go —
        // orphaning its PTY and the shell process under it — and leave a
        // blank, unreapable session page behind.
        let page = drop_window.create_empty_session();
        let Some(new_session) = page
            .child()
            .downcast_ref::<crate::session::SessionWidget>()
            .cloned()
        else {
            log::error!("tab bar drop: fresh page child is not a SessionWidget");
            drop_window.tab_view().close_page(&page);
            return false;
        };

        let Some(terminal) = src_session.detach_pane(source_id) else {
            log::warn!("tab bar drop: detach_pane({source_id}) returned None");
            drop_window.tab_view().close_page(&page);
            return false;
        };

        new_session.accept_pane_as_root(source_id, terminal);
        drop_window.wire_active_session_title();

        crate::session::cleanup_after_detach(&src_session, &src_window);

        log::info!("tab bar drop: pane {source_id} became a session of its own");
        drop.finish(gdk4::DragAction::MOVE);
        true
    });

    tab_bar.add_controller(drop_target);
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

    /// The two tab-bar drop controllers must not both claim the same drag.
    ///
    /// Both payloads come from the real content providers rather than being
    /// spelled out here. What matters is what the drag sources actually put on
    /// the wire, and a payload rebuilt by hand would go on answering yes long
    /// after the production one changed — a session drag that started
    /// advertising a mime type would break arbitration silently.
    ///
    /// `ContentFormats::match_` is `gdk_content_formats_match`, the predicate
    /// GTK itself uses to decide whether a target wants a drop.
    #[test]
    fn tab_bar_drop_payloads_are_disjoint() {
        // Exactly as `session::create_pane_wrapper` and
        // `install_session_drag_handle` build them.
        let pane_payload = gdk4::ContentProvider::for_bytes(
            crate::session::PANE_DND_MIME,
            &glib::Bytes::from_static(b"1"),
        )
        .formats();
        let session_payload =
            gdk4::ContentProvider::for_value(&SessionDrag(1).to_value()).formats();

        // The formats each target is built from: a mime type for the pane
        // target (`DropTargetAsync`), a GType for the session one
        // (`DropTarget`). The controllers themselves cannot be constructed
        // here — every `gtk4` constructor demands an initialized main thread,
        // which demands a display.
        let pane_target = gdk4::ContentFormats::new(&[crate::session::PANE_DND_MIME]);
        let session_target = gdk4::ContentFormats::for_type(SessionDrag::static_type());

        assert!(
            pane_payload.match_(&pane_target),
            "the pane drag must still match the pane target, or no pane drops at all"
        );
        assert!(
            session_payload.contains_type(SessionDrag::static_type()),
            "the session drag must still carry its GType, or no session drops at all"
        );
        assert!(
            !session_payload.match_(&pane_target),
            "a session drag must not match the pane target, which is added last \
             and would therefore claim the drop first"
        );
        assert!(
            !pane_payload.match_(&session_target),
            "a pane drag must not match the session target"
        );
    }
}
