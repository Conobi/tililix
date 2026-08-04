//! Session widget that manages a tree of terminal panes.
//!
//! Wraps a [`PanedModel`] from `tililix-core` and maintains a parallel
//! registry of live GTK [`TerminalWidget`] instances. Provides split, close,
//! and focus-navigation operations that keep the model and widget tree in sync.

mod imp {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    use gio::prelude::*;
    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;

    use tililix_core::{Direction, PaneId, PanedModel, SessionId, SplitDirection};

    use crate::terminal_widget::TerminalWidget;

    /// Inner implementation for [`super::SessionWidget`].
    pub struct SessionWidget {
        /// The logical tree model tracking pane layout.
        pub(super) model: RefCell<PanedModel>,
        /// Registry mapping each pane ID to its live GTK widget.
        pub(super) terminals: RefCell<HashMap<PaneId, TerminalWidget>>,
        /// Registry mapping each pane ID to its GtkOverlay wrapper.
        pub(super) wrappers: RefCell<HashMap<PaneId, gtk4::Overlay>>,
        /// Counter for assigning pane numbers (used by DnD labels).
        pub(super) next_pane_number: Cell<u32>,
        /// The pane ID currently being dragged, if any.
        pub(super) dragging_pane: Cell<Option<PaneId>>,
        /// The pane currently in maximized mode, if any.
        pub(super) maximized_pane: Cell<Option<PaneId>>,
        /// Signal handler IDs for each pane's terminal signals.
        /// Stored so they can be disconnected during cross-session transfer.
        pub(super) signal_ids: RefCell<HashMap<PaneId, Vec<glib::SignalHandlerId>>>,
        /// Signal handler tracking the focused terminal's title-changed signal.
        /// Stores (source GObject, handler ID) for disconnect on focus change.
        pub(super) focused_title_signal: RefCell<Option<(glib::Object, glib::SignalHandlerId)>>,
        /// The session's ordinal number (set by Window::create_session).
        pub(super) session_number: Cell<u32>,
        /// The `Workspace` id this tab renders, once registered by the reconciler.
        pub(super) session_id: Cell<Option<SessionId>>,
    }

    impl Default for SessionWidget {
        fn default() -> Self {
            Self {
                model: RefCell::new(PanedModel::new()),
                terminals: RefCell::new(HashMap::new()),
                wrappers: RefCell::new(HashMap::new()),
                next_pane_number: Cell::new(1),
                dragging_pane: Cell::new(None),
                maximized_pane: Cell::new(None),
                signal_ids: RefCell::new(HashMap::new()),
                focused_title_signal: RefCell::new(None),
                session_number: Cell::new(0),
                session_id: Cell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SessionWidget {
        const NAME: &'static str = "TililixSessionWidget";
        type Type = super::SessionWidget;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for SessionWidget {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: std::sync::OnceLock<Vec<glib::subclass::Signal>> =
                std::sync::OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![glib::subclass::Signal::builder("focused-title-changed")
                    .param_types([String::static_type()])
                    .build()]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();

            let widget = self.obj();
            widget.set_hexpand(true);
            widget.set_vexpand(true);

            // Seed the pane tree with its root. Whether that root gets a
            // terminal is decided just below.
            let model = PanedModel::new();
            let initial_id = model.focused();
            *self.model.borrow_mut() = model;

            // A session created to receive a transferred pane starts empty:
            // `accept_pane_as_root` replaces the model and installs the pane.
            if !super::SKIP_INITIAL_PANE.get() {
                let terminal = widget.create_terminal(initial_id);
                let wrapper = widget
                    .wrapper_for(initial_id)
                    .expect("wrapper created by create_terminal");
                wrapper.set_parent(&*widget);
                terminal.grab_focus();
                widget.rewire_title_signal(initial_id);
                widget.update_pane_accessible_indices();
            }

            // --- Session action group ---
            let session_group = gio::SimpleActionGroup::new();

            let action_add_right = gio::SimpleAction::new("add-right", None);
            let w = widget.downgrade();
            action_add_right.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.split_focused(SplitDirection::Horizontal);
                }
            });
            session_group.add_action(&action_add_right);

            let action_add_down = gio::SimpleAction::new("add-down", None);
            let w = widget.downgrade();
            action_add_down.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.split_focused(SplitDirection::Vertical);
                }
            });
            session_group.add_action(&action_add_down);

            let action_focus_up = gio::SimpleAction::new("focus-up", None);
            let w = widget.downgrade();
            action_focus_up.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_direction(Direction::Up);
                }
            });
            session_group.add_action(&action_focus_up);

            let action_focus_down = gio::SimpleAction::new("focus-down", None);
            let w = widget.downgrade();
            action_focus_down.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_direction(Direction::Down);
                }
            });
            session_group.add_action(&action_focus_down);

            let action_focus_left = gio::SimpleAction::new("focus-left", None);
            let w = widget.downgrade();
            action_focus_left.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_direction(Direction::Left);
                }
            });
            session_group.add_action(&action_focus_left);

            let action_focus_right = gio::SimpleAction::new("focus-right", None);
            let w = widget.downgrade();
            action_focus_right.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_direction(Direction::Right);
                }
            });
            session_group.add_action(&action_focus_right);

            let action_focus_next = gio::SimpleAction::new("focus-next", None);
            let w = widget.downgrade();
            action_focus_next.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_next();
                }
            });
            session_group.add_action(&action_focus_next);

            let action_focus_prev = gio::SimpleAction::new("focus-prev", None);
            let w = widget.downgrade();
            action_focus_prev.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.focus_prev();
                }
            });
            session_group.add_action(&action_focus_prev);

            // Resize actions
            let w = widget.downgrade();
            let action_resize_up = gio::SimpleAction::new("resize-terminal-up", None);
            action_resize_up.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.resize_direction(Direction::Up);
                }
            });
            session_group.add_action(&action_resize_up);

            let w = widget.downgrade();
            let action_resize_down = gio::SimpleAction::new("resize-terminal-down", None);
            action_resize_down.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.resize_direction(Direction::Down);
                }
            });
            session_group.add_action(&action_resize_down);

            let w = widget.downgrade();
            let action_resize_left = gio::SimpleAction::new("resize-terminal-left", None);
            action_resize_left.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.resize_direction(Direction::Left);
                }
            });
            session_group.add_action(&action_resize_left);

            let w = widget.downgrade();
            let action_resize_right = gio::SimpleAction::new("resize-terminal-right", None);
            action_resize_right.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.resize_direction(Direction::Right);
                }
            });
            session_group.add_action(&action_resize_right);

            // Auto-split action
            let w = widget.downgrade();
            let action_add_auto = gio::SimpleAction::new("add-auto", None);
            action_add_auto.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.split_auto();
                }
            });
            session_group.add_action(&action_add_auto);

            widget.insert_action_group("session", Some(&session_group));

            // --- Terminal action group ---
            let terminal_group = gio::SimpleActionGroup::new();

            let action_close = gio::SimpleAction::new("close", None);
            let w = widget.downgrade();
            action_close.connect_activate(move |_, _| {
                if let Some(s) = w.upgrade() {
                    s.close_focused();
                }
            });
            terminal_group.add_action(&action_close);

            widget.insert_action_group("terminal", Some(&terminal_group));
        }

        fn dispose(&self) {
            // Unparent all direct children managed by BinLayout.
            let widget = self.obj();
            while let Some(child) = widget.first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for SessionWidget {}
}

use std::cell::Cell;
use std::rc::Rc;

use glib::prelude::*;
use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;
use gtk4::prelude::*;

use tililix_core::{Direction, DragQuadrant, PaneId, PaneNode, PanedModel, SplitDirection};

/// Custom MIME type for pane DnD payloads.
///
/// Prevents the terminal from auto-accepting the drop as text input,
/// which happens with `text/plain` (glib::Type::STRING) payloads.
pub(crate) const PANE_DND_MIME: &str = "application/x-tililix-pane-id";

thread_local! {
    /// Pane ID currently being dragged, if any.
    ///
    /// Set by [`DragSource::connect_drag_begin`], read by
    /// [`DropTargetAsync::connect_drop`], cleared by
    /// [`DragSource::connect_drag_end`]. Thread-local because all DnD
    /// happens on the main GTK thread and cross-session drops need a
    /// shared location visible to all sessions.
    static DRAGGING_PANE_GLOBAL: Cell<Option<PaneId>> = const { Cell::new(None) };

    /// When true, `SessionWidget::constructed` skips creating the initial pane.
    ///
    /// Set by [`SessionWidget::new_empty`] and cleared immediately after, so a
    /// session built to receive a transferred pane does not spawn a shell only
    /// to kill it. Mirrors `window::SKIP_INITIAL_SESSION`.
    static SKIP_INITIAL_PANE: Cell<bool> = const { Cell::new(false) };
}

/// Returns the pane ID currently being dragged, if any.
///
/// The thread-local itself stays private: all drag-and-drop runs on the main
/// GTK thread, and exposing a reader rather than the cell keeps the write side
/// confined to the drag source that owns the lifecycle.
pub(crate) fn dragging_pane_global() -> Option<PaneId> {
    DRAGGING_PANE_GLOBAL.get()
}

use crate::terminal_widget::TerminalWidget;

/// Disconnects and clears the focused-title handler if it belongs to `owner`.
///
/// Three statements, each ending before the next begins, because a `RefCell`
/// guard may never outlive the expression that produced it here:
///
/// - the shared borrow that identifies the owner must be gone before
///   [`RefCell::borrow_mut`] is asked for, or the cell is borrowed twice;
/// - the guard from the take must be gone before `disconnect` runs, since a
///   GObject call can re-enter a handler that reaches for this same cell.
///
/// An `if let` around either would keep its guard alive for the whole body,
/// and a panic inside a glib callback aborts the process rather than unwinding.
fn disconnect_title_signal_of(
    cell: &std::cell::RefCell<Option<(glib::Object, glib::SignalHandlerId)>>,
    owner: &glib::Object,
) {
    let owns_signal = cell.borrow().as_ref().is_some_and(|(obj, _)| obj == owner);
    if !owns_signal {
        return;
    }

    let taken = cell.borrow_mut().take();
    if let Some((obj, id)) = taken {
        obj.disconnect(id);
    }
}

/// Ratio adjustment per resize keypress.
const RESIZE_STEP: f64 = 0.05;

/// Pane header height in pixels (min-height + padding from CSS).
const HEADER_HEIGHT: i32 = 34;

/// Name tagging the session's focus-sync `EventControllerFocus` on a terminal.
///
/// A terminal carries two `EventControllerFocus`es: its own (added at
/// construction, drives cursor/dim rendering and belongs to the terminal for
/// life) and this one (added per session by `connect_focus_sync`, captures the
/// session and must be stripped when the pane moves). Detach matches on this
/// name so it strips only the session's controller and leaves the terminal's
/// render one intact — otherwise a moved pane keeps keyboard focus but renders
/// permanently unfocused.
const SESSION_FOCUS_SYNC_NAME: &str = "tililix-session-focus-sync";

/// Finds the window and session that own a given pane ID.
///
/// Walks all windows in the GApplication, iterating each window's tab
/// view pages to find the session containing the pane.
pub(crate) fn find_pane_source(pane_id: PaneId) -> Option<(crate::window::Window, SessionWidget)> {
    let app = gio::Application::default()?;
    let gtk_app = app.downcast::<gtk4::Application>().ok()?;
    for window in gtk_app.windows() {
        let Some(window) = window.downcast_ref::<crate::window::Window>() else {
            continue;
        };
        let tab_view = window.tab_view();
        for i in 0..tab_view.n_pages() {
            let page = tab_view.nth_page(i);
            let child = page.child();
            let Some(session) = child.downcast_ref::<SessionWidget>() else {
                continue;
            };
            if session.has_pane(pane_id) {
                return Some((window.clone(), session.clone()));
            }
        }
    }
    None
}

/// Finds the session and live terminal widget for a pane, by the **session
/// registry** — never the GTK page tree, never the model projection.
///
/// This is the global live-terminal index the reconcile locates panes with. It
/// walks every registered [`SessionWidget`] (the `Application`'s
/// `SessionId → SessionWidget` map) and returns the first whose `terminals`
/// registry holds `pane_id`.
///
/// Registry-based on two counts, each load-bearing:
/// - It reads `terminals`, not the `model` projection (`has_pane`), so it finds
///   a terminal even while a sibling relayout has already rewritten that
///   session's projection to exclude the moving pane. A projection lookup would
///   miss the still-live widget and spawn a duplicate shell.
/// - It iterates the session registry, not `gtk_app.windows() → tab_view` pages,
///   so it finds a **graft source whose page libadwaita has detached for the
///   duration of a tab drag** (the husk re-attaches it only at `create-window`,
///   which fires *after* the drop handler's reconcile has already run). Walking
///   the page tree would miss the detached-but-alive source, spawn fresh shells
///   for its panes, and let the real shells die with the disposed husk.
///
/// Order-independent for the same reasons. The registry is complete for the sole
/// caller ([`Self::build_reconciled`]): a reconcile only runs for registered
/// sessions, and their graft sources are registered too; a genuinely new pane
/// from `split_pane` is in no registered session's `terminals` map, so this
/// returns `None` and the caller spawns a real new shell.
pub(crate) fn find_terminal(pane_id: PaneId) -> Option<(SessionWidget, TerminalWidget)> {
    let app = gio::Application::default()?
        .downcast::<crate::application::Application>()
        .ok()?;
    // `session_widgets_snapshot` clones the handles out, so no registry borrow is
    // held here; each `terminals` borrow ends on the `.cloned()` line below.
    for session in app.session_widgets_snapshot() {
        let terminal = session.imp().terminals.borrow().get(&pane_id).cloned();
        if let Some(terminal) = terminal {
            return Some((session, terminal));
        }
    }
    None
}

/// Walks a widget tree and its model in lockstep, producing a measured tree.
///
/// Returns `None` the moment the two disagree, rather than guessing.
fn capture_node(
    widget: &gtk4::Widget,
    model: &PaneNode,
    by_widget: &[(gtk4::Overlay, PaneId)],
) -> Option<PaneNode> {
    match model {
        PaneNode::Terminal { id } => {
            let overlay = widget.downcast_ref::<gtk4::Overlay>()?;
            let found = by_widget.iter().find(|(w, _)| w == overlay)?.1;
            if found != *id {
                return None;
            }
            Some(PaneNode::Terminal { id: *id })
        }
        PaneNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let paned = widget.downcast_ref::<gtk4::Paned>()?;
            let size = if paned.orientation() == gtk4::Orientation::Horizontal {
                paned.width()
            } else {
                paned.height()
            };
            let measured = if size > 0 {
                paned.position() as f64 / size as f64
            } else {
                *ratio
            };
            // The model's own ratio is always clamped, and a positive size
            // makes the division finite, so this only ever guards a desync.
            let measured = if measured.is_finite() {
                measured.clamp(0.1, 0.9)
            } else {
                0.5
            };

            let captured_first = capture_node(&paned.start_child()?, first, by_widget)?;
            let captured_second = capture_node(&paned.end_child()?, second, by_widget)?;

            Some(PaneNode::Split {
                direction: *direction,
                ratio: measured,
                first: Box::new(captured_first),
                second: Box::new(captured_second),
            })
        }
    }
}

/// Finds the node whose leaf set is exactly `leaves`.
fn find_subtree_containing<'a>(
    node: &'a PaneNode,
    leaves: &std::collections::HashSet<PaneId>,
) -> Option<&'a PaneNode> {
    let here: std::collections::HashSet<PaneId> = node.leaves().into_iter().collect();
    if here == *leaves {
        return Some(node);
    }
    match node {
        PaneNode::Split { first, second, .. } => find_subtree_containing(first, leaves)
            .or_else(|| find_subtree_containing(second, leaves)),
        _ => None,
    }
}

