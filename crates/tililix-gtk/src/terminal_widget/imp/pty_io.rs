//! The pane's PTY: spawn, the reader and drain tasks on the shared runtime,
//! PTY writes, and the path that feeds output to the terminal.

use std::cell::{Cell, RefCell};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::sync::{Arc, Mutex};
use tililix_pty::writer::{Drained, PtyWriter, WriteSignal};
use tililix_pty::{AsyncPtyWriter, PtyProcess};

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;
use tililix_vt::Terminal;

use super::{INITIAL_COLS, INITIAL_ROWS, PENDING_LAUNCH};

/// The pane's PTY: process handle, I/O tasks on the shared runtime, and the
/// buffer that coalesces reads before they are fed on the main thread.
pub(in crate::terminal_widget) struct PaneIo {
    /// The PTY process handle (for resize and lifetime).
    pub(in crate::terminal_widget) pty_process: RefCell<Option<PtyProcess>>,
    /// Single writer for keystrokes, pastes and replies; shared with the drain task.
    pub(in crate::terminal_widget) writer: RefCell<Option<Arc<PtyWriter>>>,
    /// Set once a write found the program gone, so the warning appears once per pane.
    write_failed: Cell<bool>,
    /// Bench: the reply high-water mark and drop count last recorded; both only grow.
    #[cfg(feature = "bench")]
    reply_stats_recorded: Cell<(usize, u64)>,
    /// Handle to the shared tokio runtime for spawning PTY I/O tasks.
    pub(in crate::terminal_widget) runtime_handle: tokio::runtime::Handle,
    /// Abort handles for PTY tasks spawned on the shared runtime; aborted in
    /// `dispose()` to stop I/O tasks when the terminal closes.
    pub(in crate::terminal_widget) abort_handles: RefCell<Vec<tokio::task::AbortHandle>>,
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
            writer: RefCell::new(None),
            write_failed: Cell::new(false),
            #[cfg(feature = "bench")]
            reply_stats_recorded: Cell::new((0, 0)),
            runtime_handle: crate::runtime::shared_runtime().handle().clone(),
            abort_handles: RefCell::new(Vec::new()),
            pty_buffer: Arc::new(Mutex::new(Vec::new())),
            pty_callback_pending: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl super::TerminalWidget {
    /// Spawns the pane's child on a fresh PTY, creates its writer and starts
    /// its reader and drain tasks. Consumes the launch `set_pending_launch` seeded, and
    /// stores the pane number, the launch title and the PTY handles.
    pub(super) fn start_pty_io(&self) {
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

        // --- Writer: the main thread writes directly; a runtime task
        // drains whatever the kernel could not take at once ---
        let drain_signal = Arc::new(DrainSignal::default());
        let writer = Arc::new(PtyWriter::new(pty_process.master(), drain_signal.clone()));
        #[cfg(feature = "bench")]
        writer.set_observer(Some(Arc::new(crate::bench::PtyWriteObserver(
            pane_number.unwrap_or(0),
        ))));
        let drain_task = handle.spawn(drain_when_writable(
            writer.clone(),
            pty_writer,
            drain_signal,
        ));
        self.io
            .abort_handles
            .borrow_mut()
            .push(drain_task.abort_handle());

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
        let master = pty_process.master();
        let read_task = handle.spawn(async move {
            // Keeps the master fd open while this task may still be reading.
            let _master = master;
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
                                        .with_terminal(LockSite::Other, |t| t.is_mouse_tracking())
                                        .unwrap_or(false);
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
        *self.io.writer.borrow_mut() = Some(writer);
    }

    /// Stops the pane's PTY I/O; called once, from `dispose`. Drops the
    /// writer and the process (which hangs up the child), then aborts the
    /// reader and drain tasks on the shared runtime.
    pub(super) fn stop_pty_io(&self) {
        // Drop the writer and the PTY process (kills the child), then stop the I/O tasks.
        self.io.writer.borrow_mut().take();
        self.io.pty_process.borrow_mut().take();

        // Abort PTY I/O tasks on the shared runtime.
        for handle in self.io.abort_handles.borrow().iter() {
            handle.abort();
        }
        self.io.abort_handles.borrow_mut().clear();
    }

    /// Writes `bytes` to the PTY from this (main) thread, or queues them
    /// behind earlier input while the kernel buffer is full; input is never
    /// dropped. Debug builds also append them to `TILILIX_PTY_LOG`.
    pub(super) fn send_pty_bytes(&self, bytes: Vec<u8>) {
        let Some(writer) = self.io.writer.borrow().clone() else {
            return;
        };
        if let Err(e) = writer.write_input(&bytes) {
            self.note_write_error(&e);
        }
    }

    /// Queues each terminal reply whole, or drops it whole past the reply cap.
    pub(super) fn write_replies(&self, replies: Vec<Vec<u8>>) {
        let Some(writer) = self.io.writer.borrow().clone() else {
            return;
        };
        for reply in &replies {
            if let Err(e) = writer.write_reply(reply) {
                self.note_write_error(&e);
                break;
            }
        }
        #[cfg(feature = "bench")]
        self.record_reply_stats(&writer);
    }

    /// Bench: records the reply queue's high-water mark and drop count
    /// whenever either grew, so drops after the mark reached the cap are seen too.
    #[cfg(feature = "bench")]
    fn record_reply_stats(&self, writer: &PtyWriter) {
        let stats = writer.stats();
        let now = (stats.reply_high_water, stats.replies_dropped);
        if self.io.reply_stats_recorded.replace(now) != now {
            crate::bench::record_queue_stats(
                self.pane_number.get().unwrap_or(0),
                tililix_core::bench::QueueKind::Reply,
                stats.reply_high_water as u64,
                stats.replies_dropped,
            );
        }
    }

    /// Logs this pane's first failed write; the program is gone and the pane closes at EOF.
    fn note_write_error(&self, e: &tililix_pty::PtyError) {
        if !self.io.write_failed.replace(true) {
            log::warn!("PTY write failed, the program no longer receives input: {e}");
        }
    }
}

/// Wakes the drain task when the writer's queue goes from empty to non-empty.
/// `Notify` keeps one permit, so a signal sent while the task is busy is not lost.
#[derive(Default)]
struct DrainSignal(tokio::sync::Notify);

impl WriteSignal for DrainSignal {
    fn queue_nonempty(&self) {
        self.0.notify_one();
    }
}

/// Runs on the shared runtime until `stop_pty_io` aborts it: writes the queue
/// out each time the writer signals, waiting for writability after each
/// EAGAIN. Parsing still runs on the main thread, so this is the only place
/// where queued bytes leave once the kernel buffer is full.
async fn drain_when_writable(
    writer: Arc<PtyWriter>,
    pty: AsyncPtyWriter,
    signal: Arc<DrainSignal>,
) {
    loop {
        signal.0.notified().await;
        loop {
            match writer.drain() {
                Ok(Drained::Empty) => break,
                Ok(Drained::Pending) => {
                    if let Err(e) = pty.writable().await {
                        log::warn!("PTY writability wait failed, queued input is lost: {e}");
                        return;
                    }
                }
                Err(e) => {
                    log::debug!("PTY drain stopped, the program is gone: {e}");
                    break;
                }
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
    ///
    /// Replies and events are collected while the terminal is held and acted
    /// on after it is released: signal handlers read the model and touch
    /// widgets.
    pub(crate) fn process_output(&self, data: &[u8]) {
        use tililix_vt::TerminalEvent;

        let imp = self.imp();
        let Some((responses, events)) = imp.with_terminal(LockSite::Other, |terminal| {
            terminal.feed(data);
            #[cfg(feature = "bench")]
            imp.bench
                .borrow_mut()
                .on_output(imp.pane_number.get(), data);
            let responses = terminal.drain_write_pty();
            let mut emit = Vec::new();
            for event in terminal.drain_events() {
                match event {
                    TerminalEvent::PwdReported(url) => apply_osc7(terminal, &url),
                    other => emit.push(other),
                }
            }
            (responses, emit)
        }) else {
            return;
        };
        imp.write_replies(responses);
        // The title is current before any handler of this batch runs.
        for event in &events {
            if let TerminalEvent::TitleChanged(title) = event {
                *imp.current_title.borrow_mut() = title.clone();
            }
        }
        for event in events {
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
        let reported = self
            .imp()
            .with_terminal(LockSite::Other, |t| t.pwd())
            .flatten();
        reported.or_else(|| self.child_dir())
    }

    /// The `/proc` directory of the job in the foreground on this pane's PTY.
    pub(crate) fn child_dir(&self) -> Option<std::path::PathBuf> {
        self.imp().io.pty_process.borrow().as_ref()?.cwd()
    }

    /// Diverts every later PTY write to the returned receiver; the program
    /// stops receiving input. Test-only: observes what the terminal sends.
    #[cfg(test)]
    pub(crate) fn capture_pty_writes(&self) -> std::sync::mpsc::Receiver<Vec<u8>> {
        self.pty_writer().tap()
    }

    /// This pane's PTY writer. Test-only.
    #[cfg(test)]
    pub(crate) fn pty_writer(&self) -> Arc<PtyWriter> {
        self.imp()
            .io
            .writer
            .borrow()
            .clone()
            .expect("the writer exists once the widget is constructed")
    }

    /// Sends `bytes` the way a key press does. Test-only.
    #[cfg(test)]
    pub(crate) fn type_bytes(&self, bytes: &[u8]) {
        self.imp().send_pty_bytes(bytes.to_vec());
    }
}
