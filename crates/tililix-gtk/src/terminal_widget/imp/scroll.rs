//! The scrollbar adjustment and its two-way sync with the terminal viewport.

use std::cell::Cell;

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;

impl super::TerminalWidget {
    /// Snaps the viewport to the bottom and drops the selection, as any
    /// key that reaches the shell does.
    pub(crate) fn on_typing(&self) {
        self.with_terminal(LockSite::Key, |t| t.scroll_viewport_bottom());
        self.sync_adjustment_from_terminal();
        self.clear_selection();
    }

    /// Syncs the scroll adjustment from the terminal's scrollbar state.
    ///
    /// Skipped when the user is actively dragging the scrollbar thumb.
    /// Brackets the update with `is_programmatic_scroll` to prevent
    /// recursive `value-changed` handling.
    pub(in crate::terminal_widget) fn sync_adjustment_from_terminal(&self) {
        if self.is_user_dragging.get() {
            return;
        }
        let Some((total, offset, visible_len)) =
            self.with_terminal(LockSite::Other, |t| t.scrollbar_state())
        else {
            return;
        };
        self.is_programmatic_scroll.set(true);
        struct ResetOnDrop<'a>(&'a Cell<bool>);
        impl Drop for ResetOnDrop<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _guard = ResetOnDrop(&self.is_programmatic_scroll);
        self.scroll_adjustment.configure(
            offset as f64,
            0.0,
            total as f64,
            1.0,
            visible_len as f64,
            visible_len as f64,
        );
        if let Some(weak) = self.scrollbar_widget.borrow().as_ref() {
            if let Some(scrollbar) = weak.upgrade() {
                scrollbar.set_visible(total > visible_len);
            }
        }
    }

    /// Connects the scroll adjustment's `value-changed` signal to scroll
    /// the terminal viewport when the user interacts with the scrollbar;
    /// a scroll that moves it ends a synchronized-output hold.
    pub(super) fn setup_scroll_adjustment(&self) {
        let weak_widget = self.obj().downgrade();
        self.scroll_adjustment.connect_value_changed(move |adj| {
            let Some(widget) = weak_widget.upgrade() else {
                return;
            };
            let imp = widget.imp();

            if imp.is_programmatic_scroll.get() {
                return;
            }

            let new_value = adj.value().round() as isize;
            // Scrollback offsets fit in isize for any realistic terminal.
            let moved = imp.with_terminal(LockSite::Other, |t| {
                let delta = new_value - t.scrollbar_state().1 as isize;
                if delta != 0 {
                    t.scroll_viewport_delta(delta);
                }
                delta != 0
            });
            if moved == Some(true) {
                // A user scroll, like the wheel: show live content.
                imp.end_hold_for_interaction();
                imp.sync_adjustment_from_terminal();
                imp.queue_draw();
            }
        });
    }
}