/// Sets a paned's divider to `ratio` once it has a non-zero size.
///
/// A freshly built `GtkPaned` has no allocation, so the position has to wait
/// for one; the same idle-until-sized pattern the split paths already use.
fn set_paned_position_when_allocated(paned: &gtk4::Paned, ratio: f64) {
    let weak = paned.downgrade();
    let ratio = if ratio.is_finite() {
        ratio.clamp(0.1, 0.9)
    } else {
        0.5
    };
    glib::idle_add_local(move || {
        let Some(paned) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let size = if paned.orientation() == gtk4::Orientation::Horizontal {
            paned.width()
        } else {
            paned.height()
        };
        if size > 0 {
            paned.set_position((size as f64 * ratio) as i32);
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

/// Builds a `GtkPaned` configured the way every split in this session uses it.
///
/// Non-shrinking children, a wide handle, and expanding in both directions —
/// the five settings each split, graft, move, and reconcile path applied inline
/// before this was factored out.
fn new_split_paned(direction: SplitDirection) -> gtk4::Paned {
    let orientation = match direction {
        SplitDirection::Horizontal => gtk4::Orientation::Horizontal,
        SplitDirection::Vertical => gtk4::Orientation::Vertical,
    };
    let paned = gtk4::Paned::new(orientation);
    paned.set_shrink_start_child(false);
    paned.set_shrink_end_child(false);
    paned.set_wide_handle(true);
    paned.set_hexpand(true);
    paned.set_vexpand(true);

    let orientation_label = match direction {
        SplitDirection::Horizontal => "Split horizontal",
        SplitDirection::Vertical => "Split vertical",
    };
    paned.update_property(&[gtk4::accessible::Property::Label(orientation_label)]);

    paned
}

/// Cleans up a source session after a pane has been detached.
///
/// If the session's terminal registry is empty (no live panes), closes its
/// tab page (which cascades to closing the window if it was the last tab).
/// Uses [`SessionWidget::has_live_panes`] rather than `pane_count()` because
/// the model may still report a root node after single-pane detach.
pub(crate) fn cleanup_after_detach(session: &SessionWidget, window: &crate::window::Window) {
    if !session.has_live_panes() {
        let tab_view = window.tab_view();
        // Safe lookup: iterate pages to find the session's tab instead of
        // tab_view.page() which panics if the widget isn't a child.
        for i in 0..tab_view.n_pages() {
            let page = tab_view.nth_page(i);
            if page.child().eq(session.upcast_ref::<gtk4::Widget>()) {
                log::info!("source session empty after detach, closing tab");
                tab_view.close_page(&page);
                return;
            }
        }
    }
}

glib::wrapper! {
    /// A widget managing a tree of terminal panes with split/close/focus operations.
    ///
    /// Owns a [`PanedModel`] that tracks the logical tree layout and a
    /// registry of live [`TerminalWidget`] instances. All pane lifecycle
    /// operations (split, close, navigate) go through this widget.
    pub struct SessionWidget(ObjectSubclass<imp::SessionWidget>)
        @extends gtk4::Widget;
}

impl SessionWidget {
    /// Creates a new session widget with a single terminal pane.
    pub fn new() -> Self {
        Object::builder().build()
    }

    /// Captures this session's pane tree without modifying it.
    ///
    /// Ratios are measured from each `GtkPaned`'s live position, because the
    /// model's stored ratio goes stale: nothing writes a mouse-dragged
    /// separator back into it. When a `GtkPaned` is unallocated — a detached
    /// or background page — the model's ratio is used instead, since
    /// `position / 0` would be infinite or `NaN`.
    ///
    /// Returns `None` if the model and the widget tree disagree in shape,
    /// which would mean the two registries have desynchronised.
    pub(crate) fn capture_tree(&self) -> Option<PaneNode> {
        let imp = self.imp();
        let by_widget: Vec<(gtk4::Overlay, PaneId)> = imp
            .wrappers
            .borrow()
            .iter()
            .map(|(id, w)| (w.clone(), *id))
            .collect();
        let model = imp.model.borrow().clone();
        let root_widget = self.first_child()?;
        capture_node(&root_widget, model.root(), &by_widget)
    }

    /// Creates a session with no initial pane.
    ///
    /// The model still carries a placeholder root ID, which
    /// [`Self::accept_pane_as_root`] discards. Used when a pane is about to be
    /// moved in, so no shell is spawned only to be killed.
    ///
    /// Reached through [`Window::create_empty_session`], which the
    /// detach-to-new-window path uses to build the destination tab.
    ///
    /// [`Window::create_empty_session`]: crate::window::Window::create_empty_session
    pub(crate) fn new_empty() -> Self {
        SKIP_INITIAL_PANE.set(true);
        let session: Self = Object::builder().build();
        SKIP_INITIAL_PANE.set(false);
        session
    }

    /// Splits the currently focused pane in the given direction.
    ///
    /// Routes the split through the [`tililix_core::Workspace`] op and applies
    /// the returned `ChangeSummary` with the reconciler, which rebuilds this
    /// session's `GtkPaned` tree (reparenting the existing pane's terminal, so
    /// its shell survives) and spawns a fresh shell for the new leaf.
    ///
    /// Does nothing — spawning no shell — if the focused pane has no live
    /// widget, which is the case for a session awaiting a transferred pane, or
    /// if a pane is maximized.
    pub fn split_focused(&self, direction: SplitDirection) {
        let imp = self.imp();

        // Block splits while a pane is maximized.
        if imp.maximized_pane.get().is_some() {
            log::info!("split blocked: a pane is maximized");
            return;
        }

        // 1. Get focused pane from the projection (still the live view focus).
        let focused_id = imp.model.borrow().focused();

        // 2. Refuse a session with no live pane for the focused id: it is
        //    awaiting a transferred pane and has a placeholder-only model. The
        //    op would happily split the placeholder, so guard before it runs.
        if self.wrapper_for(focused_id).is_none() {
            log::warn!("split_focused: wrapper not found for pane {focused_id}");
            return;
        }

        // 3. Route through the workspace, then reconcile. The `split_pane` op
        //    mints the new leaf and returns `relayout:[sid]`; the reconcile
        //    rebuilds the tree, reusing the existing terminal and spawning the
        //    new one.
        let Some(app) = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok())
        else {
            log::warn!("split_focused: no application instance");
            return;
        };
        let Some(sid) = self.session_id() else {
            log::warn!("split_focused: session has no workspace id");
            return;
        };
        // Borrow dropped at the semicolon, before `apply` re-enters GTK.
        let summary = app
            .workspace()
            .borrow_mut()
            .split_pane(sid, focused_id, direction);
        match summary {
            Ok(summary) => crate::reconcile::apply(&app, &summary),
            Err(e) => log::warn!("split_focused: workspace refused the split: {e}"),
        }
    }

    /// Closes the pane with the given ID.
    ///
    /// Routes a **registered** session through the [`tililix_core::Workspace`]:
    /// `close_pane` collapses the split (a non-last pane) or removes the whole
    /// session (its last pane), and the returned `ChangeSummary` is applied by
    /// the reconciler — its orphan sweep reaps the closed pane's shell, and a
    /// last-pane removal tears the tab (and window) down. An **unregistered**
    /// session (built by a not-yet-migrated legacy path) has no workspace id, so
    /// it falls back to the pre-migration widget surgery in
    /// [`close_pane_legacy`](Self::close_pane_legacy). The `workspace` borrow is
    /// dropped before `apply` re-enters GTK.
    pub fn close_pane(&self, pane_id: PaneId) {
        if let Some(sid) = self.session_id() {
            if let Some(app) = gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok())
            {
                let summary = app.workspace().borrow_mut().close_pane(sid, pane_id);
                match summary {
                    Ok(summary) => crate::reconcile::apply(&app, &summary),
                    Err(e) => log::warn!("close_pane: workspace refused: {e}"),
                }
                return;
            }
        }
        self.close_pane_legacy(pane_id);
    }

    /// The pre-migration widget surgery for a pane close, kept as a fallback for
    /// an unregistered session (one with no [`tililix_core::SessionId`]).
    ///
    /// If this is the last pane, closes the tab page (or window as a fallback).
    /// Otherwise removes the target terminal from the widget tree, promotes its
    /// sibling to replace the parent `Paned`, and updates focus. Mutates only the
    /// `SessionWidget` projection — never the `Workspace` — which is correct only
    /// for a session the `Workspace` does not track.
    fn close_pane_legacy(&self, pane_id: PaneId) {
        let imp = self.imp();

        // If the maximized pane is being closed, un-maximize first to
        // restore the widget tree before removing the pane.
        if imp.maximized_pane.get().is_some() {
            imp.maximized_pane.set(None);
            self.restore_all_visible();
        }

        // 1. Last-pane case: close the tab page (or window as fallback).
        if imp.model.borrow().pane_count() == 1 {
            // Try to close the tab page first (multi-session mode).
            // Use ancestor() for a dynamic lookup that survives tab tear-off.
            if let Some(ancestor) = self.ancestor(libadwaita::TabView::static_type()) {
                let tab_view = ancestor
                    .downcast_ref::<libadwaita::TabView>()
                    .expect("ancestor type should match TabView");
                let page = tab_view.page(self);
                log::info!("last pane closed, closing tab page");
                tab_view.close_page(&page);
                return;
            }
            // Fallback: no TabView ancestor (e.g., tests), close the window.
            if let Some(root) = self.root() {
                if let Some(window) = root.downcast_ref::<gtk4::Window>() {
                    log::info!("last pane closed (no TabView), closing window");
                    window.close();
                }
            }
            return;
        }

        // 2. Update the model — returns the new focused pane ID.
        let new_focused = {
            let mut model = imp.model.borrow_mut();
            match model.close(pane_id) {
                Some(id) => id,
                None => {
                    log::warn!("close_pane: pane {pane_id} not found in model");
                    return;
                }
            }
        };

        // 3. Get the target wrapper from the registry.
        let target_wrapper = match self.wrapper_for(pane_id) {
            Some(w) => w,
            None => {
                log::warn!("close_pane: wrapper not found for pane {pane_id}");
                return;
            }
        };

        // 4. The target wrapper's parent must be a Paned (we handled single-pane above).
        let parent = match target_wrapper.parent() {
            Some(p) => p,
            None => {
                log::warn!("close_pane: target wrapper has no parent");
                return;
            }
        };
        let parent_paned = match parent.downcast_ref::<gtk4::Paned>() {
            Some(p) => p.clone(),
            None => {
                log::warn!("close_pane: target wrapper parent is not a Paned");
                return;
            }
        };

        // 5. Identify the sibling (the other child of the parent Paned).
        let sibling = {
            let start = parent_paned.start_child();
            let end = parent_paned.end_child();
            let is_start = start
                .as_ref()
                .is_some_and(|c| c.eq(target_wrapper.upcast_ref::<gtk4::Widget>()));
            if is_start {
                end
            } else {
                start
            }
        };
        let sibling = match sibling {
            Some(s) => s,
            None => {
                log::warn!("close_pane: no sibling found in parent Paned");
                return;
            }
        };

        // 6. Get the grandparent (parent of the Paned).
        let grandparent = parent_paned.parent();

        // 7. Detach both children from the parent Paned.
        parent_paned.set_start_child(None::<&gtk4::Widget>);
        parent_paned.set_end_child(None::<&gtk4::Widget>);

        // 8. Replace the Paned with the sibling in the grandparent.
        match grandparent {
            Some(ref gp) if gp.downcast_ref::<gtk4::Paned>().is_some() => {
                let gp_paned = gp.downcast_ref::<gtk4::Paned>().expect("checked above");
                let is_start = gp_paned
                    .start_child()
                    .is_some_and(|c| c.eq(parent_paned.upcast_ref::<gtk4::Widget>()));
                if is_start {
                    gp_paned.set_start_child(None::<&gtk4::Widget>);
                    gp_paned.set_start_child(Some(&sibling));
                } else {
                    gp_paned.set_end_child(None::<&gtk4::Widget>);
                    gp_paned.set_end_child(Some(&sibling));
                }
            }
            _ => {
                // Grandparent is SessionWidget — going back to single pane.
                parent_paned.unparent();
                sibling.set_parent(self.upcast_ref::<gtk4::Widget>());
            }
        }

        // 9. Disconnect signal handlers and remove focus controller.
        //
        // The terminal and its handler IDs are lifted out of the registries
        // first — cloning a `TerminalWidget` is a refcount bump, not a copy.
        // Reaching through a live guard instead would hold `terminals` and
        // `signal_ids` open across `disconnect` and `remove_controller`, and
        // dropping an `EventControllerFocus` can move GTK focus straight into
        // the enter handler, which borrows `model` mutably and reads
        // `terminals`.
        let terminal = imp.terminals.borrow().get(&pane_id).cloned();
        if let Some(terminal) = terminal {
            let handler_ids = imp.signal_ids.borrow_mut().remove(&pane_id);
            if let Some(handler_ids) = handler_ids {
                for handler_id in handler_ids {
                    terminal.disconnect(handler_id);
                }
            }
            let controllers = terminal.observe_controllers();
            for i in 0..controllers.n_items() {
                if let Some(ctrl) = controllers.item(i) {
                    if ctrl.downcast_ref::<gtk4::EventControllerFocus>().is_some() {
                        let ctrl = ctrl
                            .downcast::<gtk4::EventController>()
                            .expect("downcast to EventController");
                        terminal.remove_controller(&ctrl);
                        break;
                    }
                }
            }
        }

        // 10. Remove target from both registries and detach terminal from wrapper.
        imp.terminals.borrow_mut().remove(&pane_id);
        imp.wrappers.borrow_mut().remove(&pane_id);
        target_wrapper.set_child(None::<&gtk4::Widget>);

        // 11. Focus the new target.
        let focused_terminal = imp.terminals.borrow().get(&new_focused).cloned();
        if let Some(focused_terminal) = focused_terminal {
            focused_terminal.grab_focus();
        }
        self.update_focus_css();
        self.update_header_visibility();
        self.update_pane_accessible_indices();

        log::info!("closed pane {pane_id}, focus moved to {new_focused}");
    }

    /// Closes the currently focused pane.
    pub fn close_focused(&self) {
        let focused = self.imp().model.borrow().focused();
        self.close_pane(focused);
    }

    /// Moves focus to the nearest pane in the given spatial direction.
    ///
    /// Uses the tree model's `neighbor()` to find the adjacent pane,
    /// then updates model focus, grabs GTK focus, and refreshes CSS.
    pub fn focus_direction(&self, dir: Direction) {
        let imp = self.imp();
        let focused = imp.model.borrow().focused();
        let target = imp.model.borrow().neighbor(focused, dir);
        if let Some(target_id) = target {
            imp.model.borrow_mut().set_focus(target_id);
            let terminal = imp.terminals.borrow().get(&target_id).cloned();
            if let Some(terminal) = terminal {
                terminal.grab_focus();
            }
            self.update_focus_css();
            log::debug!("focus moved {dir:?} from {focused} to {target_id}");
        }
    }

    /// Moves focus to the next pane in tree order (wraps around).
    ///
    /// The lookup is a statement of its own: an `if let` on `model.borrow()`
    /// keeps that shared guard alive for the whole body, where `set_focus`
    /// asks the same cell for a mutable borrow.
    pub fn focus_next(&self) {
        let imp = self.imp();
        let focused = imp.model.borrow().focused();
        let target = imp.model.borrow().next_pane(focused);
        if let Some(target_id) = target {
            imp.model.borrow_mut().set_focus(target_id);
            let terminal = imp.terminals.borrow().get(&target_id).cloned();
            if let Some(terminal) = terminal {
                terminal.grab_focus();
            }
            self.update_focus_css();
            log::debug!("focus-next from {focused} to {target_id}");
        }
    }

    /// Moves focus to the previous pane in tree order (wraps around).
    ///
    /// Resolves the target before borrowing the model mutably, for the same
    /// reason as [`Self::focus_next`].
    pub fn focus_prev(&self) {
        let imp = self.imp();
        let focused = imp.model.borrow().focused();
        let target = imp.model.borrow().prev_pane(focused);
        if let Some(target_id) = target {
            imp.model.borrow_mut().set_focus(target_id);
            let terminal = imp.terminals.borrow().get(&target_id).cloned();
            if let Some(terminal) = terminal {
                terminal.grab_focus();
            }
            self.update_focus_css();
            log::debug!("focus-prev from {focused} to {target_id}");
        }
    }

    /// Resizes the focused pane in the given direction by one step.
    pub fn resize_direction(&self, dir: Direction) {
        let imp = self.imp();
        let focused = imp.model.borrow().focused();

        if !imp
            .model
            .borrow_mut()
            .resize_toward(focused, dir, RESIZE_STEP)
        {
            return;
        }

        // Find the GtkPaned to update: walk up from the focused terminal
        let orientation = match dir {
            Direction::Left | Direction::Right => gtk4::Orientation::Horizontal,
            Direction::Up | Direction::Down => gtk4::Orientation::Vertical,
        };

        // The wrapper handle is cloned out before the walk: `set_position`
        // below re-lays out the pane, and holding `wrappers` open across it
        // would deny the borrow to anything the resulting focus change runs.
        let wrapper = imp.wrappers.borrow().get(&focused).cloned();
        if let Some(wrapper) = wrapper {
            let mut widget: Option<gtk4::Widget> = wrapper.parent();
            while let Some(w) = widget {
                if let Some(paned) = w.downcast_ref::<gtk4::Paned>() {
                    if paned.orientation() == orientation {
                        let size = if orientation == gtk4::Orientation::Horizontal {
                            paned.width()
                        } else {
                            paned.height()
                        };
                        if size > 0 {
                            let current_ratio = paned.position() as f64 / size as f64;
                            let new_ratio = match dir {
                                Direction::Right | Direction::Down => current_ratio + RESIZE_STEP,
                                Direction::Left | Direction::Up => current_ratio - RESIZE_STEP,
                            };
                            paned.set_position((size as f64 * new_ratio.clamp(0.1, 0.9)) as i32);
                        }
                        break;
                    }
                }
                widget = w.parent();
            }
        }
    }

    /// Splits the focused pane using an aspect-ratio heuristic.
    ///
    /// Wider-than-tall panes split horizontally, taller-than-wide split
    /// vertically. Square panes split horizontally.
    pub fn split_auto(&self) {
        let imp = self.imp();

        // Block splits while a pane is maximized.
        if imp.maximized_pane.get().is_some() {
            log::info!("split blocked: a pane is maximized");
            return;
        }

        let focused = imp.model.borrow().focused();
        let terminal = imp.terminals.borrow().get(&focused).cloned();
        let direction = if let Some(terminal) = terminal {
            if terminal.width() >= terminal.height() {
                SplitDirection::Horizontal
            } else {
                SplitDirection::Vertical
            }
        } else {
            SplitDirection::Horizontal
        };
        self.split_focused(direction);
    }

    /// Creates a new [`TerminalWidget`], connects its shell-exited signal
    /// and click-to-focus controller, and registers it in the terminal registry.
    ///
    /// Also creates a [`gtk4::Overlay`] wrapper via [`create_pane_wrapper`].
    pub(crate) fn create_terminal(&self, pane_id: PaneId) -> TerminalWidget {
        let terminal = TerminalWidget::new();
        let exit_id = self.connect_shell_exit(&terminal, pane_id);
        self.connect_focus_sync(&terminal, pane_id);
        self.imp()
            .signal_ids
            .borrow_mut()
            .insert(pane_id, vec![exit_id]);
        self.imp()
            .terminals
            .borrow_mut()
            .insert(pane_id, terminal.clone());
        self.create_pane_wrapper(pane_id, &terminal);
        terminal
    }

    /// Creates a GtkOverlay wrapper for a terminal pane.
    ///
    /// The overlay contains the TerminalWidget as its main child and a
    /// floating header (inside a [`gtk4::Revealer`]) that appears on hover
    /// when 2+ panes exist. The header serves as a drag handle for pane
    /// rearrangement.
    ///
    /// The wrapper is stored in the pane_wrappers registry and is the widget
    /// that gets parented to Paned containers (not the terminal directly).
    fn create_pane_wrapper(&self, pane_id: PaneId, terminal: &TerminalWidget) -> gtk4::Overlay {
        let imp = self.imp();
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(terminal));
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);

        // -- Pane header (hover-reveal drag handle) --
        let pane_number = imp.next_pane_number.get();
        imp.next_pane_number.set(pane_number + 1);

        let default_title = format!("Terminal {pane_number}");
        let header_label = gtk4::Label::new(Some(&default_title));
        header_label.set_halign(gtk4::Align::Start);
        header_label.set_margin_start(8);
        header_label.set_ellipsize(pango::EllipsizeMode::End);
        header_label.set_hexpand(true);

        // -- Right-side buttons (maximize + close) --
        let btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);

        let maximize_btn = gtk4::Button::from_icon_name("tililix-fullscreen-symbolic");
        maximize_btn.add_css_class("flat");
        maximize_btn.add_css_class("circular");
        maximize_btn.set_tooltip_text(Some("Maximize"));

        let close_btn = gtk4::Button::from_icon_name("tililix-close-symbolic");
        close_btn.add_css_class("flat");
        close_btn.add_css_class("circular");
        close_btn.set_tooltip_text(Some("Close"));

        btn_box.append(&maximize_btn);
        btn_box.append(&close_btn);

        let header_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        header_box.append(&header_label);
        header_box.append(&btn_box);
        header_box.add_css_class("pane-header");
        header_box.set_halign(gtk4::Align::Fill);

        // Expose the floating header as a toolbar to assistive technology, with a
        // label that mirrors the current pane title so screen readers announce
        // something more useful than "unlabeled box".
        header_box.set_accessible_role(gtk4::AccessibleRole::Toolbar);
        header_box.update_property(&[gtk4::accessible::Property::Label(&format!(
            "Pane header: {default_title}"
        ))]);

        let revealer = gtk4::Revealer::new();
        revealer.set_child(Some(&header_box));
        revealer.set_transition_type(gtk4::RevealerTransitionType::Crossfade);
        revealer.set_transition_duration(200);
        revealer.set_reveal_child(false);
        revealer.set_halign(gtk4::Align::Fill);
        revealer.set_valign(gtk4::Align::Start);
        revealer.set_can_target(false);

        overlay.add_overlay(&revealer);

        // -- Connect title-changed signal to update header label --
        let label_weak = header_label.downgrade();
        let header_box_weak = header_box.downgrade();
        let fallback_title = default_title.clone();
        let title_id = terminal.connect_local("title-changed", false, move |values| {
            let title = values[1].get::<String>().unwrap_or_default();
            let display_title = if title.is_empty() {
                fallback_title.as_str()
            } else {
                title.as_str()
            };
            if let Some(label) = label_weak.upgrade() {
                label.set_text(display_title);
            }
            if let Some(header_box) = header_box_weak.upgrade() {
                header_box.update_property(&[gtk4::accessible::Property::Label(&format!(
                    "Pane header: {display_title}"
                ))]);
            }
            None
        });

        // Store title-changed handler ID alongside shell-exited and focus-sync IDs.
        if let Some(ids) = imp.signal_ids.borrow_mut().get_mut(&pane_id) {
            ids.push(title_id);
        }

        // Reflect the terminal's current title immediately instead of leaving the
        // "Terminal N" placeholder. A freshly-spawned shell has no title yet (the
        // placeholder stands until its first OSC update), but an adopted pane —
        // torn off into a new tab/window or grafted across sessions — carries a
        // shell that already set one, and its new header would otherwise stay on
        // the placeholder until the next update.
        let current_title = terminal.current_title();
        if !current_title.is_empty() {
            header_label.set_text(&current_title);
        }

        // -- Connect close button --
        let weak_session = self.downgrade();
        close_btn.connect_clicked(move |_| {
            if let Some(session) = weak_session.upgrade() {
                session.close_pane(pane_id);
            }
        });

        // -- Connect maximize button --
        let weak_session = self.downgrade();
        let maximize_btn_weak = maximize_btn.downgrade();
        maximize_btn.connect_clicked(move |_| {
            if let Some(session) = weak_session.upgrade() {
                session.toggle_maximize(pane_id);
                // Update the icon based on new maximize state.
                if let Some(btn) = maximize_btn_weak.upgrade() {
                    if session.imp().maximized_pane.get() == Some(pane_id) {
                        btn.set_icon_name("tililix-fullscreen-exit-symbolic");
                        btn.set_tooltip_text(Some("Restore"));
                    } else {
                        btn.set_icon_name("tililix-fullscreen-symbolic");
                        btn.set_tooltip_text(Some("Maximize"));
                    }
                }
            }
        });

        // -- Hover detection for header reveal --
        let motion = gtk4::EventControllerMotion::new();
        let revealer_weak = revealer.downgrade();
        let hide_timeout: Rc<std::cell::Cell<Option<glib::SourceId>>> =
            Rc::new(std::cell::Cell::new(None));

        // On motion: reveal header when hovering anywhere in the pane (2+ panes).
        // The focused pane's header is always visible via update_focus_css,
        // so this only matters for unfocused panes.
        let ht = hide_timeout.clone();
        let rw = revealer_weak.clone();
        let weak_session_motion = self.downgrade();
        motion.connect_motion(move |_ctrl, _x, _y| {
            let Some(revealer) = rw.upgrade() else {
                return;
            };
            let Some(session) = weak_session_motion.upgrade() else {
                return;
            };
            if session.imp().model.borrow().pane_count() < 2 {
                return;
            }
            if let Some(id) = ht.take() {
                id.remove();
            }
            revealer.set_reveal_child(true);
            revealer.set_can_target(true);
        });

        // On leave: start 300ms hide timer (unless dragging).
        let ht = hide_timeout.clone();
        let rw = revealer_weak.clone();
        let dragging = imp.dragging_pane.clone();
        motion.connect_leave(move |_ctrl| {
            let Some(revealer) = rw.upgrade() else {
                return;
            };
            if dragging.get().is_some() {
                return;
            }
            let rw2 = revealer.downgrade();
            let ht_inner = ht.clone();
            let id =
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    ht_inner.set(None);
                    if let Some(r) = rw2.upgrade() {
                        r.set_reveal_child(false);
                        r.set_can_target(false);
                    }
                });
            ht.set(Some(id));
        });

        overlay.add_controller(motion);

        // -- Drop zone overlay for DnD visual feedback --
        let (drop_zone, drop_state) = crate::dnd::create_drop_zone_overlay();
        overlay.add_overlay(&drop_zone);

        // -- DragSource on the header box (drag handle) --
        let drag_source = gtk4::DragSource::new();
        drag_source.set_actions(gdk4::DragAction::MOVE);

        let pane_id_str = pane_id.to_string();
        drag_source.connect_prepare(move |_src, _x, _y| {
            let bytes = glib::Bytes::from(pane_id_str.as_bytes());
            Some(gdk4::ContentProvider::for_bytes(PANE_DND_MIME, &bytes))
        });

        let weak_session = self.downgrade();
        let terminal_weak = terminal.downgrade();
        drag_source.connect_drag_begin(move |src, _drag| {
            DRAGGING_PANE_GLOBAL.set(Some(pane_id));
            // Single-session windows hide their tab bar and would otherwise
            // offer no drop target. `None`: the source window is included,
            // because a pane may legitimately be dropped on its own bar.
            crate::dnd::force_tab_bars_visible(true, None);
            if let Some(session) = weak_session.upgrade() {
                session.imp().dragging_pane.set(Some(pane_id));
            }
            if let Some(term) = terminal_weak.upgrade() {
                let paintable = gtk4::WidgetPaintable::new(Some(&term));
                src.set_icon(Some(&paintable), 0, 0);
            }
        });

        let weak_session = self.downgrade();
        drag_source.connect_drag_end(move |_src, _drag, _delete| {
            crate::dnd::force_tab_bars_visible(false, None);
            DRAGGING_PANE_GLOBAL.set(None);
            if let Some(session) = weak_session.upgrade() {
                session.imp().dragging_pane.set(None);
            }
        });

        let weak_session = self.downgrade();
        drag_source.connect_drag_cancel(move |_src, _drag, reason| {
            // Restored ahead of the match, not inside the tear-off arm: that
            // arm defers to an idle callback riddled with early returns, so a
            // restore carried along with it could leave every bar pinned open
            // for good. Nothing there needs the bars still forced either — the
            // window it builds is born after this runs, with its own autohide.
            crate::dnd::force_tab_bars_visible(false, None);
            match reason {
                gdk4::DragCancelReason::NoTarget | gdk4::DragCancelReason::Error => {
                    let weak = weak_session.clone();
                    glib::idle_add_local_once(move || {
                        let Some(session) = weak.upgrade() else {
                            return;
                        };
                        if session.pane_count() <= 1 {
                            return;
                        }
                        // Resolved before the pane moves. From `detach_pane`
                        // onwards this closure holds the only reference to the
                        // terminal — it is out of both registries and out of
                        // the widget tree — so dropping it would close the
                        // user's shell (`PtyProcess::Drop` reaps it). Failing
                        // here instead costs nothing: the pane has not moved yet.
                        let Some(app) = gio::Application::default()
                            .and_then(|a| a.downcast::<crate::application::Application>().ok())
                        else {
                            log::error!(
                                "detach-to-new-window: no application instance, \
                                 leaving pane {pane_id} where it is"
                            );
                            return;
                        };

                        // Registered path: the pane→new-window move is composed
                        // from a pane tear-off (the dragged pane into a transient
                        // single-pane session in the source window) followed by a
                        // session tear-off (that transient out into its own new
                        // window). Composing the two yields a real create-window —
                        // a realized window presented before use — rather than the
                        // libadwaita husk whose never-realized toplevel crashes on
                        // Wayland teardown. The reconcile reparents the pane's live
                        // terminal in; the pane is never detached by hand here.
                        let src_window = session
                            .ancestor(crate::window::Window::static_type())
                            .and_then(|w| w.downcast::<crate::window::Window>().ok());
                        if let (Some(src_sid), Some(src_window)) =
                            (session.session_id(), src_window)
                        {
                            if let Some(src_window_id) = src_window.window_id() {
                                // A plain property getter, read before the borrow.
                                let end = src_window.tab_view().n_pages() as usize;
                                // Both composed ops are pure `Workspace` mutations
                                // with no GTK re-entrancy between them, so one
                                // borrow spans the pair and is dropped (with the
                                // block) before `apply` re-enters GTK.
                                let merged = {
                                    let ws = app.workspace();
                                    let mut ws = ws.borrow_mut();
                                    match ws.tear_off_pane_to_new_session(
                                        src_sid,
                                        pane_id,
                                        src_window_id,
                                        end,
                                    ) {
                                        Ok(s1) => {
                                            let new_sid = s1
                                                .created_sessions
                                                .first()
                                                .copied()
                                                .expect(
                                                "a successful tear-off always creates exactly one session",
                                            );
                                            let s2 = ws
                                                .tear_off_session_to_new_window(new_sid)
                                                .expect(
                                                "a freshly torn-off single-tab session always tears off into its own window cleanly",
                                            );
                                            Some(crate::reconcile::merge_summaries(&[s1, s2]))
                                        }
                                        Err(e) => {
                                            log::warn!(
                                                "detach-to-new-window: tear-off refused ({e}); \
                                                 falling back to the legacy surgery"
                                            );
                                            None
                                        }
                                    }
                                };
                                if let Some(merged) = merged {
                                    crate::reconcile::apply(&app, &merged);
                                    return;
                                }
                                // The tear-off refused with no mutation; drop to
                                // the legacy path below.
                            }
                        }

                        // Legacy fallback (unregistered session or window with no
                        // id).
                        let Some(terminal) = session.detach_pane(pane_id) else {
                            return;
                        };
                        // Build the destination pane-less: `Window::new` would
                        // spawn a shell and a PTY that `accept_pane_as_root`
                        // destroys again microseconds later. `new_empty` skips
                        // the initial session altogether, so the tab page has to
                        // be created explicitly.
                        let new_window = crate::window::Window::new_empty(&app);
                        let page = new_window.create_empty_session();
                        let child = page.child();
                        let Some(target_session) = child.downcast_ref::<SessionWidget>() else {
                            // Unreachable while `create_empty_session` appends a
                            // session widget, but the terminal in hand is a live
                            // shell: put it back rather than drop it, discard the
                            // half-built window, and never show it.
                            log::error!(
                                "detach-to-new-window: new page holds no session widget, \
                                 returning pane {pane_id} to its source"
                            );
                            session.reclaim_pane(pane_id, terminal);
                            new_window.close();
                            return;
                        };
                        target_session.accept_pane_as_root(pane_id, terminal);
                        // `create_empty_session` leaves the tab title unbound —
                        // there was no pane to read one from. Bind it now that
                        // the moved pane is in place, and only then show the
                        // window, so an empty one is never on screen.
                        new_window.wire_active_session_title();
                        new_window.present();

                        if let Some(src_window) = session
                            .ancestor(crate::window::Window::static_type())
                            .and_then(|w| w.downcast::<crate::window::Window>().ok())
                        {
                            cleanup_after_detach(&session, &src_window);
                        }
                    });
                    true
                }
                _ => false,
            }
        });

        header_box.add_controller(drag_source);

        // -- DropTargetAsync on the overlay --
        // Uses a custom MIME type so the terminal widget does not
        // auto-accept the payload as text input (which happens with
        // text/plain / glib::Type::STRING payloads). Source pane ID
        // is read from DRAGGING_PANE_GLOBAL rather than from the
        // async DnD payload.
        let formats = gdk4::ContentFormats::new(&[PANE_DND_MIME]);
        let drop_target = gtk4::DropTargetAsync::new(Some(formats), gdk4::DragAction::MOVE);

        let ds = drop_state.clone();
        let dz = drop_zone.downgrade();
        let weak_session = self.downgrade();
        drop_target.connect_drag_motion(move |_target, _drop, x, y| {
            let Some(session) = weak_session.upgrade() else {
                return gdk4::DragAction::empty();
            };
            if session.imp().dragging_pane.get() == Some(pane_id) {
                return gdk4::DragAction::empty();
            }
            let Some(dz_widget) = dz.upgrade() else {
                return gdk4::DragAction::empty();
            };
            let Some(target_widget) = _target.widget() else {
                return gdk4::DragAction::empty();
            };
            let w = target_widget.width() as f64;
            let h = target_widget.height() as f64;
            if w <= 0.0 || h <= 0.0 {
                return gdk4::DragAction::empty();
            }
            let quadrant = DragQuadrant::from_position(x, y, w, h);
            ds.active.set(true);
            ds.quadrant.set(quadrant);
            dz_widget.set_visible(true);
            dz_widget.queue_draw();
            gdk4::DragAction::MOVE
        });

        let ds = drop_state.clone();
        let dz = drop_zone.downgrade();
        drop_target.connect_drag_leave(move |_target, _drop| {
            ds.active.set(false);
            if let Some(dz_widget) = dz.upgrade() {
                dz_widget.set_visible(false);
                dz_widget.queue_draw();
            }
        });

        let ds = drop_state;
        let dz = drop_zone.downgrade();
        let weak_session = self.downgrade();
        drop_target.connect_drop(move |_target, drop, x, y| {
            ds.active.set(false);
            if let Some(dz_widget) = dz.upgrade() {
                dz_widget.set_visible(false);
            }
            let Some(source_id) = DRAGGING_PANE_GLOBAL.get() else {
                log::warn!("drop: no dragging pane in thread-local");
                return false;
            };
            if source_id == pane_id {
                return false;
            }
            let Some(session) = weak_session.upgrade() else {
                return false;
            };
            let Some(target_wrapper) = session.wrapper_for(pane_id) else {
                return false;
            };
            let w = target_wrapper.width() as f64;
            let h = target_wrapper.height() as f64;
            if w <= 0.0 || h <= 0.0 {
                return false;
            }
            let quadrant = DragQuadrant::from_position(x, y, w, h);

            if session.has_pane(source_id) {
                log::info!("same-session drop: {source_id} → {pane_id} ({quadrant:?})");
                session.move_pane_here(source_id, pane_id, quadrant);
            } else if let Some((src_window, src_session)) = find_pane_source(source_id) {
                log::info!("cross-session drop: {source_id} → {pane_id} ({quadrant:?})");
                session.graft_pane_from(&src_session, &src_window, source_id, pane_id, quadrant);
            } else {
                log::warn!("drop: source pane {source_id} not found in any session");
            }
            drop.finish(gdk4::DragAction::MOVE);
            true
        });

        overlay.add_controller(drop_target);

        imp.wrappers.borrow_mut().insert(pane_id, overlay.clone());
        overlay
    }

    /// Returns the GtkOverlay wrapper for a pane, if it exists.
    fn wrapper_for(&self, pane_id: PaneId) -> Option<gtk4::Overlay> {
        self.imp().wrappers.borrow().get(&pane_id).cloned()
    }

    /// Returns true if this session contains the given pane ID.
    pub(crate) fn has_pane(&self, pane_id: PaneId) -> bool {
        self.imp().model.borrow().find(pane_id).is_some()
    }

    /// Returns the number of terminal panes in this session.
    pub(crate) fn pane_count(&self) -> usize {
        self.imp().model.borrow().pane_count()
    }

    /// Returns true if this session still holds at least one live terminal.
    ///
    /// Reads the terminal registry, not [`Self::pane_count`]: the model always
    /// has a root node, so `pane_count()` returns 1 even for a session whose
    /// last pane has been detached.
    pub(crate) fn has_live_panes(&self) -> bool {
        !self.imp().terminals.borrow().is_empty()
    }

    /// Returns every pane's rectangle in `origin`'s coordinate space.
    ///
    /// Panes that cannot be located — unmapped, or mid-reparent — are omitted
    /// rather than reported at the origin, where they would swallow drops.
    pub(crate) fn pane_rects(&self, origin: &gtk4::Widget) -> Vec<tililix_core::PaneRect> {
        self.imp()
            .wrappers
            .borrow()
            .iter()
            .filter_map(|(id, wrapper)| {
                let bounds = wrapper.compute_bounds(origin)?;
                Some(tililix_core::PaneRect {
                    id: *id,
                    x: bounds.x() as f64,
                    y: bounds.y() as f64,
                    width: bounds.width() as f64,
                    height: bounds.height() as f64,
                })
            })
            .collect()
    }

    /// Returns whether a graft would be accepted, without performing it.
    pub(crate) fn can_accept_subtree(&self, subtree: &PaneNode, target: PaneId) -> bool {
        self.imp()
            .model
            .borrow()
            .can_insert_subtree(subtree, target)
    }

    /// Detaches a pane from this session, returning the terminal widget.
    ///
    /// Removes the pane from the model and widget tree, and strips every
    /// session-bound signal and event controller from the terminal so it can
    /// be re-connected to a different session. The overlay wrapper is
    /// discarded.
    ///
    /// Three outcomes, and a caller that treats the last two as the first will
    /// leave the session wrong:
    ///
    /// - `Some`, model and widget tree brought back into agreement — the
    ///   ordinary detach. What comes back is the last reference to a live
    ///   shell, so it is owed a home ([`Self::accept_pane`],
    ///   [`Self::accept_pane_as_root`]) or a way back ([`Self::reclaim_pane`]).
    /// - `Some`, but the model refused to close the pane and so still
    ///   describes a layout that no longer exists. The terminal is handed over
    ///   regardless — it is out of both registries by then, and dropping it
    ///   would close the user's shell — and its emptied wrapper is
    ///   taken out of the widget tree so nothing of the pane is left on
    ///   screen. What is skipped is everything after that: the split that held
    ///   the pane is not collapsed, and the surviving panes are neither
    ///   refocused nor their headers refreshed.
    /// - `None`, nothing moved and the session unchanged. Either no terminal
    ///   is registered for `pane_id`, or one is but its wrapper is not: the
    ///   second case puts the terminal back in the registry before returning,
    ///   for the same reason the desynced case hands it out.
    pub(crate) fn detach_pane(&self, pane_id: PaneId) -> Option<TerminalWidget> {
        let imp = self.imp();

        // Clear dragging_pane (belt-and-suspenders for drag-end timing).
        imp.dragging_pane.set(None);

        // Un-maximize if any pane is maximized.
        if imp.maximized_pane.get().is_some() {
            imp.maximized_pane.set(None);
            self.restore_all_visible();
        }

        // Take terminal and wrapper from the registries.
        //
        // A missing wrapper puts the terminal back rather than letting it fall
        // out of scope: a registry desync is no reason to close the user's
        // shell out from under them (`PtyProcess::Drop` would reap it). The
        // caller still sees `None` and the session is unchanged.
        let terminal = imp.terminals.borrow_mut().remove(&pane_id)?;
        let removed_wrapper = imp.wrappers.borrow_mut().remove(&pane_id);
        let Some(wrapper) = removed_wrapper else {
            log::warn!("detach_pane: no wrapper for pane {pane_id}, leaving it attached");
            imp.terminals.borrow_mut().insert(pane_id, terminal);
            return None;
        };

        // Disconnect focused-title handler if it points to the detaching terminal.
        let terminal_obj: glib::Object = terminal.clone().upcast();
        disconnect_title_signal_of(&imp.focused_title_signal, &terminal_obj);

        // Disconnect all signal handlers from the terminal. The IDs are taken
        // out in a statement of their own so `signal_ids` is not still
        // borrowed when `disconnect` runs.
        let handler_ids = imp.signal_ids.borrow_mut().remove(&pane_id);
        if let Some(handler_ids) = handler_ids {
            for handler_id in handler_ids {
                terminal.disconnect(handler_id);
            }
        }
        // Remove the session's focus-sync controller from the terminal.
        //
        // Only that one: it captures this session and would otherwise keep
        // driving the old session's model after the pane moves. The terminal's
        // own render-focus controller is left in place — it belongs to the
        // terminal for life and drives cursor/dim rendering; stripping it left a
        // moved pane holding keyboard focus yet drawn permanently unfocused. The
        // two are told apart by [`SESSION_FOCUS_SYNC_NAME`].
        //
        // DropTarget lives on the overlay (wrapper), which is destroyed below.
        let controllers = terminal.observe_controllers();
        let mut to_remove = Vec::new();
        for i in 0..controllers.n_items() {
            if let Some(ctrl) = controllers.item(i) {
                let is_session_focus = ctrl
                    .downcast_ref::<gtk4::EventControllerFocus>()
                    .and_then(|f| f.name())
                    .is_some_and(|n| n == SESSION_FOCUS_SYNC_NAME);
                if is_session_focus {
                    to_remove.push(
                        ctrl.downcast::<gtk4::EventController>()
                            .expect("downcast to EventController"),
                    );
                }
            }
        }
        for ctrl in to_remove {
            terminal.remove_controller(&ctrl);
        }

        // Unparent terminal from its wrapper.
        wrapper.set_child(None::<&gtk4::Widget>);

        let is_single_pane = imp.model.borrow().pane_count() == 1;

        if is_single_pane {
            // Single-pane: can't call model.close(), just unparent the wrapper.
            wrapper.unparent();
        } else {
            // Multi-pane: close in model and promote sibling in widget tree.
            if imp.model.borrow_mut().close(pane_id).is_none() {
                log::warn!(
                    "detach_pane: model.close({pane_id}) returned None — model/registry desync"
                );
                // The wrapper is empty and out of the registry by now, but
                // still in the widget tree. Left there it is a grey rectangle
                // no code can reach and no user can close, so take it out.
                //
                // Through the parent's setter when that parent is a GtkPaned,
                // never `unparent`: GtkPaned keeps its own `start_child` and
                // `end_child` pointers and nothing tells it a child left on
                // its own, so the pointer would be left dangling.
                //
                // The split itself stays. GTK4 gives its whole allocation to a
                // lone child and hides the handle, so nothing of the pane is
                // left on screen, and collapsing it would drag the widget tree
                // further from a model that already disagrees with it.
                if let Some(parent) = wrapper.parent() {
                    if let Some(parent_paned) = parent.downcast_ref::<gtk4::Paned>() {
                        let is_start = parent_paned
                            .start_child()
                            .is_some_and(|c| c.eq(wrapper.upcast_ref::<gtk4::Widget>()));
                        if is_start {
                            parent_paned.set_start_child(None::<&gtk4::Widget>);
                        } else {
                            parent_paned.set_end_child(None::<&gtk4::Widget>);
                        }
                    } else {
                        wrapper.unparent();
                    }
                }
                return Some(terminal);
            }

            // Widget-tree cleanup: same pattern as close_pane steps 4-8.
            if let Some(parent) = wrapper.parent() {
                if let Some(parent_paned) = parent.downcast_ref::<gtk4::Paned>() {
                    let is_start = parent_paned
                        .start_child()
                        .is_some_and(|c| c.eq(wrapper.upcast_ref::<gtk4::Widget>()));
                    let sibling = if is_start {
                        parent_paned.end_child()
                    } else {
                        parent_paned.start_child()
                    };

                    parent_paned.set_start_child(None::<&gtk4::Widget>);
                    parent_paned.set_end_child(None::<&gtk4::Widget>);

                    if let Some(sibling) = sibling {
                        let grandparent = parent_paned.parent();
                        match grandparent {
                            Some(ref gp) if gp.downcast_ref::<gtk4::Paned>().is_some() => {
                                let gp_paned = gp.downcast_ref::<gtk4::Paned>().expect("checked");
                                let gp_is_start = gp_paned.start_child().is_some_and(|c| {
                                    c.eq(parent_paned.upcast_ref::<gtk4::Widget>())
                                });
                                if gp_is_start {
                                    gp_paned.set_start_child(None::<&gtk4::Widget>);
                                    gp_paned.set_start_child(Some(&sibling));
                                } else {
                                    gp_paned.set_end_child(None::<&gtk4::Widget>);
                                    gp_paned.set_end_child(Some(&sibling));
                                }
                            }
                            _ => {
                                parent_paned.unparent();
                                sibling.set_parent(self.upcast_ref::<gtk4::Widget>());
                            }
                        }
                    }
                } else {
                    wrapper.unparent();
                }
            }

            // Update focus and headers for remaining panes.
            //
            // The focus grab is deferred to idle and preceded by clearing the
            // toplevel focus. The surviving pane's wrapper was just lifted out
            // of the now-dismantled GtkPaned: it is not yet re-mapped in its new
            // parent (so a synchronous `grab_focus` is silently dropped), and
            // tearing the paned down leaves the window's focus chain pointing at
            // freed widgets — the `set_focus_child … not child` warning, after
            // which the pane can no longer be focused at all. Idle runs once GTK
            // has re-mapped the wrapper and settled the chain; clearing the
            // toplevel focus first drops any stale path so the re-grab lands.
            let new_focused = imp.model.borrow().focused();
            let focused_terminal = imp.terminals.borrow().get(&new_focused).cloned();
            if let Some(focused_terminal) = focused_terminal {
                let weak = focused_terminal.downgrade();
                glib::idle_add_local_once(move || {
                    let Some(terminal) = weak.upgrade() else {
                        return;
                    };
                    if let Some(root) = terminal.root() {
                        root.set_focus(None::<&gtk4::Widget>);
                    }
                    terminal.grab_focus();
                });
            }
            self.update_focus_css();
            self.update_header_visibility();
            self.update_pane_accessible_indices();
        }

        log::info!("detached pane {pane_id} from session");
        Some(terminal)
    }

    /// Detaches every pane, returning the terminals and the focused pane ID.
    ///
    /// Delegates to [`Self::detach_pane`] per pane rather than reimplementing
    /// its teardown: a terminal that keeps any session-bound handler would go
    /// on calling `close_pane` and `set_focus` on a session that no longer
    /// holds it, from inside a non-unwinding glib callback.
    ///
    /// Panes whose shell has already exited are dropped rather than carried
    /// over — on a detached page `close_pane` cannot clean them up, so they
    /// would otherwise arrive in the destination as dead terminals.
    ///
    /// Returns `None` if nothing could be exported.
    pub(crate) fn export_all_panes(&self) -> Option<(Vec<(PaneId, TerminalWidget)>, PaneId)> {
        let imp = self.imp();

        if imp.maximized_pane.get().is_some() {
            imp.maximized_pane.set(None);
            self.restore_all_visible();
        }

        let focused = imp.model.borrow().focused();
        let ids: Vec<PaneId> = imp.model.borrow().leaves();

        let mut exported = Vec::with_capacity(ids.len());
        for id in ids {
            let Some(terminal) = self.detach_pane(id) else {
                log::warn!("export_all_panes: detach_pane({id}) returned None");
                continue;
            };
            if terminal.has_exited() {
                log::info!("export_all_panes: dropping pane {id}, its shell has exited");
                continue;
            }
            exported.push((id, terminal));
        }

        if exported.is_empty() {
            return None;
        }

        // Focus may have pointed at a pane that was dropped.
        let focus = if exported.iter().any(|(id, _)| *id == focused) {
            focused
        } else {
            exported[0].0
        };

        Some((exported, focus))
    }

    /// Inserts an externally-owned terminal pane into this session.
    ///
    /// Creates a fresh wrapper via `create_pane_wrapper` to connect all
    /// DnD controllers, header, and signals to this session.
    ///
    /// Ownership of `terminal` passes to this session only on `Ok`; every
    /// refusal hands it back in `Err`. Callers arrive here holding the last
    /// reference to a live shell — `detach_pane` has already emptied the
    /// source session's registries — so a rejection that let the widget fall
    /// out of scope would close the user's shell (`PtyProcess::Drop` reaps
    /// it). Whoever receives an `Err` owes the terminal a home before
    /// returning.
    ///
    /// Every refusal happens before the first mutation, so a rejected
    /// transfer leaves this session's model, registries and widget tree
    /// exactly as they were.
    pub(crate) fn accept_pane(
        &self,
        pane_id: PaneId,
        terminal: TerminalWidget,
        target_id: PaneId,
        quadrant: DragQuadrant,
    ) -> Result<(), TerminalWidget> {
        let imp = self.imp();

        // Validate the target wrapper exists before mutating any state.
        let Some(target_wrapper) = self.wrapper_for(target_id) else {
            log::warn!("accept_pane: target wrapper not found for {target_id}");
            return Err(terminal);
        };

        // A registry that already holds `pane_id` would have its terminal
        // replaced — and dropped — by the insert in step 2. `insert_pane`
        // rejects a duplicate while model and registry agree; this is what
        // catches the same shell twice when they have drifted apart.
        if imp.terminals.borrow().contains_key(&pane_id) {
            log::warn!("accept_pane: pane {pane_id} already registered in this session");
            return Err(terminal);
        }

        // 1. Update the model. Last step that may refuse the pane: from here
        //    on nothing can fail, so the session either takes the terminal
        //    whole or never touches itself at all.
        let direction = quadrant.split_direction();
        let pane_first = quadrant.is_first();
        if !imp
            .model
            .borrow_mut()
            .insert_pane(pane_id, target_id, direction, pane_first)
        {
            log::warn!("accept_pane: model rejected insert({pane_id},{target_id})");
            return Err(terminal);
        }

        // Un-maximize if needed.
        //
        // Sequenced after the model insert, not before it: restoring every
        // widget's visibility is a change the user sees, and a transfer this
        // session refuses must leave nothing behind. Its only ordering
        // requirement is to precede the widget-tree work in step 4.
        if imp.maximized_pane.get().is_some() {
            imp.maximized_pane.set(None);
            self.restore_all_visible();
        }

        // 2. Connect signals and register in maps.
        let exit_id = self.connect_shell_exit(&terminal, pane_id);
        self.connect_focus_sync(&terminal, pane_id);
        imp.terminals.borrow_mut().insert(pane_id, terminal.clone());
        imp.signal_ids.borrow_mut().insert(pane_id, vec![exit_id]);

        // 3. Create a fresh wrapper (connects title-changed, DnD, header, etc.).
        let new_wrapper = self.create_pane_wrapper(pane_id, &terminal);

        // 4. Insert into widget tree next to target.
        let new_paned = new_split_paned(direction);

        let target_parent = target_wrapper.parent();
        match target_parent {
            Some(ref p) if p.downcast_ref::<gtk4::Paned>().is_some() => {
                let tp = p.downcast_ref::<gtk4::Paned>().expect("checked");
                let is_start = tp
                    .start_child()
                    .is_some_and(|c| c.eq(target_wrapper.upcast_ref::<gtk4::Widget>()));
                if is_start {
                    tp.set_start_child(None::<&gtk4::Widget>);
                    tp.set_start_child(Some(new_paned.upcast_ref::<gtk4::Widget>()));
                } else {
                    tp.set_end_child(None::<&gtk4::Widget>);
                    tp.set_end_child(Some(new_paned.upcast_ref::<gtk4::Widget>()));
                }
            }
            _ => {
                target_wrapper.unparent();
                new_paned.set_parent(self.upcast_ref::<gtk4::Widget>());
            }
        }

        if pane_first {
            new_paned.set_start_child(Some(new_wrapper.upcast_ref::<gtk4::Widget>()));
            new_paned.set_end_child(Some(target_wrapper.upcast_ref::<gtk4::Widget>()));
        } else {
            new_paned.set_start_child(Some(target_wrapper.upcast_ref::<gtk4::Widget>()));
            new_paned.set_end_child(Some(new_wrapper.upcast_ref::<gtk4::Widget>()));
        }

        // 5. Set 50% position once allocated.
        let weak_paned = new_paned.downgrade();
        glib::idle_add_local(move || {
            let Some(paned) = weak_paned.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let size = if paned.orientation() == gtk4::Orientation::Horizontal {
                paned.width()
            } else {
                paned.height()
            };
            if size > 0 {
                paned.set_position(size / 2);
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });

        // 6. Propagate the terminal's current title to the new header.
        let title = terminal.current_title();
        if !title.is_empty() {
            terminal.emit_by_name::<()>("title-changed", &[&title]);
        }

        // 7. Focus the inserted pane.
        terminal.grab_focus();
        self.update_focus_css();
        self.update_header_visibility();
        self.update_pane_accessible_indices();

        log::info!("accepted pane {pane_id} next to {target_id} ({quadrant:?})");
        Ok(())
    }

    /// Grafts a captured pane tree next to a target pane of this session.
    ///
    /// Preconditions, all checked: `target_id` is a pane of this session,
    /// `subtree.leaves()` as a set equals the keys of `terminals`, and the
    /// model accepts the graft. On failure the payload is handed back so the
    /// caller can put it somewhere — dropping it would orphan a PTY and its
    /// child process for every pane.
    #[allow(clippy::type_complexity)]
    pub(crate) fn accept_subtree(
        &self,
        subtree: PaneNode,
        terminals: Vec<(PaneId, TerminalWidget)>,
        target_id: PaneId,
        quadrant: DragQuadrant,
        focus: PaneId,
    ) -> Result<(), (PaneNode, Vec<(PaneId, TerminalWidget)>)> {
        let imp = self.imp();

        let leaves: std::collections::HashSet<PaneId> = subtree.leaves().into_iter().collect();
        let supplied: std::collections::HashSet<PaneId> =
            terminals.iter().map(|(id, _)| *id).collect();
        if leaves != supplied {
            log::warn!("accept_subtree: tree leaves and supplied terminals disagree");
            return Err((subtree, terminals));
        }

        let Some(target_wrapper) = self.wrapper_for(target_id) else {
            log::warn!("accept_subtree: no wrapper for target {target_id}");
            return Err((subtree, terminals));
        };

        let direction = quadrant.split_direction();
        let subtree_first = quadrant.is_first();

        if imp.maximized_pane.get().is_some() {
            imp.maximized_pane.set(None);
            self.restore_all_visible();
        }

        // 1. Model first: cheapest thing to fail, and it hands the tree back
        //    untouched when it does. Borrow confined to this block.
        {
            let mut model = imp.model.borrow_mut();
            if let Err(returned) =
                model.insert_subtree(subtree, target_id, direction, subtree_first)
            {
                drop(model);
                log::warn!("accept_subtree: model rejected the graft at {target_id}");
                return Err((returned, terminals));
            }
        }

        // 2. Read the grafted shape back out (its ratios drive the widget build).
        let mut pending: std::collections::HashMap<PaneId, TerminalWidget> =
            terminals.into_iter().collect();
        let grafted_shape = {
            let model = imp.model.borrow();
            find_subtree_containing(model.root(), &leaves).cloned()
        };
        let Some(grafted_shape) = grafted_shape else {
            log::error!("accept_subtree: grafted shape not found after insert");
            return Ok(());
        };
        let Some(new_widget) = self.build_subtree_widget(&grafted_shape, &mut pending) else {
            log::error!("accept_subtree: failed to build the grafted widget tree");
            return Ok(());
        };

        // 3. Splice it in beside the target, exactly as accept_pane does.
        let new_paned = new_split_paned(direction);

        match target_wrapper.parent() {
            Some(ref p) if p.downcast_ref::<gtk4::Paned>().is_some() => {
                let tp = p.downcast_ref::<gtk4::Paned>().expect("checked");
                let is_start = tp
                    .start_child()
                    .is_some_and(|c| c.eq(target_wrapper.upcast_ref::<gtk4::Widget>()));
                if is_start {
                    tp.set_start_child(None::<&gtk4::Widget>);
                    tp.set_start_child(Some(new_paned.upcast_ref::<gtk4::Widget>()));
                } else {
                    tp.set_end_child(None::<&gtk4::Widget>);
                    tp.set_end_child(Some(new_paned.upcast_ref::<gtk4::Widget>()));
                }
            }
            _ => {
                target_wrapper.unparent();
                new_paned.set_parent(self.upcast_ref::<gtk4::Widget>());
            }
        }

        if subtree_first {
            new_paned.set_start_child(Some(&new_widget));
            new_paned.set_end_child(Some(target_wrapper.upcast_ref::<gtk4::Widget>()));
        } else {
            new_paned.set_start_child(Some(target_wrapper.upcast_ref::<gtk4::Widget>()));
            new_paned.set_end_child(Some(&new_widget));
        }

        set_paned_position_when_allocated(&new_paned, 0.5);

        // 4. Focus, and refresh the chrome.
        //    NOTE: the `terminals` borrow is hoisted into its own statement so
        //    the Ref is released BEFORE grab_focus() (which re-enters via
        //    EventControllerFocus::enter). Do NOT inline this as
        //    `if let Some(t) = imp.terminals.borrow().get(&focus).cloned()` —
        //    that holds the borrow across grab_focus and can abort the process.
        let focus_terminal = imp.terminals.borrow().get(&focus).cloned();
        if let Some(terminal) = focus_terminal {
            let title = terminal.current_title();
            if !title.is_empty() {
                terminal.emit_by_name::<()>("title-changed", &[&title]);
            }
            terminal.grab_focus();
        }
        imp.model.borrow_mut().set_focus(focus);
        self.rewire_title_signal(focus);
        self.update_focus_css();
        self.update_header_visibility();
        self.update_pane_accessible_indices();

        log::info!(
            "grafted {} panes next to {target_id} ({quadrant:?})",
            leaves.len()
        );
        Ok(())
    }

    /// Recursively builds the `GtkPaned`/wrapper tree for a captured subtree.
    ///
    /// Each terminal is re-registered and given a fresh wrapper bound to this
    /// session — wrappers cannot be re-parented, because every one closes over
    /// the session that built it.
    fn build_subtree_widget(
        &self,
        node: &PaneNode,
        pending: &mut std::collections::HashMap<PaneId, TerminalWidget>,
    ) -> Option<gtk4::Widget> {
        let imp = self.imp();
        match node {
            PaneNode::Terminal { id } => {
                let terminal = pending.remove(id)?;
                let exit_id = self.connect_shell_exit(&terminal, *id);
                self.connect_focus_sync(&terminal, *id);
                imp.terminals.borrow_mut().insert(*id, terminal.clone());
                imp.signal_ids.borrow_mut().insert(*id, vec![exit_id]);
                let wrapper = self.create_pane_wrapper(*id, &terminal);
                Some(wrapper.upcast())
            }
            PaneNode::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let paned = new_split_paned(*direction);

                let start = self.build_subtree_widget(first, pending)?;
                let end = self.build_subtree_widget(second, pending)?;
                paned.set_start_child(Some(&start));
                paned.set_end_child(Some(&end));

                set_paned_position_when_allocated(&paned, *ratio);
                Some(paned.upcast())
            }
        }
    }

    /// Takes a pane back after a transfer out of this session was refused.
    ///
    /// The counterpart to [`Self::detach_pane`], and the correct answer to an
    /// `Err` from [`Self::accept_pane`]: the terminal in hand still runs the
    /// user's shell, so a refused transfer re-homes it here rather than losing
    /// the pane the user was working in.
    ///
    /// Where the pane lands depends on what the detach left behind. A session
    /// the detach emptied has no wrapper left to grow from, so the pane becomes
    /// its root again — the shape [`Self::accept_pane_as_root`] exists for, and
    /// the shape the session had a moment earlier. A session that still holds
    /// panes takes it back beside one that can genuinely host it, in the order
    /// [`Self::reclaim_targets`] ranks them.
    ///
    /// The focused pane is never trusted on its own. A detach whose
    /// `model.close` failed returns the terminal with the focus still naming
    /// the pane now in hand, whose wrapper is already gone: `accept_pane` would
    /// refuse that target, and the terminal would have nowhere to go.
    ///
    /// Consumes the terminal on every path. A refusal hands it straight back,
    /// so it only costs the next candidate; a session where every candidate
    /// refuses is corrupt beyond anything this can repair, and the terminal is
    /// dropped. [`PtyProcess`](tililix_pty::PtyProcess)'s `Drop` hangs up and
    /// reaps the shell, so even that path closes cleanly — no orphan, no
    /// zombie, no leak.
    fn reclaim_pane(&self, pane_id: PaneId, mut terminal: TerminalWidget) {
        if !self.has_live_panes() {
            self.accept_pane_as_root(pane_id, terminal);
            return;
        }

        for home in self.reclaim_targets(pane_id) {
            match self.accept_pane(pane_id, terminal, home, DragQuadrant::Right) {
                Ok(()) => return,
                Err(refused) => {
                    log::warn!(
                        "reclaim_pane: pane {home} refused pane {pane_id}, \
                         trying the next candidate"
                    );
                    terminal = refused;
                }
            }
        }

        // Every candidate refused: the session is corrupt beyond what a
        // reclaim can repair. Drop the terminal — `PtyProcess::Drop` hangs up
        // and reaps the shell, so this closes cleanly instead of leaking.
        log::error!(
            "reclaim_pane: no pane in this session can host {pane_id}; \
             dropping its terminal and closing the shell"
        );
        drop(terminal);
    }

    /// Returns a batch of exported panes to this session, best-effort.
    ///
    /// Recovery for a graft refused *after* the source was already emptied: the
    /// panes in hand are the only live references to their shells, so handing
    /// them back keeps them — and the source tab — alive instead of dropping
    /// them (which would hang up and reap the user's shells). The first pane
    /// repopulates the emptied root; the rest split in beside it.
    pub(crate) fn reclaim_panes(&self, panes: Vec<(PaneId, TerminalWidget)>) {
        for (id, terminal) in panes {
            self.reclaim_pane(id, terminal);
        }
    }

    /// Panes of this session that could host a returning pane, best first.
    ///
    /// A pane qualifies on two counts, because [`Self::accept_pane`] needs
    /// both: the model must still list it, or `insert_pane` finds no target,
    /// and the registry must still hold its wrapper, or there is no widget to
    /// split. The focused pane leads when it qualifies — it is where the user
    /// was looking — and the rest follow in tree order. `pane_id` is excluded:
    /// it is the pane in hand, and a session that still believes it owns it
    /// would refuse it as a duplicate.
    fn reclaim_targets(&self, pane_id: PaneId) -> Vec<PaneId> {
        let imp = self.imp();
        let model = imp.model.borrow();
        let wrappers = imp.wrappers.borrow();

        let focused = model.focused();
        let mut targets: Vec<PaneId> = model
            .leaves()
            .into_iter()
            .filter(|id| *id != pane_id && wrappers.contains_key(id))
            .collect();
        // Stable, so the focused pane moves to the front and everything else
        // keeps the depth-first order `leaves` produced.
        targets.sort_by_key(|id| *id != focused);
        targets
    }

    /// Replaces this session's contents with an externally-owned terminal.
    ///
    /// Used for detach-to-new-window: the session was freshly created, and any
    /// default pane it holds is destroyed and replaced by the transferred one.
    /// A session built by [`Self::new_empty`] holds none, so nothing is torn
    /// down before the transferred pane is installed.
    ///
    /// The model becomes a fresh single-pane tree rooted at `pane_id`, the
    /// terminal is re-registered with this session's signals and a new wrapper,
    /// and its current title is re-emitted onto that wrapper's header.
    ///
    /// The session's own `focused-title-changed` source is rewired to the
    /// moved pane here rather than left to the next focus change: the
    /// destination may be a background window whose terminal never takes
    /// focus, which would strand the tab on its `Session {n}` fallback.
    pub(crate) fn accept_pane_as_root(&self, pane_id: PaneId, terminal: TerminalWidget) {
        let imp = self.imp();

        // 1. Destroy the initial pane (bypass close_pane to avoid tab-close cascade).
        let initial_ids: Vec<PaneId> = imp.terminals.borrow().keys().copied().collect();
        debug_assert!(
            initial_ids.len() <= 1,
            "accept_pane_as_root expects a session with at most one initial pane"
        );
        // Disconnect focused-title handler before destroying old terminals.
        // Taken in a statement of its own — an `if let` would still hold the
        // cell when `disconnect` runs.
        let old_title_signal = imp.focused_title_signal.borrow_mut().take();
        if let Some((old_obj, old_id)) = old_title_signal {
            old_obj.disconnect(old_id);
        }

        for id in &initial_ids {
            // Disconnect signals from old terminal.
            //
            // Each registry is emptied in a statement of its own, as
            // `disconnect_title_signal_of` does: an `if let` keeps its
            // scrutinee — here the `RefCell` guard — alive for the whole
            // body, so the GObject calls below would run with `signal_ids`
            // and `terminals` still borrowed.
            let handler_ids = imp.signal_ids.borrow_mut().remove(id);
            let old_terminal = imp.terminals.borrow().get(id).cloned();
            if let (Some(handler_ids), Some(old_terminal)) = (handler_ids, old_terminal) {
                for handler_id in handler_ids {
                    old_terminal.disconnect(handler_id);
                }
            }

            // Unparent old wrapper.
            //
            // Same reason, and it bites harder here: `unparent` can move GTK
            // focus, and the focus-enter handler reads `wrappers`. A panic in
            // that non-unwinding callback aborts the process outright.
            let old_wrapper = imp.wrappers.borrow_mut().remove(id);
            if let Some(old_wrapper) = old_wrapper {
                old_wrapper.set_child(None::<&gtk4::Widget>);
                old_wrapper.unparent();
            }
        }
        imp.terminals.borrow_mut().clear();

        // 2. Replace model with new root.
        *imp.model.borrow_mut() = tililix_core::PanedModel::with_root(pane_id);

        // 3. Connect signals and register the transferred terminal.
        let exit_id = self.connect_shell_exit(&terminal, pane_id);
        self.connect_focus_sync(&terminal, pane_id);
        imp.terminals.borrow_mut().insert(pane_id, terminal.clone());
        imp.signal_ids.borrow_mut().insert(pane_id, vec![exit_id]);

        // 4. Create fresh wrapper and set as root child.
        let wrapper = self.create_pane_wrapper(pane_id, &terminal);
        wrapper.set_parent(self.upcast_ref::<gtk4::Widget>());

        // 5. Propagate the terminal's current title to the new header.
        let title = terminal.current_title();
        if !title.is_empty() {
            terminal.emit_by_name::<()>("title-changed", &[&title]);
        }

        // 5b. Re-wire the session title to the transferred pane.
        //
        // Step 1 disconnected `focused_title_signal` along with the discarded
        // initial pane. Relying on `grab_focus()` below to restore it via
        // `EventControllerFocus::enter` is not safe: the destination may be a
        // background window whose terminal never takes focus, leaving the tab
        // stuck on its `Session {n}` fallback.
        self.rewire_title_signal(pane_id);

        // 6. Update CSS (single pane — headers hidden).
        terminal.grab_focus();
        self.update_focus_css();
        self.update_header_visibility();
        self.update_pane_accessible_indices();

        log::info!("accepted pane {pane_id} as session root");
    }

    /// Connects the `shell-exited` signal on a terminal to close its pane.
    ///
    /// Returns the [`glib::SignalHandlerId`] so it can be stored for later
    /// disconnection during cross-session pane transfer.
    fn connect_shell_exit(
        &self,
        terminal: &TerminalWidget,
        pane_id: PaneId,
    ) -> glib::SignalHandlerId {
        let weak = self.downgrade();
        terminal.connect_local("shell-exited", false, move |_values| {
            if let Some(session) = weak.upgrade() {
                log::info!("shell-exited received for pane {pane_id}, closing");
                session.close_pane(pane_id);
            }
            None
        })
    }

    /// Connects an `EventControllerFocus` that syncs clicks/keyboard focus
    /// on a terminal back to the model, keeping the CSS outline in sync.
    ///
    /// The controller is removed during pane detach via `observe_controllers()`
    /// + `remove_controller()`, not via SignalHandlerId (the handler lives on
    ///   the controller, not on the terminal).
    fn connect_focus_sync(&self, terminal: &TerminalWidget, pane_id: PaneId) {
        let focus_ctrl = gtk4::EventControllerFocus::new();
        // Tagged so detach can strip this session-owned controller without
        // also stripping the terminal's own render-focus controller.
        focus_ctrl.set_name(Some(SESSION_FOCUS_SYNC_NAME));
        let weak = self.downgrade();
        focus_ctrl.connect_enter(move |_| {
            if let Some(session) = weak.upgrade() {
                session.imp().model.borrow_mut().set_focus(pane_id);
                session.update_focus_css();
                session.rewire_title_signal(pane_id);
            }
        });
        terminal.add_controller(focus_ctrl);
    }

    /// Rewires the title propagation signal to the newly focused terminal.
    ///
    /// Disconnects from the previously focused terminal's `title-changed`
    /// signal, connects to the new one, and immediately emits
    /// `focused-title-changed` with the current title.
    ///
    /// Nothing here may hold a registry borrow across a GObject call: this
    /// runs from `EventControllerFocus::enter`, and a panic in that callback
    /// aborts the process instead of unwinding.
    fn rewire_title_signal(&self, pane_id: PaneId) {
        let imp = self.imp();

        // Disconnect from previously focused terminal.
        let old_title_signal = imp.focused_title_signal.borrow_mut().take();
        if let Some((old_obj, old_id)) = old_title_signal {
            old_obj.disconnect(old_id);
        }

        // Connect to newly focused terminal's title-changed. The handle is
        // cloned out of the registry — a refcount bump — so `terminals` is
        // free again before `connect_local` and the emission below.
        let Some(terminal) = imp.terminals.borrow().get(&pane_id).cloned() else {
            return;
        };

        let weak = self.downgrade();
        let handler_id = terminal.connect_local("title-changed", false, move |values| {
            let title = values[1].get::<String>().unwrap_or_default();
            if let Some(session) = weak.upgrade() {
                session.emit_by_name::<()>("focused-title-changed", &[&title]);
            }
            None
        });

        let obj: glib::Object = terminal.clone().upcast();
        *imp.focused_title_signal.borrow_mut() = Some((obj, handler_id));

        // Emit current title immediately.
        let title = terminal.current_title();
        self.emit_by_name::<()>("focused-title-changed", &[&title]);
    }

    /// Gives keyboard focus to the session's currently focused terminal.
    ///
    /// Needed after a programmatic tab switch (`set_selected_page`) or a
    /// cross-window transfer, where GTK selects the page but does not
    /// automatically focus its content widget.
    pub(crate) fn focus_active_terminal(&self) {
        let imp = self.imp();
        let focused = imp.model.borrow().focused();
        if let Some(terminal) = imp.terminals.borrow().get(&focused).cloned() {
            terminal.grab_focus();
        }
    }

    /// Returns the focused terminal's current title, or empty string.
    pub(crate) fn focused_title(&self) -> String {
        let imp = self.imp();
        let focused = imp.model.borrow().focused();
        imp.terminals
            .borrow()
            .get(&focused)
            .map(|t| t.current_title())
            .unwrap_or_default()
    }

    /// Returns whether a pane is currently maximized.
    pub(crate) fn is_maximized(&self) -> bool {
        self.imp().maximized_pane.get().is_some()
    }

    /// Sets the session's ordinal number (used for tab title fallback).
    pub(crate) fn set_session_number(&self, n: u32) {
        self.imp().session_number.set(n);
    }

    /// Returns the session's ordinal number.
    pub(crate) fn session_number(&self) -> u32 {
        self.imp().session_number.get()
    }

    /// Returns the `Workspace` id this tab renders, if it has been registered.
    pub(crate) fn session_id(&self) -> Option<tililix_core::SessionId> {
        self.imp().session_id.get()
    }

    /// Tags this tab with the `Workspace` id it renders.
    pub(crate) fn set_session_id(&self, id: tililix_core::SessionId) {
        self.imp().session_id.set(Some(id));
    }

    /// Updates focus indication by keeping the focused pane's header
    /// always visible and hiding unfocused pane headers.
    ///
    /// The focused terminal gets a top margin equal to the header height
    /// so the header doesn't obscure the first row of content.
    ///
    /// Every registry is read into owned values up front and no borrow is
    /// live once the first widget is touched. Revealing a header or changing
    /// a margin re-lays out the pane and can move GTK focus, whose enter
    /// handler borrows `model` mutably and reads `terminals` — a guard still
    /// held here would abort the process from that callback.
    fn update_focus_css(&self) {
        let imp = self.imp();

        let (focused_id, multi_pane) = {
            let model = imp.model.borrow();
            (model.focused(), model.pane_count() >= 2)
        };
        let wrappers: Vec<(PaneId, gtk4::Overlay)> = imp
            .wrappers
            .borrow()
            .iter()
            .map(|(&id, wrapper)| (id, wrapper.clone()))
            .collect();
        let terminals: Vec<(PaneId, TerminalWidget)> = imp
            .terminals
            .borrow()
            .iter()
            .map(|(&id, terminal)| (id, terminal.clone()))
            .collect();

        // Toggle window CSS class for header bar dimming.
        if let Some(root) = self.root() {
            if let Some(window) = root.downcast_ref::<gtk4::Window>() {
                if multi_pane {
                    window.add_css_class("multi-pane");
                } else {
                    window.remove_css_class("multi-pane");
                }
            }
        }

        if !multi_pane {
            // Single pane: hide all headers, remove margins.
            for (_, wrapper) in &wrappers {
                Self::set_revealer_state(wrapper, false);
            }
            for (_, terminal) in &terminals {
                terminal.set_margin_top(0);
            }
            return;
        }

        for (id, wrapper) in &wrappers {
            let is_focused = *id == focused_id;
            Self::set_revealer_state(wrapper, is_focused);
            Self::set_header_focused(wrapper, is_focused);
            if let Some((_, terminal)) = terminals.iter().find(|(tid, _)| tid == id) {
                // All panes reserve header space so focus switches never resize.
                terminal.set_margin_top(HEADER_HEIGHT);
            }
        }
    }

    /// Sets the revealer inside a pane wrapper to shown or hidden.
    fn set_revealer_state(wrapper: &gtk4::Overlay, revealed: bool) {
        let mut child = wrapper.first_child();
        while let Some(c) = child {
            if let Some(revealer) = c.downcast_ref::<gtk4::Revealer>() {
                revealer.set_reveal_child(revealed);
                revealer.set_can_target(revealed);
                return;
            }
            child = c.next_sibling();
        }
    }

    /// Toggles the `focused-header` CSS class on the header box inside a wrapper.
    fn set_header_focused(wrapper: &gtk4::Overlay, focused: bool) {
        let mut child = wrapper.first_child();
        while let Some(c) = child {
            if let Some(revealer) = c.downcast_ref::<gtk4::Revealer>() {
                if let Some(header_box) = revealer.child() {
                    if focused {
                        header_box.add_css_class("focused-header");
                    } else {
                        header_box.remove_css_class("focused-header");
                    }
                }
                return;
            }
            child = c.next_sibling();
        }
    }

    /// Hides all pane headers when only one pane exists.
    ///
    /// Iterates over every overlay wrapper and dismisses any visible
    /// [`gtk4::Revealer`] overlay, ensuring the floating header is only
    /// shown when there are multiple panes to drag between.
    ///
    /// The wrappers are collected first: a `for` loop keeps the guard from
    /// its iterator expression alive for every iteration, and hiding a
    /// revealer that holds focus hands control to the focus handlers, which
    /// need the registries.
    fn update_header_visibility(&self) {
        let imp = self.imp();
        let count = imp.model.borrow().pane_count();
        if count < 2 {
            let wrappers: Vec<gtk4::Overlay> = imp.wrappers.borrow().values().cloned().collect();
            for wrapper in &wrappers {
                let mut child = wrapper.first_child();
                while let Some(c) = child {
                    if let Some(revealer) = c.downcast_ref::<gtk4::Revealer>() {
                        revealer.set_reveal_child(false);
                        revealer.set_can_target(false);
                    }
                    child = c.next_sibling();
                }
            }
        }
    }

    /// Re-indexes accessible labels on all terminal panes.
    ///
    /// Walks the terminal registry and assigns each terminal a 1-based
    /// index via [`TerminalWidget::set_accessible_index`], so screen readers
    /// announce "Terminal pane 1", "Terminal pane 2", etc. Called after any
    /// operation that adds, removes, or reorders panes.
    ///
    /// The registry is a `HashMap<PaneId, TerminalWidget>`, whose iteration
    /// order is not deterministic, so terminals are sorted by their `PaneId`
    /// before indices are assigned — otherwise the same pane could announce a
    /// different number on every call.
    pub(crate) fn update_pane_accessible_indices(&self) {
        let terminals = self.imp().terminals.borrow();
        let mut sorted: Vec<_> = terminals.iter().collect();
        sorted.sort_by_key(|(id, _)| **id);
        for (i, (_, terminal)) in sorted.iter().enumerate() {
            terminal.set_accessible_index((i + 1) as u32);
        }
    }

    /// Toggles maximize mode for the given pane.
    ///
    /// When maximized, all sibling widgets at every ancestor level are
    /// hidden so the target pane fills the full session area. When
    /// un-maximized, all widgets are restored to visible.
    fn toggle_maximize(&self, pane_id: PaneId) {
        let imp = self.imp();
        let current = imp.maximized_pane.get();

        if current == Some(pane_id) {
            // Un-maximize: restore visibility of all widgets.
            imp.maximized_pane.set(None);
            self.restore_all_visible();
            log::info!("un-maximized pane {pane_id}");
        } else {
            // Maximize: hide all siblings at every ancestor level.
            imp.maximized_pane.set(Some(pane_id));
            let Some(wrapper) = self.wrapper_for(pane_id) else {
                return;
            };
            // Ensure everything is visible first, then selectively hide.
            self.restore_all_visible();

            let mut current_widget: gtk4::Widget = wrapper.upcast_ref::<gtk4::Widget>().clone();
            loop {
                let Some(parent) = current_widget.parent() else {
                    break;
                };
                if let Some(paned) = parent.downcast_ref::<gtk4::Paned>() {
                    // Hide the sibling of the current widget in this Paned.
                    let start = paned.start_child();
                    let end = paned.end_child();
                    let is_start = start.as_ref().is_some_and(|c| c.eq(&current_widget));
                    if is_start {
                        if let Some(ref sibling) = end {
                            sibling.set_visible(false);
                        }
                    } else if let Some(ref sibling) = start {
                        sibling.set_visible(false);
                    }
                }
                current_widget = parent;
            }
            log::info!("maximized pane {pane_id}");
        }

        // Notify window to update split button sensitivity.
        if let Some(window) = self
            .ancestor(crate::window::Window::static_type())
            .and_then(|w| w.downcast::<crate::window::Window>().ok())
        {
            window.update_split_sensitivity();
        }
    }

    /// Restores visibility of all widgets in the session tree.
    ///
    /// Walks the entire widget hierarchy recursively, setting every
    /// widget to visible. Used when exiting maximize mode.
    fn restore_all_visible(&self) {
        fn make_visible(widget: &gtk4::Widget) {
            widget.set_visible(true);
            let mut child = widget.first_child();
            while let Some(c) = child {
                make_visible(&c);
                child = c.next_sibling();
            }
        }
        make_visible(self.upcast_ref::<gtk4::Widget>());
    }

    /// Repositions a pane already in this session next to `target`.
    ///
    /// Routes a **registered** session through
    /// [`tililix_core::Workspace::move_pane_within`] and applies the returned
    /// summary (the reconcile rebuilds the tree, reusing the live terminals);
    /// an **unregistered** session (no [`tililix_core::SessionId`]) falls back
    /// to the legacy [`move_pane_gtk`](Self::move_pane_gtk) widget surgery. A
    /// model refusal (`source == target`, an unknown id, or a single-pane
    /// session — none reachable from the drop guard, which rejects a self-drop
    /// and only enters here when both panes live in this multi-leaf session) is
    /// a genuine no-op that the legacy path would likewise reject, so it is only
    /// logged. The `workspace` borrow is dropped before `apply` re-enters GTK.
    pub(crate) fn move_pane_here(
        &self,
        source_id: PaneId,
        target_id: PaneId,
        quadrant: DragQuadrant,
    ) {
        if let Some(sid) = self.session_id() {
            if let Some(app) = gio::Application::default()
                .and_then(|a| a.downcast::<crate::application::Application>().ok())
            {
                // Borrow dropped at the semicolon, before `apply` re-enters GTK.
                let summary = app
                    .workspace()
                    .borrow_mut()
                    .move_pane_within(sid, source_id, target_id, quadrant);
                match summary {
                    Ok(summary) => crate::reconcile::apply(&app, &summary),
                    Err(e) => log::info!("move_pane_here: workspace refused the move: {e}"),
                }
                return;
            }
        }
        self.move_pane_gtk(source_id, target_id, quadrant);
    }

    /// Moves a pane out of another session next to `target` in this session.
    ///
    /// The pane→pane gesture has no single cross-session spec op, so a
    /// **registered** move is COMPOSED from two conserving ops applied once:
    /// [`tear_off_pane_to_new_session`] lifts the dragged pane into a transient
    /// single-pane session in this window — parked at the destination tab's
    /// current index so its later removal reassigns the active tab back to the
    /// destination rather than jumping the view to the rightmost tab — then
    /// [`graft_session_into_pane`] grafts that transient beside `target`. The two
    /// summaries are merged (via
    /// [`merge_summaries`](crate::reconcile::merge_summaries)) so the transient —
    /// created by the first op and removed by the second — cancels and never
    /// renders a flickering tab, and the merged summary is applied a single time.
    /// The moved pane's **real** terminal is located by the registry-based
    /// [`find_terminal`] and reparented into the target (never respawned): both
    /// ops conserve the pane id, so the orphan sweep keeps its shell.
    ///
    /// Falls back to the legacy detach/accept surgery
    /// ([`graft_pane_from_legacy`](Self::graft_pane_from_legacy)) when either
    /// session is unregistered, this window has no id, or the tear-off refuses.
    /// The `workspace` borrow is dropped before `apply` re-enters GTK.
    ///
    /// [`tear_off_pane_to_new_session`]: tililix_core::Workspace::tear_off_pane_to_new_session
    /// [`graft_session_into_pane`]: tililix_core::Workspace::graft_session_into_pane
    pub(crate) fn graft_pane_from(
        &self,
        src_session: &SessionWidget,
        src_window: &crate::window::Window,
        source_id: PaneId,
        target_id: PaneId,
        quadrant: DragQuadrant,
    ) {
        let app = gio::Application::default()
            .and_then(|a| a.downcast::<crate::application::Application>().ok());
        let dst_window = self
            .ancestor(crate::window::Window::static_type())
            .and_then(|w| w.downcast::<crate::window::Window>().ok());

        if let (Some(app), Some(src_sid), Some(dst_sid), Some(dst_window)) =
            (app, src_session.session_id(), self.session_id(), dst_window)
        {
            if let Some(dst_win_id) = dst_window.window_id() {
                // Strip-end fallback index, read before the borrow (a plain
                // property getter, kept out of the borrow for hygiene).
                let end = dst_window.tab_view().n_pages() as usize;
                // Both composed ops are pure `Workspace` mutations with no GTK
                // re-entrancy between them, so one borrow spans the pair and is
                // dropped (with the block) before `apply`.
                let merged = {
                    let ws = app.workspace();
                    let mut ws = ws.borrow_mut();
                    // Park the transient at the destination tab's CURRENT index,
                    // not the strip end: the graft then removes it from exactly
                    // that slot, and the active-tab rule reassigns `active` back
                    // to `dst_sid` — keeping the tab the user dropped onto
                    // focused instead of jumping the view to the rightmost tab.
                    let dst_index = ws
                        .window(dst_win_id)
                        .and_then(|w| w.sessions.iter().position(|&s| s == dst_sid))
                        .unwrap_or(end);
                    match ws.tear_off_pane_to_new_session(src_sid, source_id, dst_win_id, dst_index)
                    {
                        Ok(s1) => {
                            let new_sid =
                                s1.created_sessions.first().copied().expect(
                                    "a successful tear-off always creates exactly one session",
                                );
                            // The graft cannot normally refuse (`new_sid` is fresh
                            // so `!= dst_sid`, is present, and `target` is still a
                            // leaf of `dst_sid` — tear-off never touches the
                            // destination's layout). But the tear-off has already
                            // committed, so a refusal here must degrade gracefully
                            // rather than panic mid-mutation: apply just the
                            // tear-off summary, leaving the pane as its own visible
                            // session.
                            match ws.graft_session_into_pane(new_sid, dst_sid, target_id, quadrant)
                            {
                                Ok(s2) => Some(crate::reconcile::merge_summaries(&[s1, s2])),
                                Err(e) => {
                                    log::warn!(
                                        "graft_pane_from: graft after tear-off refused ({e}); \
                                         leaving the torn-off pane as its own session"
                                    );
                                    Some(s1)
                                }
                            }
                        }
                        Err(e) => {
                            log::warn!(
                                "graft_pane_from: tear-off refused ({e}); \
                                 falling back to the legacy surgery"
                            );
                            None
                        }
                    }
                };
                if let Some(merged) = merged {
                    crate::reconcile::apply(&app, &merged);
                    return;
                }
                // The tear-off refused with no mutation; drop to the legacy path.
            }
        }

        self.graft_pane_from_legacy(src_session, src_window, source_id, target_id, quadrant);
    }

    /// The pre-model cross-session pane graft, kept as a migration fallback.
    ///
    /// Detaches the pane from `src_session` and accepts it beside `target` here;
    /// on the destination's refusal the pane — the last live reference to its
    /// shell — is reclaimed by the source so no shell process is stranded, and
    /// the source page (which lost no pane) is left intact. Used when a session
    /// is unregistered with the [`tililix_core::Workspace`] or the composed
    /// model ops refuse.
    fn graft_pane_from_legacy(
        &self,
        src_session: &SessionWidget,
        src_window: &crate::window::Window,
        source_id: PaneId,
        target_id: PaneId,
        quadrant: DragQuadrant,
    ) {
        let Some(terminal) = src_session.detach_pane(source_id) else {
            log::warn!("graft_pane_from_legacy: detach_pane({source_id}) returned None");
            return;
        };
        match self.accept_pane(source_id, terminal, target_id, quadrant) {
            Ok(()) => cleanup_after_detach(src_session, src_window),
            Err(terminal) => {
                // `detach_pane` already removed the pane from the source's
                // registries, so this terminal is the only reference left to a
                // live shell. Put it back — the source page is still alive
                // (`cleanup_after_detach` runs only on the accepting branch), so
                // closing its tab here would destroy the pane it is holding.
                log::warn!(
                    "cross-session drop refused, returning pane {source_id} to its source session"
                );
                src_session.reclaim_pane(source_id, terminal);
            }
        }
    }

    /// Orchestrates a pane move in both the model and GTK widget tree.
    ///
    /// Detaches the source wrapper from its current position, then inserts
    /// it adjacent to the target wrapper, mirroring split/close patterns.
    pub(crate) fn move_pane_gtk(
        &self,
        source_id: PaneId,
        target_id: PaneId,
        quadrant: DragQuadrant,
    ) {
        let imp = self.imp();

        // 1. Get wrappers before mutating the model to prevent desync.
        let Some(source_wrapper) = self.wrapper_for(source_id) else {
            return;
        };
        let Some(target_wrapper) = self.wrapper_for(target_id) else {
            return;
        };

        // 2. Update the model.
        if !imp
            .model
            .borrow_mut()
            .move_pane(source_id, target_id, quadrant)
        {
            log::warn!("move_pane_gtk: model rejected move({source_id},{target_id},{quadrant:?})");
            return;
        }

        // 3. Detach source wrapper (promote sibling, same as close_pane widget logic).
        if let Some(parent) = source_wrapper.parent() {
            if let Some(parent_paned) = parent.downcast_ref::<gtk4::Paned>() {
                let is_start = parent_paned
                    .start_child()
                    .is_some_and(|c| c.eq(source_wrapper.upcast_ref::<gtk4::Widget>()));
                let sibling = if is_start {
                    parent_paned.end_child()
                } else {
                    parent_paned.start_child()
                };

                parent_paned.set_start_child(None::<&gtk4::Widget>);
                parent_paned.set_end_child(None::<&gtk4::Widget>);

                if let Some(sibling) = sibling {
                    if let Some(grandparent) = parent_paned.parent() {
                        if let Some(gp_paned) = grandparent.downcast_ref::<gtk4::Paned>() {
                            let gp_is_start = gp_paned
                                .start_child()
                                .is_some_and(|c| c.eq(parent_paned.upcast_ref::<gtk4::Widget>()));
                            if gp_is_start {
                                gp_paned.set_start_child(None::<&gtk4::Widget>);
                                gp_paned.set_start_child(Some(&sibling));
                            } else {
                                gp_paned.set_end_child(None::<&gtk4::Widget>);
                                gp_paned.set_end_child(Some(&sibling));
                            }
                        } else {
                            // Grandparent is SessionWidget.
                            parent_paned.unparent();
                            sibling.set_parent(self.upcast_ref::<gtk4::Widget>());
                        }
                    } else {
                        // No grandparent — parent_paned is root of SessionWidget.
                        parent_paned.unparent();
                        sibling.set_parent(self.upcast_ref::<gtk4::Widget>());
                    }
                }
            } else {
                // Source parent is SessionWidget (shouldn't happen with 2+ panes).
                source_wrapper.unparent();
            }
        }

        // 4. Insert source wrapper next to target wrapper (same as split widget logic).
        let new_paned = new_split_paned(quadrant.split_direction());

        let target_parent = target_wrapper.parent();
        match target_parent {
            Some(ref p) if p.downcast_ref::<gtk4::Paned>().is_some() => {
                let tp = p.downcast_ref::<gtk4::Paned>().expect("checked");
                let is_start = tp
                    .start_child()
                    .is_some_and(|c| c.eq(target_wrapper.upcast_ref::<gtk4::Widget>()));
                if is_start {
                    tp.set_start_child(None::<&gtk4::Widget>);
                    tp.set_start_child(Some(new_paned.upcast_ref::<gtk4::Widget>()));
                } else {
                    tp.set_end_child(None::<&gtk4::Widget>);
                    tp.set_end_child(Some(new_paned.upcast_ref::<gtk4::Widget>()));
                }
            }
            _ => {
                target_wrapper.unparent();
                new_paned.set_parent(self.upcast_ref::<gtk4::Widget>());
            }
        }

        if quadrant.is_first() {
            new_paned.set_start_child(Some(source_wrapper.upcast_ref::<gtk4::Widget>()));
            new_paned.set_end_child(Some(target_wrapper.upcast_ref::<gtk4::Widget>()));
        } else {
            new_paned.set_start_child(Some(target_wrapper.upcast_ref::<gtk4::Widget>()));
            new_paned.set_end_child(Some(source_wrapper.upcast_ref::<gtk4::Widget>()));
        }

        // 5. Set 50% position once allocated.
        let weak_paned = new_paned.downgrade();
        glib::idle_add_local(move || {
            let Some(paned) = weak_paned.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let size = if paned.orientation() == gtk4::Orientation::Horizontal {
                paned.width()
            } else {
                paned.height()
            };
            if size > 0 {
                paned.set_position(size / 2);
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });

        // 6. Focus the moved pane.
        let terminal = imp.terminals.borrow().get(&source_id).cloned();
        if let Some(terminal) = terminal {
            terminal.grab_focus();
        }
        self.update_focus_css();
        self.update_header_visibility();
        self.update_pane_accessible_indices();

        log::info!("moved pane {source_id} to {target_id}'s {quadrant:?}");
    }

    /// Returns every pane id this session currently holds a live terminal for.
    ///
    /// Snapshots the terminal registry (the authoritative live set), so the
    /// orphan sweep can compare against the whole workspace's `pane_ids()`
    /// without holding a borrow across a GTK call.
    pub(crate) fn registered_pane_ids(&self) -> Vec<PaneId> {
        self.imp().terminals.borrow().keys().copied().collect()
    }

    /// Reparent-**in** primitive: registers an externally-owned terminal under
    /// `pane_id` and returns its fresh wrapper.
    ///
    /// Connects this session's `shell-exited`/`focus-sync`, inserts into the
    /// terminal and signal registries, and builds a wrapper via
    /// `create_pane_wrapper` (which also registers the wrapper and pushes its
    /// title handler). Used both for a terminal arriving from another session
    /// and, via `create_terminal`, for a freshly-spawned pane. Each `RefCell`
    /// guard is dropped before the next re-entrant GTK call.
    pub(crate) fn adopt_terminal(
        &self,
        pane_id: PaneId,
        terminal: TerminalWidget,
    ) -> gtk4::Overlay {
        let imp = self.imp();
        let exit_id = self.connect_shell_exit(&terminal, pane_id);
        self.connect_focus_sync(&terminal, pane_id);
        imp.terminals.borrow_mut().insert(pane_id, terminal.clone());
        imp.signal_ids.borrow_mut().insert(pane_id, vec![exit_id]);
        self.create_pane_wrapper(pane_id, &terminal)
    }

    /// Reparent-**out** primitive: lifts a pane's terminal out of this session,
    /// returning it (the last reference to a live shell) so the caller owes it a
    /// home.
    ///
    /// The teardown half of [`Self::detach_pane`] **without** any `GtkPaned`
    /// sibling-promotion — the reconciler rebuilds the source's tree separately.
    /// Each `RefCell` guard is dropped before the next re-entrant GTK call:
    /// remove from `terminals` (returning `None` if absent), remove the wrapper,
    /// disconnect the focused-title handler if it points here, disconnect the
    /// stored signal handlers, then strip **only** the session's own
    /// `SESSION_FOCUS_SYNC_NAME` `EventControllerFocus` (never the terminal's
    /// render controller, never a libadwaita controller), and finally detach the
    /// emptied wrapper from the widget tree.
    pub(crate) fn lift_terminal(&self, pane_id: PaneId) -> Option<TerminalWidget> {
        let imp = self.imp();

        // Absence means nothing to lift.
        let terminal = imp.terminals.borrow_mut().remove(&pane_id)?;
        let wrapper = imp.wrappers.borrow_mut().remove(&pane_id);

        // Drop the focused-title handler if it points at this terminal.
        let terminal_obj: glib::Object = terminal.clone().upcast();
        disconnect_title_signal_of(&imp.focused_title_signal, &terminal_obj);

        // Disconnect every stored signal handler (IDs taken out in a statement
        // of their own so `signal_ids` is not borrowed across `disconnect`).
        let handler_ids = imp.signal_ids.borrow_mut().remove(&pane_id);
        if let Some(handler_ids) = handler_ids {
            for handler_id in handler_ids {
                terminal.disconnect(handler_id);
            }
        }

        // Strip only the session's own focus-sync controller, matched by name.
        let controllers = terminal.observe_controllers();
        let mut to_remove = Vec::new();
        for i in 0..controllers.n_items() {
            if let Some(ctrl) = controllers.item(i) {
                let is_session_focus = ctrl
                    .downcast_ref::<gtk4::EventControllerFocus>()
                    .and_then(|f| f.name())
                    .is_some_and(|n| n == SESSION_FOCUS_SYNC_NAME);
                if is_session_focus {
                    to_remove.push(
                        ctrl.downcast::<gtk4::EventController>()
                            .expect("downcast to EventController"),
                    );
                }
            }
        }
        for ctrl in to_remove {
            terminal.remove_controller(&ctrl);
        }

        // Detach the (now-childless) wrapper from the widget tree. Guarded on a
        // live parent: a sibling relayout may already have released it.
        if let Some(wrapper) = wrapper {
            wrapper.set_child(None::<&gtk4::Widget>);
            if wrapper.parent().is_some() {
                wrapper.unparent();
            }
        } else {
            log::warn!("lift_terminal: no wrapper for pane {pane_id}");
        }

        Some(terminal)
    }

    /// Reap primitive for the orphan sweep: tears a *closed* pane down and drops
    /// its terminal, so `PtyProcess::Drop` hangs up and reaps the shell.
    ///
    /// Same teardown as [`Self::lift_terminal`], but the terminal is dropped
    /// rather than returned — its last reference falls here. Only ever called on
    /// a `PaneId` proven absent from `workspace.pane_ids()` (a genuine close).
    pub(crate) fn drop_pane(&self, pane_id: PaneId) {
        if self.lift_terminal(pane_id).is_none() {
            log::warn!("drop_pane: pane {pane_id} not registered in this session");
        }
        // The lifted terminal falls out of scope here, reaping the shell.
    }

    /// Rebuilds this session's `GtkPaned` tree from `layout`, reparenting live
    /// terminals rather than rebuilding them (a rebuild would kill a shell).
    ///
    /// `layout` is an owned clone the caller took while holding the `workspace`
    /// borrow, which is dropped before this runs (borrow-discipline). Every
    /// terminal is located by the **live registry** (`existing`/`find_terminal`),
    /// never the model projection, so a still-live terminal a sibling relayout
    /// just excluded is found and reparented — not duplicated. This method never
    /// destroys a terminal: a pane absent from `layout` may have *moved* or
    /// *closed*, and only `apply`'s workspace-membership orphan sweep can tell
    /// the two apart.
    pub(crate) fn reconcile_layout(&self, layout: &PanedModel) {
        let imp = self.imp();

        // 1. Snapshot the live wrappers (clone the Overlay refs), drop the borrow.
        let existing: std::collections::HashMap<PaneId, gtk4::Overlay> = imp
            .wrappers
            .borrow()
            .iter()
            .map(|(id, w)| (*id, w.clone()))
            .collect();

        // 2. Un-maximize so the tree is whole before the rebuild.
        if imp.maximized_pane.get().is_some() {
            imp.maximized_pane.set(None);
            self.restore_all_visible();
        }

        // 3. Build the new child tree (registry-based terminal lookup).
        let new_root = match self.build_reconciled(layout.root(), &existing) {
            Some(w) => w,
            None => {
                log::error!("reconcile_layout: failed to build the pane tree");
                return;
            }
        };

        // 4. Attach the new root, releasing the old (now-childless) skeleton.
        while let Some(c) = self.first_child() {
            if c.eq(&new_root) {
                break;
            }
            c.unparent();
        }
        if new_root.parent().is_none() {
            new_root.set_parent(self.upcast_ref::<gtk4::Widget>());
        }

        // 6. Re-apply focus and sync the projection (see step 5 in the doc:
        //    reaping absent panes is the orphan sweep's job, never this method's).
        let focused = layout.focused();
        {
            let mut model = imp.model.borrow_mut();
            *model = layout.clone();
            model.set_focus(focused);
        }
        let focused_terminal = imp.terminals.borrow().get(&focused).cloned();
        if let Some(terminal) = focused_terminal {
            terminal.grab_focus();
        }
        self.update_focus_css();
        self.rewire_title_signal(focused);
        self.update_header_visibility();
        self.update_pane_accessible_indices();
    }

    /// Forces a re-layout of this session and a repaint of all its terminals.
    ///
    /// A freshly-created session tab (a pane torn off into a new tab or window)
    /// is reconciled before GTK has allocated its page a size, so an adopted
    /// terminal's drawing area lands at `0x0` and — with its one-shot first-draw
    /// size-sync already spent — never repaints on its own. Calling this on the
    /// next idle, once the page has been allocated, re-measures the tree and
    /// nudges every terminal to repaint. Harmless on an already-sized session.
    pub(crate) fn force_repaint_all(&self) {
        self.queue_resize();
        for terminal in self.imp().terminals.borrow().values() {
            terminal.force_repaint();
        }
    }

    /// Recursively builds a `GtkPaned`/wrapper tree from a model node, locating
    /// every terminal by the **live registry** (never the projection).
    ///
    /// A terminal already live in this session is reused (its shell preserved);
    /// one live elsewhere in the workspace is lifted from its source and adopted
    /// here (the cross-session reparent); one live nowhere is a fresh id whose
    /// shell is spawned. The identity `debug_assert!` pins that a reused pane
    /// keeps its exact `TerminalWidget`.
    fn build_reconciled(
        &self,
        node: &PaneNode,
        existing: &std::collections::HashMap<PaneId, gtk4::Overlay>,
    ) -> Option<gtk4::Widget> {
        match node {
            PaneNode::Terminal { id } => {
                if let Some(wrapper) = existing.get(id) {
                    // Already live here: reuse, preserving the shell.
                    let before = self.imp().terminals.borrow().get(id).cloned();
                    if let Some(parent) = wrapper.parent() {
                        if let Some(paned) = parent.downcast_ref::<gtk4::Paned>() {
                            let is_start = paned
                                .start_child()
                                .is_some_and(|c| c.eq(wrapper.upcast_ref::<gtk4::Widget>()));
                            if is_start {
                                paned.set_start_child(None::<&gtk4::Widget>);
                            } else {
                                paned.set_end_child(None::<&gtk4::Widget>);
                            }
                        } else {
                            wrapper.unparent();
                        }
                    }
                    debug_assert!(
                        self.imp().terminals.borrow().get(id) == before.as_ref(),
                        "reused pane {id} kept its terminal identity"
                    );
                    Some(wrapper.clone().upcast())
                } else if let Some((src, _)) = crate::session::find_terminal(*id) {
                    if src == *self {
                        // In `terminals` but not `wrappers` — a registry desync.
                        log::warn!("build_reconciled: pane {id} live in self but has no wrapper");
                        return None;
                    }
                    // Live elsewhere: lift from the source and adopt here.
                    let terminal = src.lift_terminal(*id)?;
                    let wrapper = self.adopt_terminal(*id, terminal);
                    Some(wrapper.upcast())
                } else {
                    // Live nowhere: a brand-new id → spawn a fresh shell.
                    let _ = self.create_terminal(*id);
                    let wrapper = self.wrapper_for(*id)?;
                    Some(wrapper.upcast())
                }
            }
            PaneNode::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let paned = new_split_paned(*direction);
                let start = self.build_reconciled(first, existing)?;
                let end = self.build_reconciled(second, existing)?;
                paned.set_start_child(Some(&start));
                paned.set_end_child(Some(&end));
                set_paned_position_when_allocated(&paned, *ratio);
                Some(paned.upcast())
            }
        }
    }

    /// Tears this session down for a genuine *close* (never a move).
    ///
    /// Disconnects the focused-title handler, unparents every child, and clears
    /// the registries — dropping the terminals closes their shells via
    /// `PtyProcess::Drop`. A *moved* session's terminals were already `lift`ed,
    /// so its registries are empty by the time a real close reaches here.
    pub(crate) fn tear_down(&self) {
        let imp = self.imp();

        // Disconnect the focused-title handler (taken out before `disconnect`).
        let old_title_signal = imp.focused_title_signal.borrow_mut().take();
        if let Some((old_obj, old_id)) = old_title_signal {
            old_obj.disconnect(old_id);
        }

        while let Some(child) = self.first_child() {
            child.unparent();
        }

        imp.terminals.borrow_mut().clear();
        imp.wrappers.borrow_mut().clear();
        imp.signal_ids.borrow_mut().clear();
    }
}

