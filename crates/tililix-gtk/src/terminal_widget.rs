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
    use std::cell::RefCell as StdRefCell;
    use std::cell::{Cell, RefCell};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};

    use glib::subclass::prelude::*;
    use glib::subclass::Signal;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;

    use tililix_pty::PtyProcess;
    use tililix_vt::{
        enable_kitty_graphics, install_png_decoder, PlacementIterator, Screen, Terminal,
    };

    use crate::input::GhosttyInput;
    use tililix_core::CursorStyle;

    use crate::renderer::{RenderParams, TerminalRenderer};
    use crate::url_detector;

    thread_local! {
        /// What the next terminal's child runs and the pane number exported to
        /// it, consumed by `constructed()`. Set by `TabWidget::create_terminal`.
        pub(crate) static PENDING_LAUNCH: StdRefCell<Option<(tililix_pty::Launch, Option<u32>)>> = const { StdRefCell::new(None) };
        /// Profile font family, consumed by `constructed()`.
        pub(crate) static PROFILE_FONT_FAMILY: StdRefCell<Option<String>> = const { StdRefCell::new(None) };
        /// Profile font size, consumed by `constructed()`.
        pub(crate) static PROFILE_FONT_SIZE: StdRefCell<Option<f64>> = const { StdRefCell::new(None) };
        /// Profile cursor style, consumed by `constructed()`.
        pub(crate) static PROFILE_CURSOR_STYLE: StdRefCell<Option<CursorStyle>> = const { StdRefCell::new(None) };
        /// Profile scrollback lines, consumed by `constructed()`.
        pub(crate) static PROFILE_SCROLLBACK: StdRefCell<Option<usize>> = const { StdRefCell::new(None) };
    }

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

    /// A grid position as `(row, col)`.
    type GridPos = (usize, usize);

    /// A selection range as `(start, end)` grid positions.
    type SelectionRange = (GridPos, GridPos);

    /// Granularity of the active selection drag.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum SelectionGranularity {
        Char,
        Word,
        Line,
    }

    /// Test whether a character is a "word" character for double-click selection.
    ///
    /// Matches VTE/Tilix behavior: alphanumeric characters plus the default
    /// `word_char_exceptions` set (`-#%&+,./=?@\_~·`) are word characters.
    /// Everything else (whitespace, brackets, quotes, pipe, etc.) is a
    /// word boundary.
    fn is_word_char(c: char) -> bool {
        c.is_alphanumeric() || "-#%&+,./=?@\\_~·".contains(c)
    }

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
        pub(super) drawing_area: RefCell<Option<gtk4::DrawingArea>>,
        /// The libghostty-vt terminal state machine.
        pub(super) terminal: RefCell<Option<Terminal>>,
        /// The Pango/Cairo renderer (created lazily on first draw).
        pub(super) renderer: RefCell<Option<TerminalRenderer>>,
        /// The PTY process handle (for resize and lifetime).
        pub(super) pty_process: RefCell<Option<PtyProcess>>,
        /// Sender for keyboard bytes destined for the PTY.
        pub(super) pty_write_tx: RefCell<Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>>,
        /// Input encoder for translating GDK key/mouse events to VT sequences.
        input: RefCell<Option<GhosttyInput>>,
        /// Handle to the shared tokio runtime for spawning PTY I/O tasks.
        runtime_handle: tokio::runtime::Handle,
        /// Abort handles for PTY tasks spawned on the shared runtime.
        ///
        /// Aborted in `dispose()` to stop I/O tasks when the terminal closes.
        abort_handles: RefCell<Vec<tokio::task::AbortHandle>>,
        /// Grid position `(row, col)` where the current drag selection began.
        selection_start: RefCell<Option<(usize, usize)>>,
        /// Grid position `(row, col)` where the current drag selection ends.
        selection_end: RefCell<Option<(usize, usize)>>,
        /// URL currently under the mouse cursor, if any.
        hovered_url: RefCell<Option<HoveredUrl>>,
        /// Reusable placement iterator for Kitty graphics rendering.
        placement_iter: RefCell<Option<PlacementIterator>>,
        /// Whether the cursor is currently in the visible phase of its blink cycle.
        cursor_blink_visible: Cell<bool>,
        /// Source ID for the cursor blink timer, if active.
        cursor_blink_source: RefCell<Option<glib::SourceId>>,
        /// Timestamp of the last keypress, used to suppress cursor blink during typing.
        last_keypress_time: Cell<Option<std::time::Instant>>,
        /// True while the primary button is held and a selection drag is active.
        is_selecting: Cell<bool>,
        /// Set by a primary press that only moved the focus here, so its
        /// release is swallowed too and the program never sees half a click.
        suppress_primary_release: Cell<bool>,
        /// Selection overlay RGBA in `0..=1`: the pane's accent, set by resync.
        pub(super) selection_color: Cell<(f64, f64, f64, f64)>,
        /// Granularity set at press time (char, word, or line).
        selection_granularity: Cell<SelectionGranularity>,
        /// Timer that auto-scrolls the viewport while dragging a selection
        /// past the top or bottom edge. Speed increases with distance.
        selection_scroll_source: RefCell<Option<glib::SourceId>>,
        /// Cached (direction, distance_rows) for the current auto-scroll.
        /// Only restart the timer when this changes.
        selection_scroll_state: Cell<(isize, usize)>,
        /// Whether the terminal widget currently has keyboard focus.
        has_focus: Cell<bool>,
        /// The most recent OSC title, if any.
        pub(super) current_title: RefCell<String>,
        /// Last known mouse position in pixel coordinates.
        ///
        /// Updated by the motion controller on every mouse move, read by the
        /// scroll handler when mouse tracking is active (the encoder needs
        /// the pointer position to report cell coordinates).
        last_mouse_pos: Cell<(f64, f64)>,
        /// Anchor range for multi-click drag selection.
        ///
        /// When the user double-clicks (word) or triple-clicks (line), the
        /// initial selection range is stored here as `(start, end)`. During
        /// subsequent drag, the selection extends from this anchor to the
        /// word/line under the current pointer position.
        selection_anchor: RefCell<Option<SelectionRange>>,
        /// Pure state machine for the fallback key repeat lifecycle.
        key_repeat: RefCell<tililix_core::KeyRepeatState>,
        /// Source ID for the fallback key repeat timer.
        repeat_source: RefCell<Option<glib::SourceId>>,
        /// Debug-only: file handle for logging PTY writes when TILILIX_PTY_LOG is set.
        #[cfg(debug_assertions)]
        pty_log: RefCell<Option<std::sync::Arc<std::sync::Mutex<std::fs::File>>>>,
        /// Shared buffer for coalescing PTY reads before feeding the terminal.
        ///
        /// The tokio PTY reader appends data here; a single idle callback
        /// drains the buffer, feeds all data in one `terminal.feed()` call,
        /// and queues one redraw. This prevents fast producers (e.g. cmatrix)
        /// from flooding the GTK main loop with hundreds of idle callbacks
        /// per frame.
        pty_buffer: Arc<Mutex<Vec<u8>>>,
        /// Whether an idle callback is already scheduled to drain `pty_buffer`.
        pty_callback_pending: Arc<AtomicBool>,
        /// Config font family for renderer creation on first draw.
        pub(super) config_font_family: RefCell<String>,
        /// Config font size for renderer creation on first draw.
        config_font_size: Cell<f64>,
        /// Config default foreground color for renderer creation on first draw.
        config_fg: Cell<(f64, f64, f64)>,
        /// Config default background color for renderer creation on first draw.
        config_bg: Cell<(f64, f64, f64)>,
        /// Config cursor color for renderer creation on first draw.
        config_cursor_color: Cell<(f64, f64, f64)>,
        /// Cached unfocused text transparency from appearance config.
        pub(super) config_unfocused_text_transparency: Cell<f64>,
        /// Cached unfocused text desaturation from appearance config.
        pub(super) config_unfocused_text_desaturation: Cell<f64>,
        /// GtkAdjustment driving the scrollbar, synced from terminal.scrollbar_state().
        pub(super) scroll_adjustment: gtk4::Adjustment,
        /// True while programmatically updating the adjustment (suppresses value-changed handler).
        is_programmatic_scroll: Cell<bool>,
        /// True while the user is dragging the scrollbar thumb (suppresses programmatic sync).
        pub(super) is_user_dragging: Cell<bool>,
        /// Weak reference to the scrollbar widget for visibility toggling.
        pub(super) scrollbar_widget: RefCell<Option<glib::WeakRef<gtk4::Scrollbar>>>,
        /// Cached color profile for context color harmonization.
        pub(super) scheme_color_profile: RefCell<Option<tililix_core::context::SchemeColorProfile>>,
        /// The colours this pane's scheme asks for, before any context tint.
        /// Kept so the tint can be recomputed, or removed, without the caller
        /// having to re-resolve the profile.
        pub(super) base_colors: RefCell<Option<tililix_core::ColorConfig>>,
        /// The pane's public (CLI / `TILILIX_PANE`) number, fixed at
        /// construction; `None` outside an application.
        pub(super) pane_number: Cell<Option<u32>>,
        /// Bench scanners and frame bookkeeping.
        #[cfg(feature = "bench")]
        pub(super) bench: RefCell<crate::bench::PaneBench>,
    }

    impl Default for TerminalWidget {
        fn default() -> Self {
            Self {
                drawing_area: RefCell::new(None),
                terminal: RefCell::new(None),
                renderer: RefCell::new(None),
                pty_process: RefCell::new(None),
                pty_write_tx: RefCell::new(None),
                input: RefCell::new(None),
                runtime_handle: crate::runtime::shared_runtime().handle().clone(),
                abort_handles: RefCell::new(Vec::new()),
                selection_start: RefCell::new(None),
                selection_end: RefCell::new(None),
                hovered_url: RefCell::new(None),
                placement_iter: RefCell::new(None),
                cursor_blink_visible: Cell::new(true),
                cursor_blink_source: RefCell::new(None),
                last_keypress_time: Cell::new(None),
                is_selecting: Cell::new(false),
                suppress_primary_release: Cell::new(false),
                selection_color: Cell::new(crate::renderer::DEFAULT_SELECTION_COLOR),
                selection_granularity: Cell::new(SelectionGranularity::Char),
                selection_scroll_source: RefCell::new(None),
                selection_scroll_state: Cell::new((0, 0)),
                has_focus: Cell::new(false),
                current_title: RefCell::new(String::new()),
                last_mouse_pos: Cell::new((0.0, 0.0)),
                selection_anchor: RefCell::new(None),
                key_repeat: RefCell::new(tililix_core::KeyRepeatState::new()),
                repeat_source: RefCell::new(None),
                #[cfg(debug_assertions)]
                pty_log: RefCell::new(None),
                pty_buffer: Arc::new(Mutex::new(Vec::new())),
                pty_callback_pending: Arc::new(AtomicBool::new(false)),
                config_font_family: RefCell::new("monospace".to_string()),
                config_font_size: Cell::new(12.0),
                config_fg: Cell::new((1.0, 1.0, 1.0)),
                config_bg: Cell::new((0.0, 0.0, 0.0)),
                config_cursor_color: Cell::new((1.0, 1.0, 1.0)),
                config_unfocused_text_transparency: Cell::new(0.2),
                config_unfocused_text_desaturation: Cell::new(0.1),
                scroll_adjustment: gtk4::Adjustment::new(0.0, 0.0, 0.0, 1.0, 0.0, 0.0),
                is_programmatic_scroll: Cell::new(false),
                is_user_dragging: Cell::new(false),
                scrollbar_widget: RefCell::new(None),
                scheme_color_profile: RefCell::new(None),
                base_colors: RefCell::new(None),
                pane_number: Cell::new(None),
                #[cfg(feature = "bench")]
                bench: RefCell::default(),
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
            klass.set_accessible_role(gtk4::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for TerminalWidget {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    Signal::builder("shell-exited").build(),
                    Signal::builder("title-changed")
                        .param_types([String::static_type()])
                        .build(),
                    Signal::builder("context-menu-requested")
                        .param_types([f64::static_type(), f64::static_type()])
                        .build(),
                    Signal::builder("bell").build(),
                    Signal::builder("desktop-notification")
                        .param_types([String::static_type(), String::static_type()])
                        .build(),
                    Signal::builder("progress")
                        .param_types([u8::static_type(), i32::static_type()])
                        .build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();

            #[cfg(debug_assertions)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                if let Ok(path) = std::env::var("TILILIX_PTY_LOG") {
                    match std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .mode(0o600)
                        .open(&path)
                    {
                        Ok(file) => {
                            *self.pty_log.borrow_mut() =
                                Some(std::sync::Arc::new(std::sync::Mutex::new(file)));
                        }
                        Err(e) => {
                            log::warn!("TILILIX_PTY_LOG: failed to open {path}: {e}");
                        }
                    }
                }
            }

            let widget = self.obj();

            // --- Shared tokio runtime handle for async PTY I/O ---
            let handle = self.runtime_handle.clone();

            // --- Install the PNG decoder (process-global, once) ---
            use std::sync::Once;
            static PNG_DECODER_INIT: Once = Once::new();
            PNG_DECODER_INIT.call_once(|| {
                install_png_decoder();
            });

            // Read per-profile overrides seeded by create_terminal().
            let defaults = tililix_core::Profile::default();
            let font_family = PROFILE_FONT_FAMILY
                .with(|s| s.borrow_mut().take())
                .unwrap_or(defaults.font_family.clone());
            let font_size = PROFILE_FONT_SIZE
                .with(|s| s.borrow_mut().take())
                .unwrap_or(defaults.font_size);
            let cursor_style = PROFILE_CURSOR_STYLE
                .with(|s| s.borrow_mut().take())
                .unwrap_or(defaults.cursor_style);
            let scrollback = PROFILE_SCROLLBACK
                .with(|s| s.borrow_mut().take())
                .unwrap_or(defaults.scrollback_lines);

            // Store font values for the lazy renderer creation.
            // Colors are transient — overwritten by apply_profile_scheme
            // in create_terminal before any frame renders.
            *self.config_font_family.borrow_mut() = font_family;
            self.config_font_size.set(font_size);

            // --- Create the VT terminal ---
            let mut terminal = Terminal::new(INITIAL_ROWS, INITIAL_COLS, scrollback)
                .expect("libghostty-vt terminal creation should succeed");

            // Enable Kitty graphics: 64 MiB storage, all transmission mediums.
            if let Err(e) = enable_kitty_graphics(&terminal, 64 * 1024 * 1024) {
                log::warn!("Kitty graphics left disabled: {e}");
            }

            // Set cursor style from profile (DECSCUSR escape).
            let cursor_escape = format!("\x1b[{} q", cursor_style.decscusr_param());
            terminal.feed(cursor_escape.as_bytes());

            // VT color overrides are set by apply_profile_scheme in
            // create_terminal, which always runs before the first frame.

            // --- Create the placement iterator for Kitty graphics rendering ---
            *self.placement_iter.borrow_mut() = PlacementIterator::new().ok();

            // --- Create the input encoder ---
            let input = GhosttyInput::new();

            // --- Spawn the PTY ---
            // Enter the tokio runtime context so AsyncFd registration works.
            let _guard = handle.enter();
            let (launch, pane_number) = PENDING_LAUNCH
                .with(|s| s.borrow_mut().take())
                .expect("create_terminal seeds the launch before TerminalWidget::new");
            self.pane_number.set(pane_number);
            if let Some(title) = launch.title() {
                *self.current_title.borrow_mut() = title;
            }
            let env = tililix_core::child_env::child_env(std::env::vars_os(), pane_number);
            let (pty_process, pty_reader, pty_writer) = tililix_pty::spawn_pty(
                &launch,
                &env,
                INITIAL_COLS as u16,
                INITIAL_ROWS as u16,
                0,
                0,
            )
            .expect("PTY spawn should succeed");
            log::info!("PTY spawned, child PID = {}", pty_process.child_pid());

            // --- Channel: keyboard → PTY writer task ---
            let (pty_write_tx, mut pty_write_rx) =
                tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();

            // Spawn the PTY write task.
            #[cfg(feature = "bench")]
            let bench_pane = pane_number.unwrap_or(0);
            let write_task = handle.spawn(async move {
                while let Some(data) = pty_write_rx.recv().await {
                    if let Err(e) = pty_writer.write_all(&data).await {
                        log::warn!("PTY write error: {e}");
                        break;
                    }
                    #[cfg(feature = "bench")]
                    crate::bench::pty_written(bench_pane, &data);
                }
                log::debug!("PTY write task exiting");
            });
            self.abort_handles
                .borrow_mut()
                .push(write_task.abort_handle());

            // --- PTY reader task: reads output and dispatches to GTK main thread ---
            // Uses a shared buffer so that multiple PTY reads are coalesced
            // into a single idle callback. Fast producers (cmatrix, cat bigfile)
            // no longer flood the main loop with hundreds of callbacks per frame.
            let weak_for_reader: glib::SendWeakRef<super::TerminalWidget> =
                glib::SendWeakRef::from(widget.downgrade());
            let pty_buffer = self.pty_buffer.clone();
            let pty_pending = self.pty_callback_pending.clone();
            let weak_for_eof: glib::SendWeakRef<super::TerminalWidget> =
                glib::SendWeakRef::from(widget.downgrade());
            let read_task = handle.spawn(async move {
                let mut buf = [0u8; 8192];
                loop {
                    match pty_reader.read(&mut buf).await {
                        Ok(0) => {
                            log::debug!("PTY reader: EOF");
                            break;
                        }
                        Ok(n) => {
                            // Append data to the shared buffer.
                            {
                                let mut locked =
                                    pty_buffer.lock().unwrap_or_else(|e| e.into_inner());
                                locked.extend_from_slice(&buf[..n]);
                            }

                            // Schedule exactly one callback to drain the buffer.
                            // Uses a zero-duration timeout (DEFAULT priority) instead
                            // of idle_add_once (DEFAULT_IDLE) so PTY output is not
                            // starved by rapid key events during typing.
                            if !pty_pending.swap(true, Ordering::AcqRel) {
                                let weak = weak_for_reader.clone();
                                glib::timeout_add_once(std::time::Duration::ZERO, move || {
                                    let Some(widget) = weak.upgrade() else {
                                        return;
                                    };
                                    let imp = widget.imp();

                                    // Drain all accumulated PTY data in one shot.
                                    let data = {
                                        let mut locked = imp
                                            .pty_buffer
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner());
                                        std::mem::take(&mut *locked)
                                    };
                                    imp.pty_callback_pending.store(false, Ordering::Release);

                                    if data.is_empty() {
                                        return;
                                    }

                                    widget.process_output(&data);

                                    // Sync the scrollbar adjustment so the
                                    // overlay reflects the new viewport.
                                    // Must run after `process_output` has
                                    // released its terminal borrow_mut —
                                    // sync reads terminal via borrow().
                                    imp.sync_adjustment_from_terminal();

                                    let da_ref = imp.drawing_area.borrow();
                                    if let Some(da) = da_ref.as_ref() {
                                        // Refresh cursor shape — mouse tracking
                                        // mode may have changed after feeding.
                                        let is_tracking = imp
                                            .terminal
                                            .borrow()
                                            .as_ref()
                                            .is_some_and(|t| t.is_mouse_tracking());
                                        if is_tracking {
                                            da.set_cursor_from_name(Some("default"));
                                        } else if imp.hovered_url.borrow().is_none() {
                                            da.set_cursor_from_name(Some("text"));
                                        }

                                        da.queue_draw();
                                    }
                                });
                            }
                        }
                        Err(e) => {
                            log::warn!("PTY read error: {e}");
                            break;
                        }
                    }
                }
                log::debug!("PTY read task exiting");

                // Notify parent that this terminal's shell has exited.
                let weak = weak_for_eof.clone();
                glib::idle_add_once(move || {
                    let Some(widget) = weak.upgrade() else {
                        return;
                    };
                    log::info!("shell exited, emitting shell-exited signal");
                    widget.emit_by_name::<()>("shell-exited", &[]);
                });
            });
            self.abort_handles
                .borrow_mut()
                .push(read_task.abort_handle());

            // --- Create the inner DrawingArea ---
            let da = gtk4::DrawingArea::new();
            da.set_cursor_from_name(Some("text"));
            da.set_hexpand(true);
            da.set_vexpand(true);
            da.set_parent(&*widget);

            // Bench: log each painted frame at the end of the frame
            // (after-paint), on whichever frame clock the pane is realized with.
            #[cfg(feature = "bench")]
            {
                let weak = widget.downgrade();
                da.connect_realize(move |da| {
                    let (Some(widget), Some(clock)) = (weak.upgrade(), da.frame_clock()) else {
                        return;
                    };
                    let weak_inner = widget.downgrade();
                    let handler = clock.connect_after_paint(move |clock| {
                        if let Some(widget) = weak_inner.upgrade() {
                            let imp = widget.imp();
                            imp.bench
                                .borrow_mut()
                                .on_after_paint(imp.pane_number.get(), clock);
                        }
                    });
                    widget.imp().bench.borrow_mut().watch_frames(clock, handler);
                });
                let weak = widget.downgrade();
                da.connect_unrealize(move |_| {
                    if let Some(widget) = weak.upgrade() {
                        widget.imp().bench.borrow_mut().unwatch_frames();
                    }
                });
            }

            // --- Draw function ---
            // We need a weak reference to the widget to access imp fields
            // from inside the draw closure.
            let weak_widget = widget.downgrade();
            da.set_draw_func(move |da, cr, width, height| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                #[cfg(feature = "bench")]
                if let Some(clock) = da.frame_clock() {
                    imp.bench.borrow_mut().on_draw(clock.frame_counter());
                }
                let mut terminal_ref = imp.terminal.borrow_mut();
                let Some(terminal) = terminal_ref.as_mut() else {
                    return;
                };

                // Lazily create the renderer on first draw (needs PangoContext).
                // On first creation, synchronize the terminal grid size with
                // the actual window dimensions — connect_resize fires before
                // the renderer exists and silently skips.
                let mut renderer_ref = imp.renderer.borrow_mut();
                let first_draw = renderer_ref.is_none();
                if first_draw {
                    let pango_ctx = da.pango_context();
                    let font_family = imp.config_font_family.borrow();
                    let font_size = imp.config_font_size.get();
                    let mut renderer = TerminalRenderer::new(&pango_ctx, &font_family, font_size);
                    renderer.set_default_colors(
                        imp.config_fg.get(),
                        imp.config_bg.get(),
                        imp.config_cursor_color.get(),
                    );
                    *renderer_ref = Some(renderer);
                    log::debug!("renderer created lazily on first draw");
                }
                let Some(renderer) = renderer_ref.as_mut() else {
                    return;
                };

                if first_draw {
                    // Cell size goes first so any resize below sizes
                    // libghostty's pixel dimensions with the real font.
                    let cell_w = renderer.cell_width() as u32;
                    let cell_h = renderer.cell_height() as u32;
                    terminal.set_cell_size(cell_w, cell_h);
                    let (rows, cols) = renderer.grid_size(f64::from(width), f64::from(height));
                    if rows > 0 && cols > 0 {
                        if let Err(e) = terminal.resize(rows, cols) {
                            log::warn!("first-draw resize to {cols}x{rows} failed: {e}");
                        }
                        let pty_ref = imp.pty_process.borrow();
                        if let Some(pty) = pty_ref.as_ref() {
                            let _ =
                                pty.resize(cols as u16, rows as u16, width as u16, height as u16);
                        }
                    }
                }

                // Read cursor BEFORE screen to avoid aliasing issues with
                // the internal UnsafeCell cache. `None` means the cursor is
                // scrolled out of the viewport (e.g. browsing scrollback), so
                // it must not be drawn — hence `cursor_present` gates below.
                let cursor = terminal.cursor();
                let cursor_present = cursor.is_some();
                let (cursor_row, cursor_col) = cursor.unwrap_or((0, 0));
                let focused = imp.has_focus.get();
                let cursor_blinking = terminal.cursor_blinking();
                let cursor_visible = terminal.cursor_visible();
                let cursor_style = if !focused {
                    // Unfocused: always show a hollow block cursor.
                    CursorStyle::BlockHollow
                } else {
                    match terminal.cursor_style_raw() {
                        tililix_vt::ffi::GHOSTTY_CURSOR_STYLE_BAR => CursorStyle::Bar,
                        tililix_vt::ffi::GHOSTTY_CURSOR_STYLE_UNDERLINE => CursorStyle::Underline,
                        tililix_vt::ffi::GHOSTTY_CURSOR_STYLE_BLOCK_HOLLOW => {
                            CursorStyle::BlockHollow
                        }
                        _ => CursorStyle::Block,
                    }
                };
                let (_total, viewport_top, _len) = terminal.scrollbar_state();
                let screen = terminal.screen();

                // Convert absolute selection to viewport-relative, clipping
                // to the visible region. Hide if entirely off-screen.
                let selection = {
                    let start = imp.selection_start.borrow();
                    let end = imp.selection_end.borrow();
                    let vp = viewport_top as usize;
                    let vp_end = vp + terminal.rows();
                    match (*start, *end) {
                        (Some((sr, sc)), Some((er, ec))) => {
                            // Normalize so s <= e
                            let (sr, sc, er, ec) = if (sr, sc) <= (er, ec) {
                                (sr, sc, er, ec)
                            } else {
                                (er, ec, sr, sc)
                            };
                            // Entirely above or below viewport → no selection
                            if er < vp || sr >= vp_end {
                                None
                            } else {
                                // Clip to viewport bounds
                                let vis_sr = sr.saturating_sub(vp);
                                let vis_er =
                                    er.saturating_sub(vp).min(terminal.rows().saturating_sub(1));
                                let vis_sc = if sr < vp { 0 } else { sc };
                                let vis_ec = if er >= vp_end {
                                    terminal.cols().saturating_sub(1)
                                } else {
                                    ec
                                };
                                Some(((vis_sr, vis_sc), (vis_er, vis_ec)))
                            }
                        }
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
                    cursor_visible: cursor_present
                        && cursor_visible
                        && (!focused || !cursor_blinking || imp.cursor_blink_visible.get()),
                    cursor_style,
                    width: f64::from(width),
                    height: f64::from(height),
                    selection,
                    selection_color: imp.selection_color.get(),
                    hovered_url,
                    viewport_top,
                    text_transparency: if focused {
                        0.0
                    } else {
                        imp.config_unfocused_text_transparency.get()
                    },
                    text_desaturation: if focused {
                        0.0
                    } else {
                        imp.config_unfocused_text_desaturation.get()
                    },
                };

                let placement_iter_ref = imp.placement_iter.borrow();
                renderer.render(
                    cr,
                    &da.pango_context(),
                    screen,
                    &params,
                    terminal,
                    placement_iter_ref.as_ref(),
                );
            });

            *self.drawing_area.borrow_mut() = Some(da);
            *self.terminal.borrow_mut() = Some(terminal);
            *self.pty_process.borrow_mut() = Some(pty_process);
            *self.pty_write_tx.borrow_mut() = Some(pty_write_tx);
            *self.input.borrow_mut() = Some(input);
            // Make this widget focusable so it can receive keyboard events.
            widget.set_focusable(true);
            widget.set_hexpand(true);
            widget.set_vexpand(true);

            self.setup_event_controllers();

            // Start cursor blink timer (default cursor is blinking bar).
            self.start_cursor_blink();

            // The label carries the pane's public number, the one the CLI
            // lists and the shell sees as `TILILIX_PANE`. A pane keeps that
            // number for life (moves between tabs keep the widget), so the
            // label is set once here and never re-indexed.
            let label = super::accessible_label(pane_number);
            widget.update_property(&[gtk4::accessible::Property::Label(&label)]);
        }

        fn dispose(&self) {
            // Stop blink and fallback key repeat timers.
            self.stop_cursor_blink();
            self.cancel_repeat_timer();

            // Drop PTY process first (kills child).
            self.pty_write_tx.borrow_mut().take();
            self.pty_process.borrow_mut().take();

            // Abort PTY I/O tasks on the shared runtime.
            for handle in self.abort_handles.borrow().iter() {
                handle.abort();
            }
            self.abort_handles.borrow_mut().clear();

            // Drop VT state.
            self.input.borrow_mut().take();
            self.terminal.borrow_mut().take();
            self.renderer.borrow_mut().take();

            // Unparent the DrawingArea.
            if let Some(da) = self.drawing_area.borrow_mut().take() {
                da.unparent();
            }
        }
    }

    impl WidgetImpl for TerminalWidget {
        fn measure(&self, orientation: gtk4::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let min = 80;
            let nat = match orientation {
                gtk4::Orientation::Horizontal => 800,
                gtk4::Orientation::Vertical => 600,
                _ => 400,
            };
            (min, nat, -1, -1)
        }
    }

    impl TerminalWidget {
        /// Current viewport offset in rows (0 = at bottom / no scrollback visible).
        fn viewport_offset(&self) -> usize {
            let terminal_ref = self.terminal.borrow();
            let Some(terminal) = terminal_ref.as_ref() else {
                return 0;
            };
            let (_total, offset, _len) = terminal.scrollbar_state();
            offset as usize
        }

        /// Convert pixel coordinates to an **absolute** grid position
        /// `(absolute_row, col)` where `absolute_row = viewport_offset + viewport_row`.
        ///
        /// Returns `None` if the renderer has not yet been created.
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
            let viewport_row = (y / ch).max(0.0) as usize;
            let (_total, offset, _len) = terminal.scrollbar_state();
            let abs_row = offset as usize + viewport_row.min(max_row);

            Some((abs_row, col.min(max_col)))
        }

        /// Start or restart the cursor blink timer.
        ///
        /// Removes any existing timer, resets the visible phase to `true`,
        /// and installs a 750ms repeating timer that toggles visibility.
        /// The timer suppresses toggles while the user is actively typing
        /// (checked via `last_keypress_time`).
        fn start_cursor_blink(&self) {
            self.stop_cursor_blink();
            self.cursor_blink_visible.set(true);

            let weak = self.obj().downgrade();
            let blink_interval = std::time::Duration::from_millis(750);
            let source_id = glib::timeout_add_local(blink_interval, move || {
                let Some(widget) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let imp = widget.imp();
                if let Some(last) = imp.last_keypress_time.get() {
                    if last.elapsed() < blink_interval {
                        return glib::ControlFlow::Continue;
                    }
                }
                imp.cursor_blink_visible
                    .set(!imp.cursor_blink_visible.get());
                imp.queue_draw();
                glib::ControlFlow::Continue
            });
            *self.cursor_blink_source.borrow_mut() = Some(source_id);
        }

        /// Stop the cursor blink timer and make the cursor permanently visible.
        fn stop_cursor_blink(&self) {
            if let Some(source_id) = self.cursor_blink_source.borrow_mut().take() {
                source_id.remove();
            }
            self.cursor_blink_visible.set(true);
        }

        /// Start the fallback key repeat timer with the given bytes.
        ///
        /// GTK4's Wayland backend has a bug where a key release for key A
        /// cancels the repeat timer for key B if B was pressed before A's
        /// release arrived. This fallback timer re-sends the given bytes
        /// if GTK's repeat doesn't fire.
        fn start_key_repeat(&self, bytes: Vec<u8>) {
            self.cancel_repeat_timer();

            let weak = self.obj().downgrade();
            let delay = std::time::Duration::from_millis(500);
            let repeat_bytes = bytes;
            let source_id = glib::timeout_add_local_once(delay, move || {
                let Some(widget) = weak.upgrade() else {
                    return;
                };
                let imp = widget.imp();

                let bytes_for_tick = repeat_bytes;
                let weak_inner = widget.downgrade();
                let rate = std::time::Duration::from_millis(33);
                let source_id = glib::timeout_add_local(rate, move || {
                    let Some(widget) = weak_inner.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let imp = widget.imp();
                    imp.send_pty_bytes(bytes_for_tick.clone());
                    glib::ControlFlow::Continue
                });
                *imp.repeat_source.borrow_mut() = Some(source_id);
            });
            *self.repeat_source.borrow_mut() = Some(source_id);
        }

        /// Cancel the GLib fallback repeat timer source, if running.
        fn cancel_repeat_timer(&self) {
            if let Some(source_id) = self.repeat_source.borrow_mut().take() {
                source_id.remove();
            }
        }

        /// Send bytes to the PTY write channel.
        ///
        /// All PTY write sites (key press, key release, paste, fallback
        /// repeat) route through this method. In debug builds, optionally
        /// logs bytes to the file specified by `TILILIX_PTY_LOG`.
        fn send_pty_bytes(&self, bytes: Vec<u8>) {
            #[cfg(debug_assertions)]
            {
                if let Some(log_file) = self.pty_log.borrow().as_ref() {
                    use std::io::Write;
                    if let Ok(mut f) = log_file.lock() {
                        let _ = f.write_all(&bytes);
                        let _ = f.flush();
                    }
                }
            }
            if let Some(tx) = self.pty_write_tx.borrow().as_ref() {
                if let Err(e) = tx.send(bytes) {
                    log::warn!("failed to send bytes to PTY: {e}");
                }
            }
        }

        /// Return `(screen_size, cell_size)` from the renderer and drawing area.
        fn screen_cell_sizes(&self) -> Option<((u32, u32), (u32, u32))> {
            let renderer_ref = self.renderer.borrow();
            let renderer = renderer_ref.as_ref()?;
            let da_ref = self.drawing_area.borrow();
            let da = da_ref.as_ref()?;
            Some((
                (da.width() as u32, da.height() as u32),
                (renderer.cell_width() as u32, renderer.cell_height() as u32),
            ))
        }

        /// Encode and send a mouse button event to the PTY.
        ///
        /// Returns `true` if mouse tracking is active and the event was
        /// forwarded, `false` otherwise (caller should handle normally).
        fn forward_mouse_button(
            &self,
            gdk_button: u32,
            action: i32,
            x: f64,
            y: f64,
            modifier: gdk4::ModifierType,
        ) -> bool {
            let (is_tracking, raw_handle) = {
                let terminal_ref = self.terminal.borrow();
                match terminal_ref.as_ref() {
                    Some(t) => (t.is_mouse_tracking(), t.raw_handle()),
                    None => return false,
                }
            };
            if !is_tracking {
                return false;
            }

            let Some((screen_size, cell_size)) = self.screen_cell_sizes() else {
                return false;
            };

            let bytes = {
                let mut input_ref = self.input.borrow_mut();
                let Some(input) = input_ref.as_mut() else {
                    return false;
                };
                input.encode_mouse_button(
                    gdk_button,
                    action,
                    (x, y),
                    modifier,
                    raw_handle,
                    screen_size,
                    cell_size,
                )
            };

            if let Some(bytes) = bytes {
                self.send_pty_bytes(bytes);
            }
            true
        }

        /// Encode and send a mouse motion event to the PTY.
        ///
        /// Returns `true` if bytes were produced and sent.
        fn forward_mouse_motion(&self, x: f64, y: f64, modifier: gdk4::ModifierType) -> bool {
            let (is_tracking, raw_handle) = {
                let terminal_ref = self.terminal.borrow();
                match terminal_ref.as_ref() {
                    Some(t) => (t.is_mouse_tracking(), t.raw_handle()),
                    None => return false,
                }
            };
            if !is_tracking {
                return false;
            }

            let Some((screen_size, cell_size)) = self.screen_cell_sizes() else {
                return false;
            };

            let bytes = {
                let mut input_ref = self.input.borrow_mut();
                let Some(input) = input_ref.as_mut() else {
                    return false;
                };
                input.encode_mouse_motion((x, y), modifier, raw_handle, screen_size, cell_size)
            };

            if let Some(bytes) = bytes {
                self.send_pty_bytes(bytes);
            }
            true
        }

        /// Return the word boundaries at an **absolute** `(row, col)` position.
        ///
        /// Converts to viewport-relative internally. Returns absolute positions.
        /// Returns `None` if the terminal or screen is unavailable.
        fn word_bounds_at(&self, abs_row: usize, col: usize) -> Option<SelectionRange> {
            let terminal_ref = self.terminal.borrow();
            let terminal = terminal_ref.as_ref()?;
            let screen = terminal.screen();
            let vp = {
                let (_total, offset, _len) = terminal.scrollbar_state();
                offset as usize
            };
            let vp_row = abs_row.saturating_sub(vp);
            if vp_row >= screen.rows() {
                return None;
            }
            let cells = screen.row(vp_row);
            let num_cols = cells.len();
            let col = col.min(num_cols.saturating_sub(1));

            let char_at = |c: usize| -> char { cells[c].c };

            if !is_word_char(char_at(col)) {
                return Some(((abs_row, col), (abs_row, col)));
            }

            let mut start_col = col;
            while start_col > 0 && is_word_char(char_at(start_col - 1)) {
                start_col -= 1;
            }
            let mut end_col = col;
            while end_col + 1 < num_cols && is_word_char(char_at(end_col + 1)) {
                end_col += 1;
            }

            Some(((abs_row, start_col), (abs_row, end_col)))
        }

        /// Select the word at the given grid position.
        ///
        /// If the cell is empty or whitespace, selects the entire line
        /// instead (matching Tilix/VTE behavior).
        fn select_word(&self, abs_row: usize, col: usize) {
            let vp = self.viewport_offset();
            let vp_row = abs_row.saturating_sub(vp);
            let is_empty = self
                .terminal
                .borrow()
                .as_ref()
                .and_then(|t| {
                    let cells = t.screen().row(vp_row);
                    cells.get(col).map(|cell| cell.c == '\0' || cell.c == ' ')
                })
                .unwrap_or(true);

            if is_empty {
                self.select_line(abs_row);
                return;
            }

            let Some((start, end)) = self.word_bounds_at(abs_row, col) else {
                return;
            };
            *self.selection_start.borrow_mut() = Some(start);
            *self.selection_end.borrow_mut() = Some(end);
            *self.selection_anchor.borrow_mut() = Some((start, end));
            self.queue_draw();
        }

        /// Select the entire line at the given row.
        ///
        /// Stores the anchor for drag extension (triple-click-drag selects
        /// line-by-line).
        fn select_line(&self, abs_row: usize) {
            let terminal_ref = self.terminal.borrow();
            let Some(terminal) = terminal_ref.as_ref() else {
                return;
            };
            let screen = terminal.screen();
            let last_col = screen.cols().saturating_sub(1);
            let start = (abs_row, 0);
            let end = (abs_row, last_col);
            *self.selection_start.borrow_mut() = Some(start);
            *self.selection_end.borrow_mut() = Some(end);
            *self.selection_anchor.borrow_mut() = Some((start, end));
            self.queue_draw();
        }

        /// Extend multi-click selection to the pointer position.
        ///
        /// For double-click-drag, extends word-by-word from the anchor.
        /// For triple-click-drag, extends line-by-line from the anchor.
        fn extend_multiclick_selection(&self, row: usize, col: usize, click_count: i32) {
            let Some((anchor_start, anchor_end)) = *self.selection_anchor.borrow() else {
                return;
            };

            let (cur_start, cur_end) = if click_count >= 3 {
                // Line-wise: full line at the current row.
                let terminal_ref = self.terminal.borrow();
                let Some(terminal) = terminal_ref.as_ref() else {
                    return;
                };
                let last_col = terminal.screen().cols().saturating_sub(1);
                ((row, 0), (row, last_col))
            } else {
                // Word-wise: word boundaries at the current position.
                let Some(bounds) = self.word_bounds_at(row, col) else {
                    return;
                };
                bounds
            };

            // Union the anchor range with the current range.
            let sel_start = anchor_start.min(cur_start);
            let sel_end = anchor_end.max(cur_end);

            *self.selection_start.borrow_mut() = Some(sel_start);
            *self.selection_end.borrow_mut() = Some(sel_end);
            self.queue_draw();
        }

        /// Starts or extends a selection for a primary-button press at `pos`
        /// (absolute `(row, col)`), `n_press` being GTK's click count.
        ///
        /// Shift+press with an anchor keeps that anchor and the current
        /// granularity and moves the free end to `pos`, as in Tilix and
        /// Ghostty; a drag that follows keeps extending. GTK may count a
        /// quick Shift+click after a double-click as a triple-click, so
        /// `n_press` is ignored in that case.
        pub(crate) fn begin_selection(&self, pos: (usize, usize), n_press: i32, shift: bool) {
            self.is_selecting.set(true);
            if shift && self.selection_start.borrow().is_some() {
                self.extend_selection_to(pos.0, pos.1);
                return;
            }
            match n_press {
                1 => {
                    self.clear_selection();
                    *self.selection_start.borrow_mut() = Some(pos);
                    self.selection_granularity.set(SelectionGranularity::Char);
                }
                2 => {
                    self.select_word(pos.0, pos.1);
                    self.selection_granularity.set(SelectionGranularity::Word);
                }
                _ => {
                    self.select_line(pos.0);
                    self.selection_granularity.set(SelectionGranularity::Line);
                }
            }
        }

        /// Moves the selection's free end to `(row, col)`, snapped to the
        /// current granularity.
        fn extend_selection_to(&self, row: usize, col: usize) {
            match self.selection_granularity.get() {
                SelectionGranularity::Char => {
                    *self.selection_end.borrow_mut() = Some((row, col));
                    self.queue_draw();
                }
                SelectionGranularity::Word => self.extend_multiclick_selection(row, col, 2),
                SelectionGranularity::Line => self.extend_multiclick_selection(row, col, 3),
            }
        }

        /// Whether any text is currently selected.
        pub(crate) fn has_selection(&self) -> bool {
            self.selection_start.borrow().is_some() && self.selection_end.borrow().is_some()
        }

        /// Snaps the viewport to the bottom and drops the selection, as any
        /// key that reaches the shell does.
        pub(crate) fn on_typing(&self) {
            if let Some(terminal) = self.terminal.borrow_mut().as_mut() {
                terminal.scroll_viewport_bottom();
            }
            self.sync_adjustment_from_terminal();
            self.clear_selection();
        }

        /// Selects from `start` to `end` (absolute `(row, col)`), as a mouse
        /// drag would.
        #[cfg(test)]
        pub(crate) fn set_selection(&self, start: (usize, usize), end: (usize, usize)) {
            *self.selection_start.borrow_mut() = Some(start);
            *self.selection_end.borrow_mut() = Some(end);
        }

        /// The selection as `(start, end)`, in press order.
        #[cfg(test)]
        pub(crate) fn selection(&self) -> Option<SelectionRange> {
            Some((
                (*self.selection_start.borrow())?,
                (*self.selection_end.borrow())?,
            ))
        }

        /// Clear the active selection and request a redraw.
        fn clear_selection(&self) {
            let had_selection = self.selection_start.borrow().is_some();
            *self.selection_start.borrow_mut() = None;
            *self.selection_end.borrow_mut() = None;
            *self.selection_anchor.borrow_mut() = None;
            if had_selection {
                self.queue_draw();
            }
        }

        /// Stop the selection auto-scroll timer if running.
        fn stop_selection_scroll(&self) {
            if let Some(id) = self.selection_scroll_source.borrow_mut().take() {
                id.remove();
            }
            self.selection_scroll_state.set((0, 0));
        }

        /// Start or update the selection auto-scroll timer.
        ///
        /// Fixed 30ms interval, scroll amount = distance_rows per tick.
        /// Only restarts when direction changes; distance is read live
        /// from `selection_scroll_state` each tick.
        fn start_selection_scroll(&self, direction: isize, distance_rows: usize) {
            let distance_rows = distance_rows.max(1);
            let prev = self.selection_scroll_state.get();
            self.selection_scroll_state.set((direction, distance_rows));

            // Only restart the timer when direction changes.
            if prev.0 == direction && self.selection_scroll_source.borrow().is_some() {
                return;
            }
            self.stop_selection_scroll();
            self.selection_scroll_state.set((direction, distance_rows));

            let weak = self.obj().downgrade();
            let granularity = self.selection_granularity.get();
            let source_id =
                glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
                    let Some(widget) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let imp = widget.imp();
                    if !imp.is_selecting.get() {
                        return glib::ControlFlow::Break;
                    }

                    let (dir, dist) = imp.selection_scroll_state.get();
                    let scroll_amount = (dist as isize).max(1) * dir.signum();

                    let (cols, rows, vp) = {
                        let mut terminal_ref = imp.terminal.borrow_mut();
                        let Some(terminal) = terminal_ref.as_mut() else {
                            return glib::ControlFlow::Break;
                        };
                        terminal.scroll_viewport_delta(scroll_amount);
                        let cols = terminal.cols();
                        let rows = terminal.rows();
                        let (_total, offset, _len) = terminal.scrollbar_state();
                        (cols, rows, offset as usize)
                    };

                    imp.sync_adjustment_from_terminal();
                    imp.extend_selection_to_edge(dir, granularity, vp, rows, cols);
                    imp.queue_draw();
                    glib::ControlFlow::Continue
                });
            *self.selection_scroll_source.borrow_mut() = Some(source_id);
        }

        /// Extend the selection to the viewport edge in the given direction.
        fn extend_selection_to_edge(
            &self,
            direction: isize,
            granularity: SelectionGranularity,
            vp: usize,
            rows: usize,
            cols: usize,
        ) {
            let (edge_row, edge_col) = if direction < 0 {
                (vp, 0)
            } else {
                (vp + rows.saturating_sub(1), cols.saturating_sub(1))
            };
            match granularity {
                SelectionGranularity::Char => {
                    *self.selection_end.borrow_mut() = Some((edge_row, edge_col));
                }
                SelectionGranularity::Word => {
                    self.extend_multiclick_selection(edge_row, edge_col, 2);
                }
                SelectionGranularity::Line => {
                    self.extend_multiclick_selection(edge_row, edge_col, 3);
                }
            }
        }

        /// Request a redraw of the inner drawing area.
        fn queue_draw(&self) {
            let da_ref = self.drawing_area.borrow();
            if let Some(da) = da_ref.as_ref() {
                da.queue_draw();
            }
        }

        /// Syncs the scroll adjustment from the terminal's scrollbar state.
        ///
        /// Skipped when the user is actively dragging the scrollbar thumb.
        /// Brackets the update with `is_programmatic_scroll` to prevent
        /// recursive `value-changed` handling.
        pub(super) fn sync_adjustment_from_terminal(&self) {
            if self.is_user_dragging.get() {
                return;
            }
            let (total, offset, visible_len) = {
                let terminal_ref = self.terminal.borrow();
                let Some(terminal) = terminal_ref.as_ref() else {
                    return;
                };
                terminal.scrollbar_state()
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
        /// the terminal viewport when the user interacts with the scrollbar.
        fn setup_scroll_adjustment(&self) {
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
                let current_offset = {
                    let terminal_ref = imp.terminal.borrow();
                    let Some(terminal) = terminal_ref.as_ref() else {
                        return;
                    };
                    let (_, offset, _) = terminal.scrollbar_state();
                    offset as isize
                };
                let delta = new_value - current_offset;
                if delta != 0 {
                    {
                        let mut terminal_ref = imp.terminal.borrow_mut();
                        if let Some(terminal) = terminal_ref.as_mut() {
                            terminal.scroll_viewport_delta(delta);
                        }
                    }
                    imp.sync_adjustment_from_terminal();
                    imp.queue_draw();
                }
            });
        }

        /// Copy the currently selected text to the system clipboard.
        ///
        /// Extracts text from the terminal screen across the selection range,
        /// using `is_row_wrapped` to decide whether to insert newlines between
        /// rows. The selection is kept, as in Ghostty's default
        /// (`selection-clear-on-copy = false`).
        pub(crate) fn copy_selection_to_clipboard(&self, widget: &super::TerminalWidget) {
            let text = {
                let start = self.selection_start.borrow();
                let end = self.selection_end.borrow();
                let (Some(s), Some(e)) = (*start, *end) else {
                    return;
                };

                // Normalize so start <= end (reading order).
                let (abs_start_row, start_col, abs_end_row, end_col) = if s <= e {
                    (s.0, s.1, e.0, e.1)
                } else {
                    (e.0, e.1, s.0, s.1)
                };

                let terminal_ref = self.terminal.borrow();
                let Some(terminal) = terminal_ref.as_ref() else {
                    return;
                };
                let screen = terminal.screen();

                // Convert absolute rows to viewport-relative for screen access.
                let vp = self.viewport_offset();
                let num_rows = screen.rows();
                let num_cols = screen.cols();
                let start_row = abs_start_row
                    .saturating_sub(vp)
                    .min(num_rows.saturating_sub(1));
                let end_row = abs_end_row
                    .saturating_sub(vp)
                    .min(num_rows.saturating_sub(1));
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
                        screen.cell(row, col).write_grapheme(&mut result);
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
        }

        /// Paste text from the system clipboard into the PTY.
        ///
        /// Sanitizes dangerous control bytes via libghostty-vt, respects
        /// bracketed paste mode (DECSET 2004), and shows a confirmation
        /// dialog when the paste content is unsafe.
        pub(crate) fn paste_from_clipboard(&self, widget: &super::TerminalWidget) {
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

                let bracketed = imp
                    .terminal
                    .borrow()
                    .as_ref()
                    .is_some_and(|t| t.is_bracketed_paste());

                let is_unsafe = if bracketed {
                    tililix_vt::paste::has_end_marker(&text)
                } else {
                    !tililix_vt::paste::is_safe(&text)
                };

                if is_unsafe {
                    Self::show_paste_confirmation(&widget, text.to_string(), bracketed);
                    return;
                }

                if tililix_vt::paste::is_privileged_paste(&text) {
                    let dismissed = widget
                        .ancestor(crate::tab::TabWidget::static_type())
                        .and_downcast_ref::<crate::tab::TabWidget>()
                        .is_some_and(|s| s.imp().sudo_paste_dismissed.get());

                    if !dismissed {
                        Self::show_privileged_paste_confirmation(
                            &widget,
                            text.to_string(),
                            bracketed,
                        );
                        return;
                    }
                }

                let encoded = tililix_vt::paste::encode(&text, bracketed);
                imp.send_pty_bytes(encoded);
            });
        }

        /// Show a confirmation dialog for unsafe paste content.
        fn show_paste_confirmation(widget: &super::TerminalWidget, text: String, bracketed: bool) {
            use libadwaita::prelude::{AdwDialogExt, AlertDialogExt};

            let dialog = libadwaita::AlertDialog::new(
                Some("Confirm Paste"),
                Some("This content may be unsafe to paste. Review it before proceeding."),
            );

            let preview_label = gtk4::Label::new(Some(&text));
            preview_label.set_wrap(true);
            preview_label.set_xalign(0.0);
            preview_label.set_selectable(true);
            preview_label.add_css_class("monospace");
            preview_label.add_css_class("dim-label");

            let scrolled = gtk4::ScrolledWindow::new();
            scrolled.set_child(Some(&preview_label));
            scrolled.set_max_content_height(200);
            scrolled.set_propagate_natural_height(true);
            scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

            let frame = gtk4::Frame::new(None);
            frame.set_child(Some(&scrolled));
            frame.set_margin_start(12);
            frame.set_margin_end(12);
            dialog.set_extra_child(Some(&frame));

            dialog.add_response("cancel", "Cancel");
            dialog.add_response("paste", "Paste");
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            dialog.set_response_appearance("paste", libadwaita::ResponseAppearance::Destructive);

            let weak = widget.downgrade();
            dialog.connect_response(None, move |_, response| {
                if response != "paste" {
                    return;
                }
                let Some(widget) = weak.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                let encoded = tililix_vt::paste::encode(&text, bracketed);
                imp.send_pty_bytes(encoded);
            });

            dialog.present(Some(widget));
        }

        /// Show a confirmation dialog for pastes containing privilege escalation commands.
        fn show_privileged_paste_confirmation(
            widget: &super::TerminalWidget,
            text: String,
            bracketed: bool,
        ) {
            use libadwaita::prelude::{AdwDialogExt, AlertDialogExt};

            let dialog = libadwaita::AlertDialog::new(
                Some("Administrative Access"),
                Some(
                    "This command is asking for administrative access to your computer. \
                     Copying commands from the internet can be dangerous.\n\n\
                     Be sure you understand what each part of this command does.",
                ),
            );

            let preview_label = gtk4::Label::new(Some(&text));
            preview_label.set_wrap(true);
            preview_label.set_xalign(0.0);
            preview_label.set_selectable(true);
            preview_label.add_css_class("monospace");
            preview_label.add_css_class("dim-label");

            let scrolled = gtk4::ScrolledWindow::new();
            scrolled.set_child(Some(&preview_label));
            scrolled.set_max_content_height(200);
            scrolled.set_propagate_natural_height(true);
            scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);

            let frame = gtk4::Frame::new(None);
            frame.set_child(Some(&scrolled));
            frame.set_margin_start(12);
            frame.set_margin_end(12);
            dialog.set_extra_child(Some(&frame));

            dialog.add_response("cancel", "Don't Paste");
            dialog.add_response("paste", "Paste Anyway");
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            dialog.set_response_appearance("paste", libadwaita::ResponseAppearance::Destructive);

            let weak = widget.downgrade();
            dialog.connect_response(None, move |_, response| {
                if response != "paste" {
                    return;
                }
                let Some(widget) = weak.upgrade() else {
                    return;
                };

                if let Some(tab) = widget.ancestor(crate::tab::TabWidget::static_type()) {
                    tab.downcast_ref::<crate::tab::TabWidget>()
                        .unwrap()
                        .imp()
                        .sudo_paste_dismissed
                        .set(true);
                }

                let imp = widget.imp();
                let encoded = tililix_vt::paste::encode(&text, bracketed);
                imp.send_pty_bytes(encoded);
            });

            dialog.present(Some(widget));
        }

        /// Attaches event controllers for keyboard, scroll, drag, and motion.
        fn setup_event_controllers(&self) {
            let widget = self.obj();

            // --- Keyboard input ---
            let key_controller = gtk4::EventControllerKey::new();
            let weak_widget = widget.downgrade();
            key_controller.connect_key_pressed(move |_ctrl, keyval, keycode, state| {
                let Some(widget) = weak_widget.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let imp = widget.imp();
                #[cfg(feature = "bench")]
                crate::bench::key_pressed(imp.pane_number.get(), keyval);

                let is_modifier = matches!(
                    keyval,
                    gdk4::Key::Shift_L
                        | gdk4::Key::Shift_R
                        | gdk4::Key::Control_L
                        | gdk4::Key::Control_R
                        | gdk4::Key::Alt_L
                        | gdk4::Key::Alt_R
                        | gdk4::Key::Super_L
                        | gdk4::Key::Super_R
                        | gdk4::Key::Meta_L
                        | gdk4::Key::Meta_R
                        | gdk4::Key::Caps_Lock
                        | gdk4::Key::Num_Lock
                );

                // Get the raw terminal handle. Do NOT snap the viewport
                // yet — the keybind resolver must run first so actions
                // like copy read the correct scrollback content.
                let raw_handle = {
                    let mut terminal_ref = imp.terminal.borrow_mut();
                    let Some(terminal) = terminal_ref.as_mut() else {
                        return glib::Propagation::Proceed;
                    };

                    // Keep cursor visible during typing without restarting
                    // the GLib timer source on every keypress.
                    if terminal.cursor_blinking() {
                        imp.cursor_blink_visible.set(true);
                        imp.last_keypress_time.set(Some(std::time::Instant::now()));
                    }

                    terminal.raw_handle()
                };

                // Keybind resolver runs BEFORE snapping to bottom and
                // BEFORE clearing the selection, so that performable
                // actions like copy can read the current viewport and
                // selection state.
                let combo = crate::keybinds::key_combo_from_gdk(keyval, state);
                // NOTE: The MutexGuard is held during try_perform_action dispatch.
                // Action handlers must never re-enter keybinds() or reload_keybinds()
                // — the Mutex is non-reentrant and would deadlock on the same thread.
                {
                    let guard = crate::keybinds::keybinds();
                    if let Some(bound) = guard.lookup(&combo) {
                        match bound.mode {
                            tililix_core::ConsumptionMode::Consumed => {
                                let _ = widget.try_perform_action(&bound.action);
                                return glib::Propagation::Stop;
                            }
                            tililix_core::ConsumptionMode::Performable => {
                                if widget.try_perform_action(&bound.action) {
                                    return glib::Propagation::Stop;
                                }
                                // Cannot perform -> fall through to encoder
                            }
                        }
                    }
                }

                // Non-modifier, non-bound keys are actual typing. This runs
                // AFTER the keybind resolver so that actions like copy work
                // correctly while scrolled and still see the selection.
                if !is_modifier {
                    imp.on_typing();
                }

                // Encode via the GhosttyInput pipeline.
                let bytes = {
                    let mut input_ref = imp.input.borrow_mut();
                    let Some(input) = input_ref.as_mut() else {
                        return glib::Propagation::Proceed;
                    };
                    input.encode_key_press(keyval, keycode, state, raw_handle)
                };

                let is_gtk_repeat = matches!(
                    imp.key_repeat.borrow().on_gtk_repeat(keycode),
                    tililix_core::RepeatAction::CancelTimer
                );
                if is_gtk_repeat {
                    imp.cancel_repeat_timer();
                }

                if let Some(ref bytes) = bytes {
                    #[cfg(feature = "bench")]
                    if let [b'a'..=b'z'] = bytes.as_slice() {
                        imp.bench.borrow_mut().expect_echo();
                    }
                    imp.send_pty_bytes(bytes.clone());

                    if !is_gtk_repeat && !is_modifier {
                        let action = imp.key_repeat.borrow_mut().arm(keycode, bytes.clone());
                        if let tililix_core::RepeatAction::Arm { bytes: arm_bytes } = action {
                            imp.start_key_repeat(arm_bytes);
                        }
                    }
                }

                glib::Propagation::Stop
            });

            // --- Key release (needed for Kitty keyboard protocol) ---
            let weak_widget = widget.downgrade();
            key_controller.connect_key_released(move |_ctrl, keyval, keycode, state| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };
                let imp = widget.imp();

                // Only cancel repeat for the key that was actually released.
                // A release for a DIFFERENT key must NOT cancel the repeat —
                // GTK4 Wayland has a bug where a stale release cancels the
                // repeat timer for a subsequently pressed key.
                let action = imp.key_repeat.borrow_mut().on_release(keycode);
                if matches!(action, tililix_core::RepeatAction::CancelTimer) {
                    imp.cancel_repeat_timer();
                }

                let raw_handle = {
                    let terminal_ref = imp.terminal.borrow();
                    let Some(terminal) = terminal_ref.as_ref() else {
                        return;
                    };
                    terminal.raw_handle()
                };

                let bytes = {
                    let mut input_ref = imp.input.borrow_mut();
                    let Some(input) = input_ref.as_mut() else {
                        return;
                    };
                    input.encode_key_release(keyval, keycode, state, raw_handle)
                };

                if let Some(bytes) = bytes {
                    imp.send_pty_bytes(bytes);
                }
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

                    // Update the cell size before resizing so libghostty's
                    // pixel dimensions use the current font.
                    if let Some(terminal) = imp.terminal.borrow_mut().as_mut() {
                        let renderer_ref = imp.renderer.borrow();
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
                        let pty_ref = imp.pty_process.borrow();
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

            // --- Scroll (vertical, discrete only) ---
            // DISCRETE ensures one event per wheel click (dy = ±1) instead
            // of a stream of smooth-scroll fractions.
            let scroll_controller = gtk4::EventControllerScroll::new(
                gtk4::EventControllerScrollFlags::VERTICAL
                    | gtk4::EventControllerScrollFlags::DISCRETE,
            );
            let weak_widget = widget.downgrade();
            scroll_controller.connect_scroll(move |ctrl, _dx, dy| {
                let Some(widget) = weak_widget.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let imp = widget.imp();

                let (mouse_tracking, raw_handle) = {
                    let terminal_ref = imp.terminal.borrow();
                    match terminal_ref.as_ref() {
                        Some(t) => (t.is_mouse_tracking(), t.raw_handle()),
                        None => return glib::Propagation::Proceed,
                    }
                };

                if mouse_tracking {
                    let Some((screen_size, cell_size)) = imp.screen_cell_sizes() else {
                        return glib::Propagation::Proceed;
                    };

                    let position = imp.last_mouse_pos.get();
                    let modifier = ctrl
                        .current_event()
                        .map(|ev| ev.modifier_state())
                        .unwrap_or(gdk4::ModifierType::empty());

                    let action = {
                        let mut input_ref = imp.input.borrow_mut();
                        let Some(input) = input_ref.as_mut() else {
                            return glib::Propagation::Proceed;
                        };
                        input.encode_scroll(
                            dy,
                            position,
                            modifier,
                            raw_handle,
                            true,
                            screen_size,
                            cell_size,
                        )
                    };

                    match action {
                        crate::input::ScrollAction::WriteBytes(bytes) => {
                            imp.send_pty_bytes(bytes);
                        }
                        crate::input::ScrollAction::ScrollViewport(delta) => {
                            if let Some(terminal) = imp.terminal.borrow_mut().as_mut() {
                                terminal.scroll_viewport_delta(delta);
                            }
                        }
                    }
                } else {
                    let delta = (dy * SCROLL_LINES) as isize;
                    if let Some(terminal) = imp.terminal.borrow_mut().as_mut() {
                        terminal.scroll_viewport_delta(delta);
                    }
                }

                imp.sync_adjustment_from_terminal();
                imp.queue_draw();
                glib::Propagation::Stop
            });
            widget.add_controller(scroll_controller);

            // --- Mouse click (double/triple-click selection, Ctrl+Click URL open,
            //     right-click context menu) ---
            let click_gesture = gtk4::GestureClick::new();
            click_gesture.set_button(0);
            let weak_widget = widget.downgrade();
            click_gesture.connect_pressed(move |gesture, n_press, x, y| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };
                let imp = widget.imp();

                let modifier = gesture
                    .current_event()
                    .map(|ev| ev.modifier_state())
                    .unwrap_or(gdk4::ModifierType::empty());
                let gdk_button = gesture.current_button();

                // A click on an unfocused pane focuses it first, as Ghostty
                // does: a program tracking the mouse would otherwise consume
                // it. The focusing primary click goes no further — no report,
                // no selection — while other buttons focus and still act.
                // Every press decides the swallow afresh: a cancelled sequence
                // (grab broken) ends without `released`, and its stale flag
                // must not eat the release of the next, legitimate click.
                let focusing_primary = !widget.has_focus() && gdk_button == gdk4::BUTTON_PRIMARY;
                imp.suppress_primary_release.set(focusing_primary);
                if !widget.has_focus() {
                    widget.grab_focus();
                    if focusing_primary {
                        return;
                    }
                }

                if imp.forward_mouse_button(
                    gdk_button,
                    tililix_vt::ffi::GHOSTTY_MOUSE_ACTION_PRESS,
                    x,
                    y,
                    modifier,
                ) {
                    return;
                }

                // Right-click when the program is NOT tracking the mouse:
                // emit a signal so the tab can show the context popover.
                if gdk_button == gdk4::BUTTON_SECONDARY {
                    widget.emit_by_name::<()>("context-menu-requested", &[&x, &y]);
                    return;
                }

                if gdk_button != gdk4::BUTTON_PRIMARY {
                    return;
                }

                let Some(pos) = imp.pixel_to_grid(x, y) else {
                    return;
                };

                // Ctrl+Click opens URL — don't start selection.
                if n_press == 1 && modifier.contains(gdk4::ModifierType::CONTROL_MASK) {
                    let hovered = imp.hovered_url.borrow();
                    if let Some(hovered) = hovered.as_ref() {
                        let url = &hovered.url;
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
                    return;
                }

                let shift = modifier.contains(gdk4::ModifierType::SHIFT_MASK);
                imp.begin_selection(pos, n_press, shift);
            });

            // --- Mouse button release (forwarded when mouse tracking is active) ---
            let weak_widget = widget.downgrade();
            click_gesture.connect_released(move |gesture, _n_press, x, y| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                let modifier = gesture
                    .current_event()
                    .map(|ev| ev.modifier_state())
                    .unwrap_or(gdk4::ModifierType::empty());
                let gdk_button = gesture.current_button();

                if gdk_button == gdk4::BUTTON_PRIMARY && imp.suppress_primary_release.replace(false)
                {
                    return;
                }

                imp.forward_mouse_button(
                    gdk_button,
                    tililix_vt::ffi::GHOSTTY_MOUSE_ACTION_RELEASE,
                    x,
                    y,
                    modifier,
                );

                // Stop selection tracking and auto-scroll. Release never clears selection.
                imp.is_selecting.set(false);
                imp.stop_selection_scroll();
            });
            widget.add_controller(click_gesture);

            // --- Mouse motion (URL hover + selection drag) ---
            let motion_controller = gtk4::EventControllerMotion::new();
            let weak_widget = widget.downgrade();
            motion_controller.connect_motion(move |ctrl, x, y| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                imp.last_mouse_pos.set((x, y));

                // Forward motion to PTY when mouse tracking is active.
                let modifier = ctrl
                    .current_event()
                    .map(|ev| ev.modifier_state())
                    .unwrap_or(gdk4::ModifierType::empty());
                if imp.forward_mouse_motion(x, y, modifier) {
                    return;
                }

                // Extend selection while the primary button is held.
                if imp.is_selecting.get() {
                    let (widget_height, cell_height) = {
                        let da_ref = imp.drawing_area.borrow();
                        let r = imp.renderer.borrow();
                        (
                            da_ref.as_ref().map(|da| da.height() as f64).unwrap_or(0.0),
                            r.as_ref().map(|r| r.cell_height()).unwrap_or(16.0),
                        )
                    };

                    if y < 0.0 {
                        let distance = ((-y) / cell_height).max(1.0) as usize;
                        imp.start_selection_scroll(-1, distance);
                        // Also extend selection to the edge immediately.
                        let granularity = imp.selection_granularity.get();
                        let vp = imp.viewport_offset();
                        let (rows, cols) = {
                            let t = imp.terminal.borrow();
                            t.as_ref().map(|t| (t.rows(), t.cols())).unwrap_or((0, 0))
                        };
                        imp.extend_selection_to_edge(-1, granularity, vp, rows, cols);
                        imp.queue_draw();
                    } else if y > widget_height {
                        let distance = ((y - widget_height) / cell_height).max(1.0) as usize;
                        imp.start_selection_scroll(1, distance);
                        let granularity = imp.selection_granularity.get();
                        let vp = imp.viewport_offset();
                        let (rows, cols) = {
                            let t = imp.terminal.borrow();
                            t.as_ref().map(|t| (t.rows(), t.cols())).unwrap_or((0, 0))
                        };
                        imp.extend_selection_to_edge(1, granularity, vp, rows, cols);
                        imp.queue_draw();
                    } else {
                        imp.stop_selection_scroll();
                        if let Some((row, col)) = imp.pixel_to_grid(x, y) {
                            imp.extend_selection_to(row, col);
                        }
                    }
                }

                imp.update_hovered_url(x, y);
            });
            widget.add_controller(motion_controller);

            // --- Focus tracking ---
            let focus_controller = gtk4::EventControllerFocus::new();
            let weak_widget = widget.downgrade();
            focus_controller.connect_enter(move |_ctrl| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                imp.has_focus.set(true);
                imp.start_cursor_blink();
                imp.queue_draw();
            });
            let weak_widget = widget.downgrade();
            focus_controller.connect_leave(move |_ctrl| {
                let Some(widget) = weak_widget.upgrade() else {
                    return;
                };
                let imp = widget.imp();
                imp.has_focus.set(false);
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

            self.setup_scroll_adjustment();
        }
    }

    /// Extract the text content of a single screen row, along with
    /// cumulative byte offsets for URL column mapping.
    ///
    /// Returns `(text, byte_offsets)` where `byte_offsets[col]` is the
    /// byte offset in `text` where column `col` starts.
    fn extract_row_text_with_offsets(screen: &Screen, row: usize) -> (String, Vec<usize>) {
        let cells = screen.row(row);
        let mut text = String::with_capacity(cells.len());
        let mut offsets = Vec::with_capacity(cells.len() + 1);
        for cell in cells {
            offsets.push(text.len());
            cell.write_grapheme(&mut text);
        }
        offsets.push(text.len());
        let trimmed_len = text.trim_end().len();
        text.truncate(trimmed_len);
        (text, offsets)
    }

    impl TerminalWidget {
        /// Update the hovered URL state based on the current mouse position.
        ///
        /// Converts pixel coordinates to grid coordinates, extracts the row
        /// text, runs URL detection, and checks whether the cursor column
        /// falls within any detected URL. Updates the `hovered_url` field
        /// and the mouse cursor accordingly.
        fn update_hovered_url(&self, x: f64, y: f64) {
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
                    let (row_text, offsets) = extract_row_text_with_offsets(screen, grid_row);
                    let urls = url_detector::detect_urls(&row_text);

                    urls.into_iter().find_map(|url_match| {
                        let start_col = byte_offset_to_col(&offsets, url_match.start);
                        let end_col = byte_offset_to_col(&offsets, url_match.end);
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

            // Set cursor on the DrawingArea (not the parent widget) because
            // GTK4 uses the deepest widget's cursor when the pointer is
            // over it — a cursor set on the parent would be shadowed.
            let da_ref = self.drawing_area.borrow();
            if let Some(da) = da_ref.as_ref() {
                if self.hovered_url.borrow().is_some() {
                    da.set_cursor_from_name(Some("pointer"));
                } else {
                    let is_tracking = self
                        .terminal
                        .borrow()
                        .as_ref()
                        .is_some_and(|t| t.is_mouse_tracking());
                    if is_tracking {
                        da.set_cursor_from_name(Some("default"));
                    } else {
                        da.set_cursor_from_name(Some("text"));
                    }
                }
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
    /// Uses the precomputed byte-offset vector from `extract_row_text_with_offsets`.
    fn byte_offset_to_col(offsets: &[usize], byte_offset: usize) -> usize {
        match offsets.binary_search(&byte_offset) {
            Ok(col) => col,
            Err(col) => col.saturating_sub(1),
        }
    }

    /// Stores a valid OSC 7 / OSC 9;9 report in `terminal`, or clears it on
    /// an empty one; remote, malformed or possibly truncated reports leave
    /// the stored directory alone.
    pub(super) fn apply_osc7(terminal: &mut Terminal, url: &[u8]) {
        use tililix_core::osc7::{parse, PwdReport};
        match parse(url, local_hostname()) {
            Some(PwdReport::Set(dir)) => terminal.set_pwd(Some(&dir)),
            Some(PwdReport::Clear) => terminal.set_pwd(None),
            None => log::debug!("ignored OSC 7 report {:?}", String::from_utf8_lossy(url)),
        }
    }

    /// This machine's host name, which a local OSC 7 report may carry; read once.
    fn local_hostname() -> &'static str {
        static HOST: OnceLock<String> = OnceLock::new();
        HOST.get_or_init(|| glib::host_name().to_string())
    }
}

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

    /// Feeds PTY output to the terminal, sends its replies back to the PTY
    /// and handles the events it raised. A validated OSC 7 / OSC 9;9 report
    /// becomes the directory [`Self::current_dir`] returns.
    pub(crate) fn process_output(&self, data: &[u8]) {
        use tililix_vt::TerminalEvent;

        let imp = self.imp();
        let mut terminal_ref = imp.terminal.borrow_mut();
        let Some(terminal) = terminal_ref.as_mut() else {
            return;
        };
        terminal.feed(data);
        #[cfg(feature = "bench")]
        imp.bench
            .borrow_mut()
            .on_output(imp.pane_number.get(), data);
        let responses = terminal.drain_write_pty();
        if let Some(tx) = imp.pty_write_tx.borrow().as_ref() {
            for response in responses.into_iter().filter(|r| !r.is_empty()) {
                if let Err(e) = tx.send(response) {
                    log::warn!("failed to send write-PTY response: {e}");
                }
            }
        }
        // Signals are collected while the terminal is borrowed and emitted
        // after the borrow is released: their handlers read the model and
        // touch widgets, and must not find this terminal borrowed.
        let mut emit = Vec::new();
        for event in terminal.drain_events() {
            match event {
                TerminalEvent::TitleChanged(ref title) => {
                    *imp.current_title.borrow_mut() = title.clone();
                    emit.push(event);
                }
                TerminalEvent::PwdReported(url) => imp::apply_osc7(terminal, &url),
                TerminalEvent::Bell
                | TerminalEvent::DesktopNotification { .. }
                | TerminalEvent::Progress(_) => emit.push(event),
            }
        }
        drop(terminal_ref);
        for event in emit {
            self.emit_event(event);
        }
    }

    /// Re-emits a terminal event as this widget's `title-changed`, `bell`,
    /// `desktop-notification` or `progress` signal.
    fn emit_event(&self, event: tililix_vt::TerminalEvent) {
        use gtk4::prelude::ObjectExt;
        use tililix_vt::TerminalEvent;

        match event {
            TerminalEvent::TitleChanged(title) => {
                self.emit_by_name::<()>("title-changed", &[&title]);
            }
            TerminalEvent::Bell => self.emit_by_name::<()>("bell", &[]),
            TerminalEvent::DesktopNotification { title, body } => {
                self.emit_by_name::<()>("desktop-notification", &[&title, &body]);
            }
            TerminalEvent::Progress(state) => {
                let (kind, value) = crate::notifications::encode_progress(state);
                self.emit_by_name::<()>("progress", &[&kind, &value]);
            }
            TerminalEvent::PwdReported(_) => {}
        }
    }

    /// The directory a pane opened from this one should start in: the
    /// shell's last local OSC 7 report, else its foreground job's `/proc` cwd.
    ///
    /// May name a directory that no longer exists; callers check.
    pub(crate) fn current_dir(&self) -> Option<std::path::PathBuf> {
        let reported = self.imp().terminal.borrow().as_ref().and_then(|t| t.pwd());
        reported.or_else(|| self.child_dir())
    }

    /// The `/proc` directory of the job in the foreground on this pane's PTY.
    pub(crate) fn child_dir(&self) -> Option<std::path::PathBuf> {
        self.imp().pty_process.borrow().as_ref()?.cwd()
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

    /// Diverts every later PTY write to the returned receiver; the shell
    /// stops receiving input. Test-only: observes what the terminal sends.
    #[cfg(test)]
    pub(crate) fn capture_pty_writes(&self) -> tokio::sync::mpsc::UnboundedReceiver<Vec<u8>> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        *self.imp().pty_write_tx.borrow_mut() = Some(tx);
        rx
    }

    /// The renderer's cell height in pixels, once it has one.
    #[cfg(test)]
    pub(crate) fn cell_height(&self) -> Option<f64> {
        self.imp()
            .renderer
            .borrow()
            .as_ref()
            .map(|r| r.cell_height())
    }

    /// Updates the renderer's font and resizes the terminal grid if cell dimensions changed.
    ///
    /// Called by the config hot-reload pipeline when `ConfigChange::FONT` is set.
    /// Remeasures cell dimensions via the renderer's `update_font`, and if they
    /// differ from the previous frame, resizes both the VT terminal and the PTY.
    pub(crate) fn apply_font_config(&self, family: &str, size: f64) {
        let imp = self.imp();
        let da = {
            let da_ref = imp.drawing_area.borrow();
            let Some(ref da) = *da_ref else { return };
            da.clone()
        };
        let pango_ctx = da.pango_context();

        let old_size = {
            let r = imp.renderer.borrow();
            let Some(ref r) = *r else { return };
            (r.cell_width(), r.cell_height())
        };

        {
            let mut r = imp.renderer.borrow_mut();
            if let Some(ref mut r) = *r {
                r.update_font(&pango_ctx, family, size);
            }
        }

        let new_size = {
            let r = imp.renderer.borrow();
            let Some(ref r) = *r else { return };
            (r.cell_width(), r.cell_height())
        };

        if (new_size.0 - old_size.0).abs() > f64::EPSILON
            || (new_size.1 - old_size.1).abs() > f64::EPSILON
        {
            let width = da.width() as f64;
            let height = da.height() as f64;
            let cols = (width / new_size.0).max(1.0) as usize;
            let rows = (height / new_size.1).max(1.0) as usize;

            if let Some(ref mut t) = *imp.terminal.borrow_mut() {
                t.set_cell_size(new_size.0 as u32, new_size.1 as u32);
                if let Err(e) = t.resize(rows, cols) {
                    log::warn!("terminal resize after font change failed: {e}");
                }
            }

            let resize_result = {
                let pty_ref = imp.pty_process.borrow();
                pty_ref
                    .as_ref()
                    .map(|pty| pty.resize(cols as u16, rows as u16, width as u16, height as u16))
            };
            if let Some(Err(e)) = resize_result {
                log::warn!("PTY resize failed during font change: {e}");
            }
        }

        self.queue_draw();
    }

    /// Updates the renderer's default colors and sets VT palette overrides.
    pub(crate) fn apply_color_config(
        &self,
        fg: (f64, f64, f64),
        bg: (f64, f64, f64),
        cursor: (f64, f64, f64),
        colors: &tililix_core::ColorConfig,
    ) {
        // Kept so a context tint can be derived from the untinted background
        // without the caller having to re-resolve this pane's profile.
        *self.imp().base_colors.borrow_mut() = Some(colors.clone());
        self.write_colors(fg, bg, cursor, colors);
    }

    /// The background this pane's scheme asks for, before any context tint.
    pub(crate) fn base_background(&self) -> Option<tililix_core::HexColor> {
        self.imp()
            .base_colors
            .borrow()
            .as_ref()
            .map(|c| c.background)
    }

    /// Pushes colours straight through to the renderer and the VT engine.
    fn write_colors(
        &self,
        fg: (f64, f64, f64),
        bg: (f64, f64, f64),
        cursor: (f64, f64, f64),
        colors: &tililix_core::ColorConfig,
    ) {
        let imp = self.imp();
        if let Some(ref mut r) = *imp.renderer.borrow_mut() {
            r.set_default_colors(fg, bg, cursor);
        }
        if let Some(ref mut t) = *imp.terminal.borrow_mut() {
            t.set_default_color_overrides(
                Some((
                    colors.foreground.r,
                    colors.foreground.g,
                    colors.foreground.b,
                )),
                Some((
                    colors.background.r,
                    colors.background.g,
                    colors.background.b,
                )),
            );
            // Only override the 16 ANSI palette colors (0-15) from the scheme.
            // Indices 16-255 stay as the standard xterm 256-color cube and
            // grayscale ramp — matching VTE-based terminals (Tilix, GNOME
            // Terminal) and preserving compatibility with programs that choose
            // specific 256-color indices (powerlevel10k, vim themes, etc.).
            for (i, hex) in colors.palette.iter().enumerate() {
                t.set_palette_override(i as u8, Some((hex.r, hex.g, hex.b)));
            }
        }
        *self.imp().scheme_color_profile.borrow_mut() =
            Some(tililix_core::context::SchemeColorProfile::from_color_config(colors));
        self.force_repaint();
    }

    /// Feeds a cursor-style DECSCUSR escape sequence to the terminal.
    ///
    /// Called by the config hot-reload pipeline when `ConfigChange::CURSOR` is set.
    /// Sends `\x1b[N q` where N is the DECSCUSR parameter for the given style.
    pub(crate) fn apply_cursor_config(&self, style: tililix_core::CursorStyle) {
        let param = style.decscusr_param();
        let escape = format!("\x1b[{param} q");
        if let Some(ref mut t) = *self.imp().terminal.borrow_mut() {
            t.feed(escape.as_bytes());
        }
    }

    /// Updates appearance settings for unfocused pane rendering.
    pub(crate) fn apply_appearance_config(&self, transparency: f64, desaturation: f64) {
        let imp = self.imp();
        imp.config_unfocused_text_transparency.set(transparency);
        imp.config_unfocused_text_desaturation.set(desaturation);
        self.queue_draw();
    }

    /// Applies a color scheme from a resolved profile.
    ///
    /// Builds the renderer colors and full 256-color palette from the
    /// scheme, then pushes them to the terminal and renderer. Called by
    /// tab terminal creation and manual profile switching.
    pub(crate) fn apply_profile_scheme(&self, scheme: &tililix_core::ColorScheme) {
        let fg = scheme.foreground.to_f64();
        let bg = scheme.background.to_f64();
        let cursor = scheme.cursor.to_f64();
        let colors = tililix_core::ColorConfig {
            foreground: scheme.foreground,
            background: scheme.background,
            cursor: scheme.cursor,
            palette: scheme.palette,
        };
        self.apply_color_config(fg, bg, cursor, &colors);
    }

    /// Paints the selection in `rgb` at `alpha`; redraws only on a change.
    pub(crate) fn set_selection_color(&self, rgb: (u8, u8, u8), alpha: f64) {
        let (r, g, b) = rgb;
        let rgba = (
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
            alpha,
        );
        if self.imp().selection_color.replace(rgba) != rgba {
            self.queue_draw();
        }
    }

    /// The selection overlay RGBA the next frame will paint.
    #[cfg(test)]
    pub(crate) fn selection_color(&self) -> (f64, f64, f64, f64) {
        self.imp().selection_color.get()
    }

    /// Returns the cached SchemeColorProfile for context color harmonization.
    pub(crate) fn scheme_color_profile(&self) -> Option<tililix_core::context::SchemeColorProfile> {
        self.imp().scheme_color_profile.borrow().clone()
    }
}

impl Default for TerminalWidget {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A widget running `cat`, which prints nothing that could disturb the
    /// selection under test.
    fn quiet_widget() -> TerminalWidget {
        let launch = tililix_pty::Launch::command(&["cat".into()], std::path::Path::new("/"))
            .expect("cat is on PATH");
        set_pending_launch(launch, None);
        TerminalWidget::new()
    }

    #[test]
    fn the_accessible_label_names_the_public_pane_number() {
        assert_eq!(accessible_label(Some(7)), "Terminal pane 7");
        assert_eq!(accessible_label(None), "Terminal pane");
    }

    /// Copying through the `terminal.copy` action must keep the selection,
    /// like Ghostty's default `selection-clear-on-copy = false`.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh copy_keeps_selection"]
    fn copy_keeps_selection() {
        crate::test_display::init_test_display();
        let widget = quiet_widget();
        if let Some(terminal) = widget.imp().terminal.borrow_mut().as_mut() {
            terminal.feed(b"hello");
        }
        widget.imp().set_selection((0, 0), (0, 4));

        assert!(
            widget.try_perform_action("terminal.copy"),
            "copy should run"
        );
        assert!(widget.imp().has_selection(), "copy cleared the selection");
    }

    /// Shift+click after a double-click extends word-wise from the first
    /// word instead of dropping the selection.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shift_click_extends"]
    fn shift_click_extends_a_word_selection() {
        crate::test_display::init_test_display();
        let widget = quiet_widget();
        if let Some(terminal) = widget.imp().terminal.borrow_mut().as_mut() {
            terminal.feed(b"alpha beta gamma");
        }
        widget.imp().begin_selection((0, 1), 2, false);
        assert_eq!(widget.imp().selection(), Some(((0, 0), (0, 4))));

        widget.imp().begin_selection((0, 12), 1, true);
        assert_eq!(widget.imp().selection(), Some(((0, 0), (0, 15))));
    }

    /// GTK counts a quick Shift+click after a double-click as a third
    /// press; it must still extend, not select the line.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shift_click_extends"]
    fn shift_click_extends_whatever_the_click_count() {
        crate::test_display::init_test_display();
        let widget = quiet_widget();
        if let Some(terminal) = widget.imp().terminal.borrow_mut().as_mut() {
            terminal.feed(b"alpha beta gamma");
        }
        widget.imp().begin_selection((0, 13), 2, false);
        widget.imp().begin_selection((0, 7), 3, true);
        assert_eq!(widget.imp().selection(), Some(((0, 6), (0, 15))));
    }

    /// Shift+click after a triple-click extends line-wise.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shift_click_extends"]
    fn shift_click_extends_a_line_selection() {
        crate::test_display::init_test_display();
        let widget = quiet_widget();
        if let Some(terminal) = widget.imp().terminal.borrow_mut().as_mut() {
            terminal.feed(b"one\r\ntwo\r\nthree");
        }
        let last_col = widget
            .imp()
            .terminal
            .borrow()
            .as_ref()
            .expect("terminal")
            .cols()
            - 1;
        widget.imp().begin_selection((0, 1), 3, false);
        widget.imp().begin_selection((2, 2), 1, true);
        assert_eq!(widget.imp().selection(), Some(((0, 0), (2, last_col))));
    }

    /// A plain click after a selection still starts over.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh shift_click_extends"]
    fn shift_click_extends_only_with_shift() {
        crate::test_display::init_test_display();
        let widget = quiet_widget();
        if let Some(terminal) = widget.imp().terminal.borrow_mut().as_mut() {
            terminal.feed(b"alpha beta gamma");
        }
        widget.imp().begin_selection((0, 1), 2, false);
        widget.imp().begin_selection((0, 12), 1, false);
        assert!(
            !widget.imp().has_selection(),
            "a plain click kept the selection"
        );
    }

    /// Typing still drops the selection; only copying keeps it.
    #[test]
    #[ignore = "needs a display; run alone via scripts/gtk-test.sh typing_clears_selection"]
    fn typing_clears_selection() {
        crate::test_display::init_test_display();
        let widget = quiet_widget();
        widget.imp().set_selection((0, 0), (0, 4));

        widget.imp().on_typing();
        assert!(!widget.imp().has_selection(), "typing kept the selection");
    }
}
