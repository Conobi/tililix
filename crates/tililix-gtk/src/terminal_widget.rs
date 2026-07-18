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
//! Keyboard ──► KeyEncoder ──► PTY stdin
//!                                │
//!                           PTY stdout
//!                                │
//!                         Terminal.feed()
//!                                │
//!                          Renderer.render()
//!                                │
//!                            DrawingArea
//! ```

mod imp {
    use std::cell::RefCell;

    use glib::subclass::prelude::*;
    use glib::translate::IntoGlib;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;

    use tililix_pty::PtyProcess;
    use tililix_vt::{Key, KeyAction, KeyEncoder, Modifiers, Screen, Terminal};

    use crate::renderer::{CursorStyle, RenderParams, TerminalRenderer};
    use crate::url_detector;

    /// Initial terminal rows.
    const INITIAL_ROWS: usize = 24;
    /// Initial terminal columns.
    const INITIAL_COLS: usize = 80;
    /// Number of lines to scroll per mouse wheel tick.
    const SCROLL_LINES: f64 = 3.0;

    /// URL schemes that are safe to open via `xdg-open`.
    ///
    /// Only web URLs are allowed — `file://` is excluded because `xdg-open`
    /// can execute `.desktop` files and scripts, and `ftp://` is deprecated.
    const SAFE_SCHEMES: &[&str] = &["http://", "https://"];

    /// State for a URL currently under the mouse cursor.
    #[derive(Debug, Clone)]
    struct HoveredUrl {
        /// Row in the visible grid.
        row: usize,
        /// First column of the URL (inclusive).
        start_col: usize,
        /// Last column of the URL (exclusive).
        end_col: usize,
        /// The URL string.
        url: String,
    }

    /// Inner implementation for [`super::TerminalWidget`].
    pub struct TerminalWidget {
        /// The inner drawing surface. Created during `constructed` and
        /// unparented during `dispose`.
        drawing_area: RefCell<Option<gtk4::DrawingArea>>,
        /// The libghostty-vt terminal state machine.
        terminal: RefCell<Option<Terminal>>,
        /// The Pango/Cairo renderer (created lazily on first draw).
        renderer: RefCell<Option<TerminalRenderer>>,
        /// The PTY process handle (for resize and lifetime).
        pty_process: RefCell<Option<PtyProcess>>,
        /// Sender for keyboard bytes destined for the PTY.
        pty_write_tx: RefCell<Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>>,
        /// The key encoder for translating GDK events to VT sequences.
        key_encoder: RefCell<Option<KeyEncoder>>,
        /// The tokio runtime for async PTY I/O tasks.
        runtime: RefCell<Option<tokio::runtime::Runtime>>,
        /// Grid position `(row, col)` where the current drag selection began.
        selection_start: RefCell<Option<(usize, usize)>>,
        /// Grid position `(row, col)` where the current drag selection ends.
        selection_end: RefCell<Option<(usize, usize)>>,
        /// URL currently under the mouse cursor, if any.
        hovered_url: RefCell<Option<HoveredUrl>>,
    }