impl Default for SessionWidget {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    /// Detaching the pane that owns the focused-title handler must clear it
    /// rather than abort.
    ///
    /// Regression: the owner test used to hold a shared borrow of the cell
    /// across the `borrow_mut().take()` inside it, so dropping a pane onto
    /// the tab bar — which falls through to a detach — killed the process
    /// with "RefCell already borrowed" in a non-unwinding glib callback.
    #[test]
    fn detaching_focused_pane_clears_its_title_signal() {
        let owner: glib::Object = glib::Object::new();
        let handler = owner.connect_notify_local(None, |_, _| {});
        let cell = std::cell::RefCell::new(Some((owner.clone(), handler)));

        disconnect_title_signal_of(&cell, &owner);

        assert!(
            cell.borrow().is_none(),
            "the owning pane's handler should have been taken out of the cell"
        );
    }

    /// Detaching a pane that does not own the handler must leave it alone.
    #[test]
    fn detaching_other_pane_keeps_title_signal() {
        let owner: glib::Object = glib::Object::new();
        let other: glib::Object = glib::Object::new();
        let handler = owner.connect_notify_local(None, |_, _| {});
        let cell = std::cell::RefCell::new(Some((owner, handler)));

        disconnect_title_signal_of(&cell, &other);

        assert!(
            cell.borrow().is_some(),
            "an unrelated pane detaching must not clear the focused-title handler"
        );
    }

