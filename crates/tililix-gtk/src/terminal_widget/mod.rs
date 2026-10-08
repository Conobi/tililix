//! Terminal drawing surface widget.
//!
//! A custom [`gtk4::Widget`] subclass that uses a [`gtk4::DrawingArea`] as its
//! inner rendering surface. Wires together the PTY process, the VT terminal
//! engine, and the Pango/Cairo renderer so that keystrokes flow from GTK to the
//! shell and output flows from the shell back to the screen.
//!
//! ## Data flow
//!
//! ```text
//! Keyboard ──► KeyEncoder ──► PtyWriter ──► PTY          (main thread)
//!
//! PTY ──► parse thread: feed under the terminal lock,
//!         merge events, write replies through PtyWriter
//!                │ wake (G_PRIORITY_HIGH_IDLE)
//!                ▼
//! main thread: apply events ──► queue draw
//!              draw: copy dirty rows into the Snapshot (lock held briefly),
//!                    render the Snapshot with no lock ──► DrawingArea
//! ```

mod appearance;
mod imp;
#[cfg(test)]
mod tests;

use glib::subclass::types::ObjectSubclassIsExt;
use glib::Object;
use gtk4::prelude::WidgetExt;

/// Sets what the next `TerminalWidget::new()` spawns, and the pane number
/// exported to it as `TILILIX_PANE` (`None` exports none).
///
/// Call on the GTK main thread right before construction: `constructed()`
/// takes the value and panics if it is missing.
pub(crate) fn set_pending_launch(launch: tililix_pty::Launch, pane_number: Option<u32>) {
    imp::PENDING_LAUNCH.with(|s| *s.borrow_mut() = Some((launch, pane_number)));
}

/// What screen readers announce for a pane: "Terminal pane N" with its public
/// number, so the spoken number is the one `tililix list` shows and the CLI
/// accepts. Unnumbered (no application) panes are just "Terminal pane".
fn accessible_label(pane_number: Option<u32>) -> String {
    match pane_number {
        Some(n) => format!("Terminal pane {n}"),
        None => "Terminal pane".to_string(),
    }
}

/// Sets the profile font family consumed by the next `TerminalWidget::new()`.
pub(crate) fn set_profile_font_family(family: Option<String>) {
    imp::PROFILE_FONT_FAMILY.with(|s| *s.borrow_mut() = family);
}

/// Sets the profile font size consumed by the next `TerminalWidget::new()`.
pub(crate) fn set_profile_font_size(size: Option<f64>) {
    imp::PROFILE_FONT_SIZE.with(|s| *s.borrow_mut() = size);
}

/// Sets the profile cursor style consumed by the next `TerminalWidget::new()`.
pub(crate) fn set_profile_cursor_style(style: Option<tililix_core::CursorStyle>) {
    imp::PROFILE_CURSOR_STYLE.with(|s| *s.borrow_mut() = style);
}

/// Sets the profile scrollback lines consumed by the next `TerminalWidget::new()`.
pub(crate) fn set_profile_scrollback(lines: Option<usize>) {
    imp::PROFILE_SCROLLBACK.with(|s| *s.borrow_mut() = lines);
}

glib::wrapper! {
    /// Terminal drawing surface widget.
    ///
    /// A focusable custom widget backed by a [`gtk4::DrawingArea`] that
    /// wires together a PTY process, a libghostty-vt terminal engine,
    /// and a Pango/Cairo renderer. Keyboard input is encoded and sent
    /// to the shell; PTY output is parsed by the VT engine and rendered
    /// to the drawing surface.
    pub struct TerminalWidget(ObjectSubclass<imp::TerminalWidget>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible;
}

impl TerminalWidget {
    /// Creates a new terminal widget with a PTY-backed terminal surface.
    pub fn new() -> Self {
        Object::builder().build()
    }

    /// Returns the most recent OSC window title, else the launched command's
    /// name (see `Launch::title`), else empty.
    pub fn current_title(&self) -> String {
        self.imp().current_title.borrow().clone()
    }

    /// Returns the Pango font family configured for this terminal.
    pub(crate) fn font_family(&self) -> String {
        self.imp().config_font_family.borrow().clone()
    }

    /// Returns the scroll adjustment for use by an external scrollbar widget.
    pub fn scroll_adjustment(&self) -> gtk4::Adjustment {
        self.imp().scroll_adjustment.clone()
    }

    /// Stores a weak reference to the scrollbar widget for visibility toggling.
    pub(crate) fn set_scrollbar_widget(&self, scrollbar: &gtk4::Scrollbar) {
        let weak = glib::WeakRef::new();
        weak.set(Some(scrollbar));
        *self.imp().scrollbar_widget.borrow_mut() = Some(weak);
    }

    /// Sets whether the user is actively dragging the scrollbar thumb.
    ///
    /// While `true`, programmatic adjustment updates from
    /// [`sync_scroll_adjustment`](Self::sync_scroll_adjustment) are suppressed
    /// so the thumb does not jump under the user's pointer.
    pub(crate) fn set_user_dragging(&self, dragging: bool) {
        self.imp().is_user_dragging.set(dragging);
    }

    /// Re-syncs the scroll adjustment from the terminal's scrollbar state.
    ///
    /// Delegates to the imp's `sync_adjustment_from_terminal`, which reads
    /// `(total, offset, visible_len)` from the VT engine and configures
    /// the [`gtk4::Adjustment`] accordingly. Skipped automatically when
    /// the user is dragging the scrollbar thumb.
    pub(crate) fn sync_scroll_adjustment(&self) {
        self.imp().sync_adjustment_from_terminal();
    }

    /// Attempts a performable action. Returns `true` if the action executed
    /// and the key should be consumed; `false` if the action cannot perform
    /// and the key should pass through to the terminal.
    fn try_perform_action(&self, action: &str) -> bool {
        match action {
            "terminal.copy" => {
                if self.imp().has_selection() {
                    self.imp().copy_selection_to_clipboard(self);
                    true
                } else {
                    false
                }
            }
            "terminal.paste" => {
                self.imp().paste_from_clipboard(self);
                true
            }
            _ => self.activate_action(action, None).is_ok(),
        }
    }

    /// Forces the inner drawing area to re-measure and repaint.
    ///
    /// A terminal adopted into a freshly-created tab (a pane torn off
    /// into a new tab or window) is reparented while that tab is not yet
    /// realized, and its one-shot `first_draw` size-sync is already spent, so it
    /// keeps a stale allocation and never repaints on its own once the page
    /// maps. A fresh terminal, by contrast, self-repaints from its shell's first
    /// output. Calling this once the destination page is realized nudges the
    /// drawing area to re-allocate (re-running the resize sync when the size
    /// differs) and redraw the current grid.
    pub(crate) fn force_repaint(&self) {
        if let Some(da) = self.imp().drawing_area.borrow().as_ref() {
            da.queue_resize();
            da.queue_draw();
        }
    }

    /// The public pane number this terminal was built with, which its
    /// accessible label announces; `None` when built outside an application.
    /// Test-only: GTK offers no getter for an accessible label.
    #[cfg(test)]
    pub(crate) fn pane_number(&self) -> Option<u32> {
        self.imp().pane_number.get()
    }
}

impl Default for TerminalWidget {
    fn default() -> Self {
        Self::new()
    }
}