    impl Default for TerminalWidget {
        fn default() -> Self {
            Self {
                drawing_area: RefCell::new(None),
                terminal: RefCell::new(None),
                renderer: RefCell::new(None),
                pty_process: RefCell::new(None),
                pty_write_tx: RefCell::new(None),
                key_encoder: RefCell::new(None),
                runtime: RefCell::new(None),
                selection_start: RefCell::new(None),
                selection_end: RefCell::new(None),
                hovered_url: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TerminalWidget {
        const NAME: &'static str = "TililixTerminalWidget";
        type Type = super::TerminalWidget;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for TerminalWidget {
        fn constructed(&self) {
            self.parent_constructed();

            let widget = self.obj();

            // --- Create the tokio runtime for async PTY I/O ---
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .expect("tokio runtime creation should succeed");

            // --- Create the VT terminal ---
            let terminal = Terminal::new(INITIAL_ROWS, INITIAL_COLS)
                .expect("libghostty-vt terminal creation should succeed");

            // --- Create the key encoder ---
            let key_encoder =
                KeyEncoder::new().expect("libghostty-vt key encoder creation should succeed");

            // --- Spawn the PTY ---
            // Enter the tokio runtime context so AsyncFd registration works.
            let _guard = runtime.enter();
            let (pty_process, pty_reader, pty_writer) =
                tililix_pty::spawn_pty(INITIAL_COLS as u16, INITIAL_ROWS as u16)
                    .expect("PTY spawn should succeed");
            log::info!("PTY spawned, child PID = {}", pty_process.child_pid());

            // --- Channel: keyboard → PTY writer task ---
            let (pty_write_tx, mut pty_write_rx) =
                tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();

            // Spawn the PTY write task.
            runtime.spawn(async move {
                while let Some(data) = pty_write_rx.recv().await {
                    if let Err(e) = pty_writer.write_all(&data).await {
                        log::warn!("PTY write error: {e}");
                        break;
                    }
                }
                log::debug!("PTY write task exiting");
            });

            // --- PTY reader task: reads output and dispatches to GTK main thread ---
            // Use a SendWeakRef (Send+Sync) so the tokio task can schedule
            // idle callbacks on the GTK main thread.
            let weak_for_reader: glib::SendWeakRef<super::TerminalWidget> =
                glib::SendWeakRef::from(widget.downgrade());
            let pty_write_tx_for_reader = pty_write_tx.clone();
            runtime.spawn(async move {
                let mut buf = [0u8; 8192];
                loop {
                    match pty_reader.read(&mut buf).await {
                        Ok(0) => {
                            log::debug!("PTY reader: EOF");
                            break;
                        }
                        Ok(n) => {
                            let data = buf[..n].to_vec();
                            let weak = weak_for_reader.clone();
                            let tx = pty_write_tx_for_reader.clone();
                            glib::idle_add_once(move || {
                                let Some(widget) = weak.upgrade() else {
                                    return;
                                };
                                let imp = widget.imp();

                                // Feed PTY output into the VT parser and
                                // drain write-PTY responses. The borrow_mut
                                // must be scoped so it is dropped before we
                                // borrow drawing_area.
                                {
                                    let mut terminal_ref = imp.terminal.borrow_mut();
                                    if let Some(terminal) = terminal_ref.as_mut() {
                                        terminal.feed(&data);
                                        // Snap viewport to bottom so new output is
                                        // always visible.
                                        terminal.scroll_viewport_bottom();
                                        let responses = terminal.drain_write_pty();
                                        for response in responses {
                                            if !response.is_empty() {
                                                if let Err(e) = tx.send(response) {
                                                    log::warn!(
                                                        "failed to send write-PTY response: {e}"
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }

                                // Request a redraw.
                                {
                                    let da_ref = imp.drawing_area.borrow();
                                    if let Some(da) = da_ref.as_ref() {
                                        da.queue_draw();
                                    }
                                }
                            });
                        }
                        Err(e) => {
                            log::warn!("PTY read error: {e}");
                            break;
                        }
                    }
                }
                log::debug!("PTY read task exiting");
            });

            // --- Create the inner DrawingArea ---
            let da = gtk4::DrawingArea::new();
            da.set_hexpand(true);
            da.set_vexpand(true);
            da.set_parent(&*widget);

            // --- Draw function ---
            // We need a weak reference to the widget to access imp fields
            // from inside the draw closure.
            let weak_widget = widget.downgrade();
            da.set_draw_func(move |da, cr, width, height| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                let mut terminal_ref = imp.terminal.borrow_mut();
                let Some(terminal) = terminal_ref.as_mut() else {
                    return;
                };

                // Lazily create the renderer on first draw (needs PangoContext).
                let mut renderer_ref = imp.renderer.borrow_mut();
                if renderer_ref.is_none() {
                    let pango_ctx = da.pango_context();
                    *renderer_ref = Some(TerminalRenderer::new(&pango_ctx, "Monospace", 11.0));
                    log::debug!("renderer created lazily on first draw");
                }
                let Some(renderer) = renderer_ref.as_ref() else {
                    return;
                };

                // Read cursor BEFORE screen to avoid aliasing issues with
                // the internal UnsafeCell cache.
                let (cursor_row, cursor_col) = terminal.cursor();
                let cursor_visible = terminal.cursor_visible();
                let screen = terminal.screen();

                // Build selection range from the widget's selection state.
                let selection = {
                    let start = imp.selection_start.borrow();
                    let end = imp.selection_end.borrow();
                    match (*start, *end) {
                        (Some(s), Some(e)) => Some((s, e)),
                        _ => None,
                    }
                };

                // Read hovered URL state for underline rendering.
                let hovered_url = {
                    let hovered = imp.hovered_url.borrow();
                    hovered.as_ref().map(|h| (h.row, h.start_col, h.end_col))
                };

                let params = RenderParams {
                    cursor_row,
                    cursor_col,
                    cursor_visible,
                    cursor_style: CursorStyle::Block,
                    width: f64::from(width),
                    height: f64::from(height),
                    selection,
                    hovered_url,
                };

                renderer.render(cr, &da.pango_context(), screen, &params);
            });

            *self.drawing_area.borrow_mut() = Some(da);
            *self.terminal.borrow_mut() = Some(terminal);
            *self.pty_process.borrow_mut() = Some(pty_process);
            *self.pty_write_tx.borrow_mut() = Some(pty_write_tx);
            *self.key_encoder.borrow_mut() = Some(key_encoder);
            *self.runtime.borrow_mut() = Some(runtime);

            // Make this widget focusable so it can receive keyboard events.
            widget.set_focusable(true);
            widget.set_hexpand(true);
            widget.set_vexpand(true);

            self.setup_event_controllers();
        }

        fn dispose(&self) {
            // Drop PTY process first (kills child).
            self.pty_write_tx.borrow_mut().take();
            self.pty_process.borrow_mut().take();

            // Drop runtime (cancels tokio tasks).
            self.runtime.borrow_mut().take();

            // Drop VT state.
            self.key_encoder.borrow_mut().take();
            self.terminal.borrow_mut().take();
            self.renderer.borrow_mut().take();

            // Unparent the DrawingArea.
            if let Some(da) = self.drawing_area.borrow_mut().take() {
                da.unparent();
            }
        }
    }

    impl WidgetImpl for TerminalWidget {}

    impl TerminalWidget {
        /// Convert pixel coordinates to a grid `(row, col)` position.
        ///
        /// Returns `None` if the renderer has not yet been created.
        /// The result is clamped to the terminal grid bounds.
        fn pixel_to_grid(&self, x: f64, y: f64) -> Option<(usize, usize)> {
            let renderer_ref = self.renderer.borrow();
            let renderer = renderer_ref.as_ref()?;
            let terminal_ref = self.terminal.borrow();
            let terminal = terminal_ref.as_ref()?;

            let cw = renderer.cell_width();
            let ch = renderer.cell_height();
            if cw <= 0.0 || ch <= 0.0 {
                return None;
            }

            let max_row = terminal.rows().saturating_sub(1);
            let max_col = terminal.cols().saturating_sub(1);

            let col = (x / cw).max(0.0) as usize;
            let row = (y / ch).max(0.0) as usize;

            Some((row.min(max_row), col.min(max_col)))
        }

        /// Clear the active selection and request a redraw.
        fn clear_selection(&self) {
            let had_selection = self.selection_start.borrow().is_some();
            *self.selection_start.borrow_mut() = None;
            *self.selection_end.borrow_mut() = None;
            if had_selection {
                self.queue_draw();
            }
        }

        /// Request a redraw of the inner drawing area.
        fn queue_draw(&self) {
            let da_ref = self.drawing_area.borrow();
            if let Some(da) = da_ref.as_ref() {
                da.queue_draw();
            }
        }

        /// Copy the currently selected text to the system clipboard.
        ///
        /// Extracts text from the terminal screen across the selection range,
        /// using `is_row_wrapped` to decide whether to insert newlines between
        /// rows. Clears the selection after copying.
        fn copy_selection_to_clipboard(&self, widget: &super::TerminalWidget) {
            let text = {
                let start = self.selection_start.borrow();
                let end = self.selection_end.borrow();
                let (Some(s), Some(e)) = (*start, *end) else {
                    return;
                };

                // Normalize so start <= end (reading order).
                let (start_row, start_col, end_row, end_col) = if (s.0, s.1) <= (e.0, e.1) {
                    (s.0, s.1, e.0, e.1)
                } else {
                    (e.0, e.1, s.0, s.1)
                };

                let terminal_ref = self.terminal.borrow();
                let Some(terminal) = terminal_ref.as_ref() else {
                    return;
                };
                let screen = terminal.screen();

                let num_rows = screen.rows();
                let num_cols = screen.cols();
                let start_row = start_row.min(num_rows.saturating_sub(1));
                let end_row = end_row.min(num_rows.saturating_sub(1));
                let start_col = start_col.min(num_cols.saturating_sub(1));
                let end_col = end_col.min(num_cols.saturating_sub(1));

                let mut result = String::new();
                for row in start_row..=end_row {
                    let (col_begin, col_end) = if start_row == end_row {
                        (start_col, end_col)
                    } else if row == start_row {
                        (start_col, num_cols.saturating_sub(1))
                    } else if row == end_row {
                        (0, end_col)
                    } else {
                        (0, num_cols.saturating_sub(1))
                    };

                    for col in col_begin..=col_end {
                        result.push_str(&screen.cell(row, col).grapheme);
                    }

                    // Trim trailing whitespace from the row.
                    let trimmed = result.trim_end().len();
                    result.truncate(trimmed);

                    // Insert newline between rows unless the row is soft-wrapped.
                    if row < end_row && !screen.is_row_wrapped(row) {
                        result.push('\n');
                    }
                }

                result
            };

            if !text.is_empty() {
                widget.clipboard().set_text(&text);
                log::debug!("copied {} bytes to clipboard", text.len());
            }

            self.clear_selection();
        }

        /// Paste text from the system clipboard into the PTY.
        ///
        /// Reads clipboard text asynchronously and sends it to the PTY
        /// write channel. Uses `SendWeakRef` to safely cross the async
        /// boundary.
        fn paste_from_clipboard(&self, widget: &super::TerminalWidget) {
            let clipboard = widget.clipboard();
            let weak: glib::SendWeakRef<super::TerminalWidget> =
                glib::SendWeakRef::from(widget.downgrade());
            clipboard.read_text_async(gio::Cancellable::NONE, move |result| {
                let text = match result {
                    Ok(Some(text)) => text,
                    Ok(None) => {
                        log::trace!("clipboard is empty");
                        return;
                    }
                    Err(e) => {
                        log::warn!("clipboard read failed: {e}");
                        return;
                    }
                };

                let Some(widget) = weak.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                let bytes = text.as_bytes().to_vec();
                let tx_ref = imp.pty_write_tx.borrow();
                if let Some(tx) = tx_ref.as_ref() {
                    if let Err(e) = tx.send(bytes) {
                        log::warn!("failed to send paste data to PTY: {e}");
                    }
                }
            });
        }

        /// Attaches event controllers for keyboard, scroll, drag, and motion.
        fn setup_event_controllers(&self) {
            let widget = self.obj();

            // --- Keyboard input ---
            let key_controller = gtk4::EventControllerKey::new();
            let weak_widget = widget.downgrade();
            key_controller.connect_key_pressed(move |_ctrl, keyval, _keycode, state| {
                let Some(widget) = weak_widget.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let imp = widget.imp();

                let ctrl_shift = state.contains(gdk4::ModifierType::CONTROL_MASK)
                    && state.contains(gdk4::ModifierType::SHIFT_MASK);

                // --- Ctrl+Shift+C: copy selection to clipboard ---
                if ctrl_shift && keyval == gdk4::Key::C {
                    imp.copy_selection_to_clipboard(&widget);
                    return glib::Propagation::Stop;
                }

                // --- Ctrl+Shift+V: paste from clipboard ---
                if ctrl_shift && keyval == gdk4::Key::V {
                    imp.paste_from_clipboard(&widget);
                    return glib::Propagation::Stop;
                }

                // Any other keypress clears the active selection.
                imp.clear_selection();

                // Map GDK keyval to tililix_vt Key.
                let (key, text) = map_gdk_key(keyval);

                // Map GDK modifiers.
                let modifiers = map_gdk_modifiers(state);

                let mut terminal_ref = imp.terminal.borrow_mut();
                let mut encoder_ref = imp.key_encoder.borrow_mut();

                let Some(terminal) = terminal_ref.as_mut() else {
                    return glib::Propagation::Proceed;
                };
                let Some(encoder) = encoder_ref.as_mut() else {
                    return glib::Propagation::Proceed;
                };

                // Sync encoder from terminal state (cursor key mode, kitty, etc.).
                encoder.sync_from_terminal(terminal);

                // Snap viewport to bottom on any keypress so the user sees
                // the live output while typing.
                terminal.scroll_viewport_bottom();

                match encoder.encode(key, KeyAction::Press, modifiers, text.as_deref()) {
                    Ok(bytes) if !bytes.is_empty() => {
                        if let Some(tx) = imp.pty_write_tx.borrow().as_ref() {
                            if let Err(e) = tx.send(bytes) {
                                log::warn!("failed to send key bytes to PTY: {e}");
                            }
                        }
                    }
                    Ok(_) => {
                        // Key produced no output (e.g. bare modifier).
                        log::trace!("key produced no output: {keyval:?}");
                    }
                    Err(e) => {
                        log::warn!("key encoding failed: {e}");
                    }
                }

                glib::Propagation::Stop
            });
            widget.add_controller(key_controller);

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
                        let renderer_ref = imp.renderer.borrow();
                        let Some(renderer) = renderer_ref.as_ref() else {
                            return;
                        };
                        renderer.grid_size(f64::from(width), f64::from(height))
                    };

                    let (rows, cols) = grid_size;
                    if rows == 0 || cols == 0 {
                        return;
                    }

                    log::debug!("resize: {}x{} px -> {}x{} cells", width, height, cols, rows);

                    // Resize the VT terminal.
                    if let Some(terminal) = imp.terminal.borrow_mut().as_mut() {
                        terminal.resize(rows, cols);
                    }

                    // Resize the PTY (sends SIGWINCH to child).
                    let resize_result = {
                        let pty_ref = imp.pty_process.borrow();
                        pty_ref
                            .as_ref()
                            .map(|pty| pty.resize(cols as u16, rows as u16))
                    };
                    if let Some(Err(e)) = resize_result {
                        log::warn!("PTY resize failed: {e}");
                    }
                });
            }

            // --- Scroll (vertical only) ---
            let scroll_controller =
                gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
            let weak_widget = widget.downgrade();
            scroll_controller.connect_scroll(move |_ctrl, _dx, dy| {
                let Some(widget) = weak_widget.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let imp = widget.imp();

                // Compute scroll delta: negative dy (scroll up) yields
                // negative delta (back into history); positive dy (scroll
                // down) yields positive delta (toward bottom).
                let delta = (dy * SCROLL_LINES) as isize;

                {
                    let mut terminal_ref = imp.terminal.borrow_mut();
                    if let Some(terminal) = terminal_ref.as_mut() {
                        terminal.scroll_viewport_delta(delta);
                    }
                }

                {
                    let da_ref = imp.drawing_area.borrow();
                    if let Some(da) = da_ref.as_ref() {
                        da.queue_draw();
                    }
                }

                glib::Propagation::Stop
            });
            widget.add_controller(scroll_controller);

            // --- Mouse click (Ctrl+Click URL open) ---
            let click_gesture = gtk4::GestureClick::new();
            let weak_widget = widget.downgrade();
            click_gesture.connect_pressed(move |gesture, _n_press, _x, _y| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };

                // Check for Ctrl modifier via the current event.
                let ctrl_held = gesture
                    .current_event()
                    .map(|ev| {
                        ev.modifier_state()
                            .contains(gdk4::ModifierType::CONTROL_MASK)
                    })
                    .unwrap_or(false);

                if ctrl_held {
                    let imp = widget.imp();
                    let hovered = imp.hovered_url.borrow();
                    if let Some(hovered) = hovered.as_ref() {
                        let url = &hovered.url;

                        // SECURITY: only open URLs with whitelisted schemes.
                        let scheme_ok = SAFE_SCHEMES
                            .iter()
                            .any(|s| url.to_lowercase().starts_with(s));

                        if scheme_ok {
                            log::info!("opening URL: {url}");
                            match std::process::Command::new("xdg-open").arg(url).spawn() {
                                Ok(_) => {}
                                Err(e) => log::warn!("failed to open URL with xdg-open: {e}"),
                            }
                        } else {
                            log::warn!("refusing to open URL with disallowed scheme: {url}");
                        }
                    }
                }
            });
            widget.add_controller(click_gesture);

            // --- Mouse drag (text selection) ---
            let drag_gesture = gtk4::GestureDrag::new();
            drag_gesture.set_button(gdk4::BUTTON_PRIMARY);

            let weak_drag_begin = widget.downgrade();
            drag_gesture.connect_drag_begin(move |_gesture, x, y| {
                let Some(widget) = weak_drag_begin.upgrade() else {
                    return;
                };
                widget.grab_focus();
                let imp = widget.imp();
                if let Some(pos) = imp.pixel_to_grid(x, y) {
                    *imp.selection_start.borrow_mut() = Some(pos);
                    *imp.selection_end.borrow_mut() = None;
                    imp.queue_draw();
                }
            });

            let weak_drag_update = widget.downgrade();
            drag_gesture.connect_drag_update(move |gesture, offset_x, offset_y| {
                let Some(widget) = weak_drag_update.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                let Some((start_x, start_y)) = gesture.start_point() else {
                    return;
                };
                let new_x = start_x + offset_x;
                let new_y = start_y + offset_y;
                if let Some(pos) = imp.pixel_to_grid(new_x, new_y) {
                    *imp.selection_end.borrow_mut() = Some(pos);
                    imp.queue_draw();
                }
            });

            let weak_drag_end = widget.downgrade();
            drag_gesture.connect_drag_end(move |gesture, offset_x, offset_y| {
                let Some(widget) = weak_drag_end.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                let Some((start_x, start_y)) = gesture.start_point() else {
                    return;
                };
                let new_x = start_x + offset_x;
                let new_y = start_y + offset_y;
                if let Some(pos) = imp.pixel_to_grid(new_x, new_y) {
                    *imp.selection_end.borrow_mut() = Some(pos);
                    imp.queue_draw();
                }
            });

            widget.add_controller(drag_gesture);

            // --- Mouse motion (URL hover tracking) ---
            let motion_controller = gtk4::EventControllerMotion::new();
            let weak_widget = widget.downgrade();
            motion_controller.connect_motion(move |_ctrl, x, y| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                imp.update_hovered_url(x, y);
            });
            widget.add_controller(motion_controller);
        }
    }