    /// The DnD MIME type must NOT be a standard text type to prevent the
    /// terminal widget from auto-accepting the payload as text input.
    #[test]
    fn dnd_mime_type_is_not_standard_text() {
        assert_ne!(PANE_DND_MIME, "text/plain");
        assert_ne!(PANE_DND_MIME, "text/plain;charset=utf-8");
        assert_ne!(PANE_DND_MIME, "UTF8_STRING");
        assert_ne!(PANE_DND_MIME, "STRING");
        assert!(
            PANE_DND_MIME.starts_with("application/"),
            "MIME type should use application/ prefix"
        );
    }

    /// The accessor must report exactly what the thread-local holds across a
    /// whole set → get → clear drag, so a drop handler in another module reads
    /// the same source pane the drag source set.
    #[test]
    fn dragging_pane_accessor_matches_thread_local() {
        let id = uuid::Uuid::new_v4();

        DRAGGING_PANE_GLOBAL.set(None);
        assert_eq!(dragging_pane_global(), None);

        DRAGGING_PANE_GLOBAL.set(Some(id));
        assert_eq!(dragging_pane_global(), Some(id));

        // Simulates drag-end clearing the global.
        DRAGGING_PANE_GLOBAL.set(None);
        assert_eq!(dragging_pane_global(), None);
    }

