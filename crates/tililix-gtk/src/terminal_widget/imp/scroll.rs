//! The scrollbar adjustment and its two-way sync with the terminal viewport.

use std::cell::Cell;

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_engine::engine::ViewScroll;

impl super::TerminalWidget {
    /// Snaps the viewport to the bottom and drops the selection and its anchors, as any key
    /// that reaches the shell does. A user scroll: bumps the search's user-scroll epoch.
    pub(crate) fn on_typing(&self) {
        self.scroll_viewport(ViewScroll::Bottom);
        if self.release_selection() {
            self.queue_draw();
        }
        self.sync_adjustment_from_terminal();
        self.note_user_scroll();
    }

    /// Syncs the scroll adjustment from the displayed frame's scrollbar numbers; skipped while
    /// the user drags the thumb.
    pub(in crate::terminal_widget) fn sync_adjustment_from_terminal(&self) {
        if self.is_user_dragging.get() {
            return;
        }
        let v = self.snapshot().frame().viewport();
        self.apply_scrollbar(v.total, v.offset, v.len);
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
            let stale = self
                .sel
                .hovered_url
                .borrow()
                .as_ref()
                .is_some_and(|h| !h.is_fresh(snap.frame()));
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

    /// Configures the adjustment with `is_programmatic_scroll` set, so its
    /// `value-changed` handler does not scroll the terminal back.
    fn apply_scrollbar(&self, total: u64, offset: u64, visible_len: u64) {
        self.is_programmatic_scroll.set(true);
        self.age
            .scrollbar_offset
            .set(i64::try_from(offset).unwrap_or(i64::MAX));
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

            // Relative to where the thumb was last put, not to the displayed frame, which may
            // be a frame behind a drag's earlier steps.
            let want = adj.value().round() as i64;
            let delta = want - imp.age.scrollbar_offset.get();
            let dragging = imp.is_user_dragging.get();
            let moved = (delta != 0).then(|| {
                // A drag lands where the thumb was released, even while the rows are only
                // estimated; any other change is a few rows from where the thumb was.
                let by = if dragging {
                    ViewScroll::ToRow(u64::try_from(want).unwrap_or(0))
                } else {
                    super::pointer::lines_scroll(isize::try_from(delta).unwrap_or(0))
                };
                imp.scroll_viewport(by);
                if dragging {
                    imp.age.scrollbar_offset.set(want);
                }
            });
            if moved.is_some() {
                // A user scroll, like the wheel: show live content.
                imp.note_user_scroll();
                imp.end_hold_for_interaction();
                imp.queue_draw();
                widget.note_shader_event(crate::shader_inputs::ShaderEvent::Scroll);
            }
        });
    }
}
