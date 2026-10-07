//! The pane's PTY: spawn, the reader and writer tasks on the shared runtime,
//! PTY writes, and the path that feeds output to the terminal.

use std::cell::RefCell;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::sync::{Arc, Mutex};
use tililix_pty::PtyProcess;

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_vt::Terminal;

use super::{INITIAL_COLS, INITIAL_ROWS, PENDING_LAUNCH};

/// The pane's PTY: process handle, I/O tasks on the shared runtime, and the
/// buffer that coalesces reads before they are fed on the main thread.
pub(in crate::terminal_widget) struct PaneIo {
    /// The PTY process handle (for resize and lifetime).
    pub(in crate::terminal_widget) pty_process: RefCell<Option<PtyProcess>>,
    /// Sender for keyboard bytes destined for the PTY.
    pub(in crate::terminal_widget) pty_write_tx:
        RefCell<Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>>,
    /// Handle to the shared tokio runtime for spawning PTY I/O tasks.
    pub(in crate::terminal_widget) runtime_handle: tokio::runtime::Handle,
    /// Abort handles for PTY tasks spawned on the shared runtime; aborted in
    /// `dispose()` to stop I/O tasks when the terminal closes.
    pub(in crate::terminal_widget) abort_handles: RefCell<Vec<tokio::task::AbortHandle>>,
    /// Debug-only: file handle for logging PTY writes when TILILIX_PTY_LOG is set.
    #[cfg(debug_assertions)]
    pub(in crate::terminal_widget) pty_log: RefCell<Option<Arc<Mutex<std::fs::File>>>>,
    /// Shared buffer for coalescing PTY reads before feeding the terminal:
    /// the reader appends, one main-loop callback drains it all, so fast
    /// producers never flood the main loop with one callback per read.
    pub(in crate::terminal_widget) pty_buffer: Arc<Mutex<Vec<u8>>>,
    /// Whether a callback is already scheduled to drain `pty_buffer`.
    pub(in crate::terminal_widget) pty_callback_pending: Arc<AtomicBool>,
}

impl Default for PaneIo {
    fn default() -> Self {
        Self {
            pty_process: RefCell::new(None),
            pty_write_tx: RefCell::new(None),
            runtime_handle: crate::runtime::shared_runtime().handle().clone(),
            abort_handles: RefCell::new(Vec::new()),
            #[cfg(debug_assertions)]
            pty_log: RefCell::new(None),
            pty_buffer: Arc::new(Mutex::new(Vec::new())),
            pty_callback_pending: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl super::TerminalWidget {
    /// Spawns the pane's child on a fresh PTY and starts its reader and
    /// writer tasks. Consumes the launch `set_pending_launch` seeded, and
    /// stores the pane number, the launch title and the PTY handles.
    pub(super) fn start_pty_io(&self) {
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
                        *self.io.pty_log.borrow_mut() =
                            Some(std::sync::Arc::new(std::sync::Mutex::new(file)));
                    }
                    Err(e) => {
                        log::warn!("TILILIX_PTY_LOG: failed to open {path}: {e}");
                    }
                }
            }
        }

        let widget = self.obj();
        let handle = self.io.runtime_handle.clone();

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
        let (pty_write_tx, mut pty_write_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();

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
        self.io
            .abort_handles
            .borrow_mut()
            .push(write_task.abort_handle());

        // --- PTY reader task: reads output and dispatches to GTK main thread ---
        // Uses a shared buffer so that multiple PTY reads are coalesced
        // into a single idle callback. Fast producers (cmatrix, cat bigfile)
        // no longer flood the main loop with hundreds of callbacks per frame.
        let weak_for_reader: glib::SendWeakRef<crate::terminal_widget::TerminalWidget> =
            glib::SendWeakRef::from(widget.downgrade());
        let pty_buffer = self.io.pty_buffer.clone();
        let pty_pending = self.io.pty_callback_pending.clone();
        let weak_for_eof: glib::SendWeakRef<crate::terminal_widget::TerminalWidget> =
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
                            let mut locked = pty_buffer.lock().unwrap_or_else(|e| e.into_inner());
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
                                    let mut locked =
                                        imp.io.pty_buffer.lock().unwrap_or_else(|e| e.into_inner());
                                    std::mem::take(&mut *locked)
                                };
                                imp.io.pty_callback_pending.store(false, Ordering::Release);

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
                                    } else if imp.sel.hovered_url.borrow().is_none() {
                                        da.set_cursor_from_name(Some("text"));
                                    }

                                    if imp.is_visible() {
                                        da.queue_draw();
                                    }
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
        self.io
            .abort_handles
            .borrow_mut()
            .push(read_task.abort_handle());

        *self.io.pty_process.borrow_mut() = Some(pty_process);
        *self.io.pty_write_tx.borrow_mut() = Some(pty_write_tx);
    }

    /// Stops the pane's PTY I/O; called once, from `dispose`. Drops the
    /// writer side and the process (which hangs up the child), then aborts
    /// the I/O tasks on the shared runtime.
    pub(super) fn stop_pty_io(&self) {
        // Drop PTY process first (kills child).
        self.io.pty_write_tx.borrow_mut().take();
        self.io.pty_process.borrow_mut().take();

        // Abort PTY I/O tasks on the shared runtime.
        for handle in self.io.abort_handles.borrow().iter() {
            handle.abort();
        }
        self.io.abort_handles.borrow_mut().clear();
    }

    /// Send bytes to the PTY write channel.
    ///
    /// All PTY write sites (key press, key release, paste, fallback
    /// repeat) route through this method. In debug builds, optionally
    /// logs bytes to the file specified by `TILILIX_PTY_LOG`.
    pub(super) fn send_pty_bytes(&self, bytes: Vec<u8>) {
        #[cfg(debug_assertions)]
        {
            if let Some(log_file) = self.io.pty_log.borrow().as_ref() {
                use std::io::Write;
                if let Ok(mut f) = log_file.lock() {
                    let _ = f.write_all(&bytes);
                    let _ = f.flush();
                }
            }
        }
        if let Some(tx) = self.io.pty_write_tx.borrow().as_ref() {
            if let Err(e) = tx.send(bytes) {
                log::warn!("failed to send bytes to PTY: {e}");
            }
        }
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

impl crate::terminal_widget::TerminalWidget {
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
        if let Some(tx) = imp.io.pty_write_tx.borrow().as_ref() {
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
                TerminalEvent::PwdReported(url) => apply_osc7(terminal, &url),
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
        self.imp().io.pty_process.borrow().as_ref()?.cwd()
    }

    /// Diverts every later PTY write to the returned receiver; the shell
    /// stops receiving input. Test-only: observes what the terminal sends.
    #[cfg(test)]
    pub(crate) fn capture_pty_writes(&self) -> tokio::sync::mpsc::UnboundedReceiver<Vec<u8>> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        *self.imp().io.pty_write_tx.borrow_mut() = Some(tx);
        rx
    }
}
