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
    use tililix_vt::{Key, KeyAction, KeyEncoder, Modifiers, Terminal};

    use crate::renderer::{CursorStyle, RenderParams, TerminalRenderer};

    /// Initial terminal rows.
    const INITIAL_ROWS: usize = 24;
    /// Initial terminal columns.
    const INITIAL_COLS: usize = 80;
    /// Number of lines to scroll per mouse wheel tick.
    const SCROLL_LINES: f64 = 3.0;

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

                let params = RenderParams {
                    cursor_row,
                    cursor_col,
                    cursor_visible,
                    cursor_style: CursorStyle::Block,
                    width: f64::from(width),
                    height: f64::from(height),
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
        /// Attaches event controllers for keyboard, scroll, click, and motion.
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

            // --- Mouse click (grab focus on press) ---
            let click_gesture = gtk4::GestureClick::new();
            let widget_ref = widget.clone();
            click_gesture.connect_pressed(move |_gesture, _n_press, _x, _y| {
                log::trace!("click event -- grabbing focus");
                widget_ref.grab_focus();
            });
            widget.add_controller(click_gesture);

            // --- Mouse motion (hover tracking) ---
            let motion_controller = gtk4::EventControllerMotion::new();
            motion_controller.connect_motion(|_ctrl, _x, _y| {
                log::trace!("motion event");
            });
            widget.add_controller(motion_controller);
        }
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
