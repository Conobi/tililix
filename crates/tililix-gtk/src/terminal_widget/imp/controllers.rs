//! Wires every event controller and the resize handler onto the widget.

use glib::subclass::prelude::*;
use gtk4::prelude::*;

impl super::TerminalWidget {
    /// Attaches the keyboard controller, the resize handler, the pointer and
    /// focus controllers and the scrollbar adjustment, in that order.
    pub(super) fn setup_event_controllers(&self) {
        let widget = self.obj();
        self.install_key_controller();

        // --- Resize signal ---
        if let Some(da) = self.drawing_area.borrow().as_ref() {
            let weak_widget = widget.downgrade();
            da.connect_resize(move |_da, width, height| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };
                let imp = widget.imp();

                // Compute grid size from the renderer's cell dimensions.
                let grid_size = {
                    let renderer_ref = imp.frame.renderer.borrow();
                    let Some(renderer) = renderer_ref.as_ref() else {
                        return;
                    };
                    renderer.grid_size(f64::from(width), f64::from(height))
                };

                let (rows, cols) = grid_size;
                if rows == 0 || cols == 0 {
                    return;
                }

                // Update the cell size before resizing so libghostty's
                // pixel dimensions use the current font.
                if let Some(terminal) = imp.terminal.borrow_mut().as_mut() {
                    let renderer_ref = imp.frame.renderer.borrow();
                    if let Some(renderer) = renderer_ref.as_ref() {
                        terminal.set_cell_size(
                            renderer.cell_width() as u32,
                            renderer.cell_height() as u32,
                        );
                    }
                    match terminal.resize(rows, cols) {
                        Ok(()) => log::debug!(
                            "resize: {}x{} px -> {}x{} cells",
                            width,
                            height,
                            cols,
                            rows
                        ),
                        Err(e) => log::warn!("terminal resize failed: {e}"),
                    }
                }

                // Resize the PTY (sends SIGWINCH to child).
                let resize_result = {
                    let pty_ref = imp.io.pty_process.borrow();
                    pty_ref.as_ref().map(|pty| {
                        pty.resize(cols as u16, rows as u16, width as u16, height as u16)
                    })
                };
                if let Some(Err(e)) = resize_result {
                    log::warn!("PTY resize failed: {e}");
                }

                imp.sync_adjustment_from_terminal();

                // Explicitly request a redraw after resize.
                imp.queue_draw();
            });
        }

        self.install_pointer_controllers();
        self.install_focus_controller();
        self.setup_scroll_adjustment();
    }
}