    /// Extract the text content of a single screen row.
    ///
    /// Concatenates each cell's grapheme across all columns and trims trailing
    /// whitespace. Each cell contributes exactly one character position, so the
    /// byte offset of column `c` equals the sum of grapheme byte lengths for
    /// columns `0..c`.
    fn extract_row_text(screen: &Screen, row: usize) -> String {
        let cells = screen.row(row);
        let mut text = String::with_capacity(cells.len());
        for cell in cells {
            text.push_str(&cell.grapheme);
        }
        text.trim_end().to_string()
    }

    impl TerminalWidget {
        /// Update the hovered URL state based on the current mouse position.
        ///
        /// Converts pixel coordinates to grid coordinates, extracts the row
        /// text, runs URL detection, and checks whether the cursor column
        /// falls within any detected URL. Updates the `hovered_url` field
        /// and the mouse cursor accordingly.
        fn update_hovered_url(&self, x: f64, y: f64) {
            let widget = self.obj();

            // Read cell dimensions from the renderer.
            let cell_dims = {
                let renderer_ref = self.renderer.borrow();
                renderer_ref
                    .as_ref()
                    .map(|r| (r.cell_width(), r.cell_height()))
            };
            let Some((cw, ch)) = cell_dims else {
                return;
            };
            if cw <= 0.0 || ch <= 0.0 {
                return;
            }

            let grid_row = (y / ch) as usize;
            let grid_col = (x / cw) as usize;

            // Extract the row text and detect URLs.
            let found_url = {
                let terminal_ref = self.terminal.borrow();
                let Some(terminal) = terminal_ref.as_ref() else {
                    return;
                };
                let screen = terminal.screen();
                if grid_row >= screen.rows() {
                    None
                } else {
                    let row_text = extract_row_text(screen, grid_row);
                    let urls = url_detector::detect_urls(&row_text);

                    // Find the URL whose byte range covers the cursor column.
                    // Each cell's grapheme contributes its byte length, so we
                    // convert byte offsets to column indices.
                    let cells = screen.row(grid_row);
                    urls.into_iter().find_map(|url_match| {
                        let start_col = byte_offset_to_col(cells, url_match.start);
                        let end_col = byte_offset_to_col(cells, url_match.end);
                        if grid_col >= start_col && grid_col < end_col {
                            Some(HoveredUrl {
                                row: grid_row,
                                start_col,
                                end_col,
                                url: url_match.url,
                            })
                        } else {
                            None
                        }
                    })
                }
            };

            // Update state and cursor, requesting a redraw only when changed.
            let changed = {
                let mut hovered = self.hovered_url.borrow_mut();
                let previously_hovered = hovered.is_some();
                let now_hovered = found_url.is_some();
                *hovered = found_url;
                previously_hovered || now_hovered
            };

            // Always set cursor appropriately.
            if self.hovered_url.borrow().is_some() {
                widget.set_cursor_from_name(Some("pointer"));
            } else {
                widget.set_cursor_from_name(None::<&str>);
            }

            if changed {
                let da_ref = self.drawing_area.borrow();
                if let Some(da) = da_ref.as_ref() {
                    da.queue_draw();
                }
            }
        }
    }

