//! The scrollbar adjustment and its two-way sync with the terminal viewport.

use std::cell::Cell;

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;

impl super::TerminalWidget {
    /// Snaps the viewport to the bottom and drops the selection and its anchor, as any key
    /// that reaches the shell does; one lock section. A user scroll: bumps the search's
    /// user-scroll epoch.
    pub(crate) fn on_typing(&self) {
        let typed = self.with_terminal(LockSite::Key, |t| {
            let moved = super::age_inputs::measured_scroll(t, |t| t.scroll_viewport_bottom());
            (moved, super::selection::clear_in(t))
        });
        if let Some((moved, cleared)) = typed {
            self.note_viewport_move(moved);
            if cleared {
                self.queue_draw();
            }
        }
        self.sync_adjustment_from_terminal();
        self.note_user_scroll();
    }

    /// Syncs the scroll adjustment from the terminal's scrollbar state (takes
    /// the terminal lock); skipped while the user drags the thumb.
    pub(in crate::terminal_widget) fn sync_adjustment_from_terminal(&self) {
        if self.is_user_dragging.get() {
            return;
        }
        if let Some((total, offset, len)) =
            self.with_terminal(LockSite::Other, |t| t.scrollbar_state())
        {
            self.apply_scrollbar(total, offset, len);
        }
    }

    /// After a draw copied the terminal, syncs the scrollbar, the pointer
    /// shape and a stale hover from that snapshot in an idle, once per pending
    /// request: changing widgets from inside the draw would resize the
    /// scrollbar mid-paint. Only a stale hover's lookup takes the terminal
    /// lock, with the hover's short try-lock.
    pub(in crate::terminal_widget) fn queue_sync_from_snapshot(&self) {
        if self.frame.chrome_sync_queued.replace(true) {
            return;
        }
        let weak = self.obj().downgrade();
        glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
            if let Some(widget) = weak.upgrade() {
                let imp = widget.imp();
                imp.frame.chrome_sync_queued.set(false);
                imp.sync_from_snapshot();
            }
            glib::ControlFlow::Break
        });
    }

    /// Syncs the scroll adjustment and the pointer shape from the snapshot. A
    /// hovered link no longer fresh for this frame, or a lookup that could not
    /// complete, is looked up again for the still pointer, so the underline
    /// and the pill never show a stale target.
    fn sync_from_snapshot(&self) {
        let (viewport, tracking, stale) = {
            let snap = self.frame.snapshot.borrow();
            let stale = self.sel.hover_pending.get()
                || self
                    .sel
                    .hovered_url
                    .borrow()
                    .as_ref()
                    .is_some_and(|h| !h.is_fresh(&snap));
            (snap.viewport(), snap.modes().mouse_tracking, stale)
        };
        if !self.is_user_dragging.get() {
            self.apply_scrollbar(viewport.total, viewport.offset, viewport.len);
        }
        if stale {
            let (x, y) = self.last_mouse_pos.get();
            self.update_hovered_url(x, y);
        } else {
            self.update_pointer_shape(tracking);
        }
    }

    /// Whether the pane's scrollbar is visible (history exists).
    pub(in crate::terminal_widget) fn scrollbar_is_shown(&self) -> bool {
        self.scrollbar_widget
            .borrow()
            .as_ref()
            .and_then(|weak| weak.upgrade())
            .is_some_and(|scrollbar| scrollbar.get_visible())
    }

    /// Configures the adjustment with `is_programmatic_scroll` set, so its
    /// `value-changed` handler does not scroll the terminal back.
    fn apply_scrollbar(&self, total: u64, offset: u64, visible_len: u64) {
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
                let shown = total > visible_len;
                if scrollbar.get_visible() != shown {
                    scrollbar.set_visible(shown);
                    self.update_card_insets();
                }
            }
        }
    }

    /// Connects the scroll adjustment's `value-changed` signal to scroll
    /// the terminal viewport when the user interacts with the scrollbar;
    /// a scroll that moves it ends a synchronized-output hold and is a user
    /// scroll: bumps the search's user-scroll epoch.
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
            let moved = imp
                .with_terminal(LockSite::Other, |t| {
                    let delta = new_value - t.scrollbar_state().1 as isize;
                    (delta != 0).then(|| {
                        super::age_inputs::measured_scroll(t, |t| t.scroll_viewport_delta(delta))
                    })
                })
                .flatten();
            if let Some(moved) = moved {
                imp.note_viewport_move(moved);
                // A user scroll, like the wheel: show live content.
                imp.note_user_scroll();
                imp.end_hold_for_interaction();
                imp.sync_adjustment_from_terminal();
                imp.queue_draw();
                widget.note_shader_event(crate::shader_inputs::ShaderEvent::Scroll);
            }
        });
    }
}
