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
    /// Holds the cursor in its visible phase while the user types, without
    /// restarting the blink timer. The blink mode is the drawn frame's, so
    /// no terminal access is needed.
    pub(super) fn keep_cursor_visible_while_typing(&self) {
        if self.snapshot().cursor().is_some_and(|c| c.blinking) {
            self.focus.cursor_blink_visible.set(true);
            self.focus
                .last_keypress_time
                .set(Some(std::time::Instant::now()));
        }
    }

    /// Starts or restarts the 750 ms blink timer when the pane blinks
    /// (focused, active window, visible); stops it otherwise. The timer
    /// skips its toggles while the user is typing (`last_keypress_time`).
    pub(super) fn start_cursor_blink(&self) {
        if !self.pane_blinks() {
            // Only a focused pane in an active, shown window blinks; this
            // also turns construction's unconditional call into a no-op.
            self.stop_cursor_blink();
            return;
        }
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

    /// Focus entered (`true`) or left this pane: records it, resamples
    /// visibility (which starts or stops the blink), redraws the cursor.
    pub(in crate::terminal_widget) fn on_focus_change(&self, focused: bool) {
        self.focus.has_focus.set(focused);
        self.refresh_visibility();
        self.queue_draw();
    }

    /// Attaches the focus controller: focus-in starts the blink and tells the
    /// input method; focus-out stops both. GTK also sends it enter/leave when
    /// the window turns active/inactive.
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
            imp.ime_focus_in();
            imp.on_focus_change(true);
        });
        let weak_widget = widget.downgrade();
        focus_controller.connect_leave(move |_ctrl| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();
            // A key held while the focus moves away (Enter on a command
            // that focuses another pane) is released elsewhere.
            let action = imp.key_repeat.borrow_mut().on_focus_lost();
            if matches!(action, tililix_core::RepeatAction::CancelTimer) {
                imp.cancel_repeat_timer();
            }
            imp.ime_focus_out();
            imp.on_focus_change(false);
        });
        widget.add_controller(focus_controller);
    }
}

#[cfg(test)]
impl super::TerminalWidget {
    /// Whether a blink timer exists.
    pub(in crate::terminal_widget) fn blink_running(&self) -> bool {
        self.focus.cursor_blink_source.borrow().is_some()
    }
}