    /// Convert a byte offset in a row's text to a column index.
    ///
    /// Walks the cells' graphemes, summing byte lengths until the target
    /// byte offset is reached. Returns the column index.
    fn byte_offset_to_col(cells: &[tililix_vt::Cell], byte_offset: usize) -> usize {
        let mut bytes = 0;
        for (col, cell) in cells.iter().enumerate() {
            if bytes >= byte_offset {
                return col;
            }
            bytes += cell.grapheme.len();
        }
        cells.len()
    }

    /// Maps a GDK keyval to a `tililix_vt::Key` and optional text for encoding.
    ///
    /// Returns `(Key, Option<String>)` where the text is the UTF-8 representation
    /// of the key for printable characters.
    fn map_gdk_key(keyval: gdk4::Key) -> (Key, Option<String>) {
        match keyval {
            gdk4::Key::Return => (Key::Enter, None),
            gdk4::Key::BackSpace => (Key::Backspace, None),
            gdk4::Key::Tab => (Key::Tab, None),
            gdk4::Key::Escape => (Key::Escape, None),
            gdk4::Key::Up => (Key::ArrowUp, None),
            gdk4::Key::Down => (Key::ArrowDown, None),
            gdk4::Key::Left => (Key::ArrowLeft, None),
            gdk4::Key::Right => (Key::ArrowRight, None),
            gdk4::Key::space => (Key::Space, Some(" ".to_string())),
            other => {
                // Try to get the unicode character for this keyval.
                if let Some(ch) = other.to_unicode() {
                    if ch.is_ascii_alphabetic() {
                        let text = ch.to_string();
                        (Key::Letter(ch), Some(text))
                    } else if !ch.is_control() {
                        // Printable non-letter character: use Raw with its codepoint.
                        let text = ch.to_string();
                        (Key::Raw(ch as i32), Some(text))
                    } else {
                        // Control character without a specific mapping.
                        (Key::Raw(other.into_glib() as i32), None)
                    }
                } else {
                    // Non-printable key with no unicode (function keys, modifiers, etc.).
                    (Key::Raw(other.into_glib() as i32), None)
                }
            }
        }
    }

