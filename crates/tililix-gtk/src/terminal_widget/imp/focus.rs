//! Keyboard focus tracking and the cursor blink timer.

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};

/// Keyboard focus and the cursor blink cycle.
pub(in crate::terminal_widget) struct FocusState {
    /// Whether the terminal widget currently has keyboard focus.
    pub(in crate::terminal_widget) has_focus: Cell<bool>,
    /// Whether the cursor is in the visible phase of its blink cycle.
    pub(in crate::terminal_widget) cursor_blink_visible: Cell<bool>,
    /// Source ID for the cursor blink timer, if active.
    pub(in crate::terminal_widget) cursor_blink_source: RefCell<Option<glib::SourceId>>,
    /// Timestamp of the last keypress, used to suppress blink during typing.
    pub(in crate::terminal_widget) last_keypress_time: Cell<Option<std::time::Instant>>,
}

impl Default for FocusState {
    fn default() -> Self {
        Self {
            has_focus: Cell::new(false),
            cursor_blink_visible: Cell::new(true),
            cursor_blink_source: RefCell::new(None),
            last_keypress_time: Cell::new(None),
        }
    }
}

impl super::TerminalWidget {
    /// Start or restart the cursor blink timer.
    ///
    /// Removes any existing timer, resets the visible phase to `true`,
    /// and installs a 750ms repeating timer that toggles visibility.
    /// The timer suppresses toggles while the user is actively typing
    /// (checked via `last_keypress_time`).
    pub(super) fn start_cursor_blink(&self) {
        self.stop_cursor_blink();
        self.focus.cursor_blink_visible.set(true);

        let weak = self.obj().downgrade();
        let blink_interval = std::time::Duration::from_millis(750);
        let source_id = glib::timeout_add_local(blink_interval, move || {
            let Some(widget) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let imp = widget.imp();
            if let Some(last) = imp.focus.last_keypress_time.get() {
                if last.elapsed() < blink_interval {
                    return glib::ControlFlow::Continue;
                }
            }
            imp.focus
                .cursor_blink_visible
                .set(!imp.focus.cursor_blink_visible.get());
            imp.queue_draw();
            glib::ControlFlow::Continue
        });
        *self.focus.cursor_blink_source.borrow_mut() = Some(source_id);
    }

    /// Stop the cursor blink timer and make the cursor permanently visible.
    pub(super) fn stop_cursor_blink(&self) {
        if let Some(source_id) = self.focus.cursor_blink_source.borrow_mut().take() {
            source_id.remove();
        }
        self.focus.cursor_blink_visible.set(true);
    }

    /// Attaches the focus controller, which starts the blink on focus-in and
    /// stops it on focus-out.
    pub(super) fn install_focus_controller(&self) {
        let widget = self.obj();
        // --- Focus tracking ---
        let focus_controller = gtk4::EventControllerFocus::new();
        let weak_widget = widget.downgrade();
        focus_controller.connect_enter(move |_ctrl| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();
            imp.focus.has_focus.set(true);
            imp.start_cursor_blink();
            imp.queue_draw();
        });
        let weak_widget = widget.downgrade();
        focus_controller.connect_leave(move |_ctrl| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();
            imp.focus.has_focus.set(false);
            // A key held while the focus moves away (Enter on a command
            // that focuses another pane) is released elsewhere.
            let action = imp.key_repeat.borrow_mut().on_focus_lost();
            if matches!(action, tililix_core::RepeatAction::CancelTimer) {
                imp.cancel_repeat_timer();
            }
            imp.stop_cursor_blink();
            imp.queue_draw();
        });
        widget.add_controller(focus_controller);
    }
}
