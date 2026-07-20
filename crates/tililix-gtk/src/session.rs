//! Session widget that manages a tree of terminal panes.
//!
//! Wraps a [`PanedModel`] from `tililix-core` and maintains a parallel
//! registry of live GTK [`TerminalWidget`] instances. Provides split, close,
//! and focus-navigation operations that keep the model and widget tree in sync.

mod imp {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use gio::prelude::*;
    use glib::subclass::prelude::*;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;

    use tililix_core::{Direction, PaneId, PanedModel, SplitDirection};

    use crate::terminal_widget::TerminalWidget;

    /// Inner implementation for [`super::SessionWidget`].
    pub struct SessionWidget {
        /// The logical tree model tracking pane layout.
        pub(super) model: RefCell<PanedModel>,
        /// Registry mapping each pane ID to its live GTK widget.
        pub(super) terminals: RefCell<HashMap<PaneId, TerminalWidget>>,
    }

    impl Default for SessionWidget {
        fn default() -> Self {
            Self {
                model: RefCell::new(PanedModel::new()),
                terminals: RefCell::new(HashMap::new()),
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
        fn constructed(&self) {
            self.parent_constructed();

            let widget = self.obj();
            widget.set_hexpand(true);
            widget.set_vexpand(true);

            // Create the initial single-pane terminal.
            let model = PanedModel::new();
            let initial_id = model.focused();
            *self.model.borrow_mut() = model;

            let terminal = widget.create_terminal(initial_id);
            terminal.set_parent(&*widget);
            terminal.grab_focus();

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

use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;
use gtk4::prelude::*;

use tililix_core::{Direction, PaneId, SplitDirection};

use crate::terminal_widget::TerminalWidget;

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

    /// Splits the currently focused pane in the given direction.
    ///
    /// Creates a new terminal and inserts a GTK `Paned` widget to hold
    /// both the existing and new terminals.
    pub fn split_focused(&self, _direction: SplitDirection) {
        // Stub — full implementation in Task 6.
        log::debug!("split_focused: stub");
    }

    /// Closes the pane with the given ID.
    ///
    /// If this is the last pane, closes the window. Otherwise removes the
    /// target terminal and promotes its sibling in the GTK widget tree.
    pub fn close_pane(&self, pane_id: PaneId) {
        let imp = self.imp();
        let model = imp.model.borrow();
        if model.pane_count() == 1 {
            drop(model);
            if let Some(root) = self.root() {
                if let Some(window) = root.downcast_ref::<gtk4::Window>() {
                    log::info!("last pane closed, closing window");
                    window.close();
                }
            }
            return;
        }
        // Full close implementation in Task 7.
        log::debug!("close_pane: stub for non-last pane {pane_id}");
    }

    /// Closes the currently focused pane.
    pub fn close_focused(&self) {
        let focused = self.imp().model.borrow().focused();
        self.close_pane(focused);
    }

    /// Moves focus to the nearest pane in the given spatial direction.
    pub fn focus_direction(&self, _dir: Direction) {
        // Stub — full implementation in Task 8.
        log::debug!("focus_direction: stub");
    }

    /// Moves focus to the next pane in tree order.
    pub fn focus_next(&self) {
        // Stub — full implementation in Task 8.
        log::debug!("focus_next: stub");
    }

    /// Moves focus to the previous pane in tree order.
    pub fn focus_prev(&self) {
        // Stub — full implementation in Task 8.
        log::debug!("focus_prev: stub");
    }

    /// Creates a new [`TerminalWidget`], connects its shell-exited signal,
    /// and registers it in the terminal registry.
    pub(crate) fn create_terminal(&self, pane_id: PaneId) -> TerminalWidget {
        let terminal = TerminalWidget::new();
        self.connect_shell_exit(&terminal, pane_id);
        self.imp()
            .terminals
            .borrow_mut()
            .insert(pane_id, terminal.clone());
        terminal
    }

    /// Connects the `shell-exited` signal on a terminal to close its pane.
    fn connect_shell_exit(&self, terminal: &TerminalWidget, pane_id: PaneId) {
        let weak = self.downgrade();
        terminal.connect_local("shell-exited", false, move |_values| {
            if let Some(session) = weak.upgrade() {
                log::info!("shell-exited received for pane {pane_id}, closing");
                session.close_pane(pane_id);
            }
            None
        });
    }

    /// Updates the `focused-pane` CSS class so only the focused terminal
    /// has the visual outline.
    fn update_focus_css(&self) {
        let imp = self.imp();
        let focused_id = imp.model.borrow().focused();
        let terminals = imp.terminals.borrow();
        for (&id, terminal) in terminals.iter() {
            if id == focused_id {
                terminal.add_css_class("focused-pane");
            } else {
                terminal.remove_css_class("focused-pane");
            }
        }
    }
}

impl Default for SessionWidget {
    fn default() -> Self {
        Self::new()
    }
}