    /// Maps GDK modifier flags to `tililix_vt::Modifiers`.
    fn map_gdk_modifiers(state: gdk4::ModifierType) -> Modifiers {
        Modifiers {
            shift: state.contains(gdk4::ModifierType::SHIFT_MASK),
            ctrl: state.contains(gdk4::ModifierType::CONTROL_MASK),
            alt: state.contains(gdk4::ModifierType::ALT_MASK),
            super_key: state.contains(gdk4::ModifierType::SUPER_MASK),
        }
    }
}

use glib::Object;

glib::wrapper! {
    /// Terminal drawing surface widget.
    ///
    /// A focusable custom widget backed by a [`gtk4::DrawingArea`] that
    /// wires together a PTY process, a libghostty-vt terminal engine,
    /// and a Pango/Cairo renderer. Keyboard input is encoded and sent
    /// to the shell; PTY output is parsed by the VT engine and rendered
    /// to the drawing surface.
    pub struct TerminalWidget(ObjectSubclass<imp::TerminalWidget>)
        @extends gtk4::Widget;
}

impl TerminalWidget {
    /// Creates a new terminal widget with a PTY-backed terminal surface.
    pub fn new() -> Self {
        Object::builder().build()
    }
}

impl Default for TerminalWidget {
    fn default() -> Self {
        Self::new()
    }
}