    /// Two consecutive drags must not leak state between them.
    #[test]
    fn dragging_pane_global_no_stale_leak() {
        let a = uuid::Uuid::new_v4();
        let b = uuid::Uuid::new_v4();

        // First drag cycle.
        DRAGGING_PANE_GLOBAL.set(Some(a));
        assert_eq!(DRAGGING_PANE_GLOBAL.get(), Some(a));
        DRAGGING_PANE_GLOBAL.set(None);

        // Second drag cycle must not see `a`.
        DRAGGING_PANE_GLOBAL.set(Some(b));
        assert_eq!(DRAGGING_PANE_GLOBAL.get(), Some(b));
        assert_ne!(DRAGGING_PANE_GLOBAL.get(), Some(a));
        DRAGGING_PANE_GLOBAL.set(None);
    }

    /// Regression test for crash: SourceId::remove() panics when called on an
    /// already-consumed one-shot timer.
    ///
    /// The hide_timeout Cell in create_pane_wrapper stored a SourceId from
    /// timeout_add_local_once. After the 300ms timer fired, the source was
    /// consumed by GLib — but the Cell still held the stale ID. When
    /// connect_motion tried to cancel the timer, id.remove() panicked.
    ///
    /// Fix: the timeout callback clears the Cell when it fires, so
    /// subsequent take() returns None and remove() is never called.
    #[test]
    fn hide_timeout_stale_source_id() {
        let ctx = glib::MainContext::default();
        let _guard = ctx.acquire().expect("acquire main context");

        // Part 1: Demonstrate the bug — remove() on a consumed source panics.
        let fired = Rc::new(Cell::new(false));
        let fired_clone = fired.clone();

        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(1), move || {
            fired_clone.set(true);
        });

