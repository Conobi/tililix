//! Drag-and-drop infrastructure for pane and session rearrangement.
//!
//! Provides drop zone overlay drawing for the SessionWidget's pane wrappers,
//! and the transport for dragging a whole session between windows.

use tililix_core::DragQuadrant;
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