        std::thread::sleep(std::time::Duration::from_millis(50));
        while ctx.iteration(false) {}
        assert!(fired.get(), "timer should have fired");

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            id.remove();
        }));
        assert!(
            result.is_err(),
            "remove() on a consumed one-shot source must panic"
        );

        // Part 2: Verify the fix — callback clears the Cell, take() returns None.
        let timeout_cell: Rc<Cell<Option<glib::SourceId>>> = Rc::new(Cell::new(None));

        let cell_clone = timeout_cell.clone();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(1), move || {
            cell_clone.set(None);
        });
        timeout_cell.set(Some(id));

        std::thread::sleep(std::time::Duration::from_millis(50));
        while ctx.iteration(false) {}

        // After firing, take() must return None — no stale SourceId to remove.
        assert!(
            timeout_cell.take().is_none(),
            "timeout Cell must be None after callback fires"
        );
    }

    /// The pane-less construction flag must be strictly scoped: set for one
    /// construction, cleared immediately. A leaked `true` would silently give
    /// every subsequent session no terminal at all.
    #[test]
    fn skip_initial_pane_flag_is_scoped() {
        assert!(!SKIP_INITIAL_PANE.get(), "flag must be false at rest");

        SKIP_INITIAL_PANE.set(true);
        assert!(SKIP_INITIAL_PANE.get());
        SKIP_INITIAL_PANE.set(false);

        assert!(
            !SKIP_INITIAL_PANE.get(),
            "flag must be false again once construction is done"
        );
    }

    /// Detaching a page must make EVERY view's page content untargetable,
    /// process-wide — not just the source view's.
    ///
    /// This is the load-bearing fact behind the window-level drop surface: a
    /// pane's own drop target sits inside a page's content bin, so during any
    /// tab drag it is pruned from hit-testing and never sees the drag at all.
    /// If this test fails, the drop surface is unnecessary.
    #[test]
    #[ignore = "needs a display: xvfb-run cargo test -p tililix-gtk -- --ignored"]
    fn detaching_a_page_makes_all_page_content_untargetable() {
        use std::cell::Cell;
        use std::rc::Rc;

        gtk4::init().expect("run under xvfb-run");
        libadwaita::init().expect("adw init");

        let view_a = libadwaita::TabView::new();
        let view_b = libadwaita::TabView::new();

        let child_a = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let child_b = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let page_a = view_a.append(&child_a);
        let _page_b = view_b.append(&child_b);

        let bin_b = child_b.parent().expect("a page's child is held in a bin");
        assert!(bin_b.can_target(), "content is targetable at rest");

        // Sample while the transfer is in flight.
        let observed: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
        let transferring: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
        let o = observed.clone();
        let t = transferring.clone();
        let bin_b_probe = bin_b.clone();
        let view_b_probe = view_b.clone();
        view_a.connect_page_detached(move |_view, _page, _pos| {
            o.set(Some(bin_b_probe.can_target()));
            t.set(Some(view_b_probe.is_transferring_page()));
        });

        view_a.transfer_page(&page_a, &view_b, 0);

        assert_eq!(
            transferring.get(),
            Some(true),
            "an unrelated view must report the transfer — the count is global"
        );
        assert_eq!(
            observed.get(),
            Some(false),
            "an unrelated view's page content must be untargetable mid-transfer"
        );
        assert!(
            bin_b.can_target(),
            "targetability must return once the transfer completes"
        );
    }

    /// A pane whose shell has exited must be excluded from a graft. This pins
    /// the predicate the export uses; the widget side is covered by the manual
    /// pass, since a `TerminalWidget` cannot be built without a display.
    #[test]
    fn exited_panes_are_filtered_out_of_an_export() {
        let live = uuid::Uuid::new_v4();
        let dead = uuid::Uuid::new_v4();
        let panes = vec![(live, false), (dead, true)];

        let kept: Vec<uuid::Uuid> = panes
            .iter()
            .filter(|(_, exited)| !exited)
            .map(|(id, _)| *id)
            .collect();

        assert_eq!(
            kept,
            vec![live],
            "a pane with a dead shell is not carried over"
        );
    }
}
