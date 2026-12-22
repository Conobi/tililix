//! The pane's PTY: spawn, the parse thread that does all of its I/O, PTY
//! writes from the main thread, and the wake callback that applies what the
//! parse thread merged.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::OnceLock;
use tililix_pty::writer::PtyWriter;

use glib::subclass::prelude::*;
use gtk4::prelude::*;
use tililix_core::bench::LockSite;

use crate::shader_inputs::ShaderEvent;

use super::{INITIAL_COLS, INITIAL_ROWS, PENDING_LAUNCH, PROFILE_KITTY_FILE_MEDIUMS};
use tililix_term::term::Replies;

/// The pane's PTY side. Field order is drop order: the parse thread stops
/// first, then the writer goes, then the child is hung up and reaped. The
/// master fd closes when the last `Arc<OwnedFd>` (the parse thread's) drops.
#[derive(Default)]
pub(in crate::terminal_widget) struct PaneIo {
    pub(in crate::terminal_widget) parse: RefCell<Option<tililix_term::parse::ParseThread>>,
    /// Single writer for keystrokes, pastes and replies; shared with the parse thread.
    pub(in crate::terminal_widget) writer: RefCell<Option<Arc<PtyWriter>>>,
    /// The PTY process handle (for resize, cwd and lifetime).
    pub(in crate::terminal_widget) pty_process: RefCell<Option<tililix_pty::PtyProcess>>,
    /// Set once a write found the program gone, so the warning appears once per pane.
    write_failed: Cell<bool>,
}

impl PaneIo {
    /// Tears the PTY side down in drop order without waiting for the parse
    /// thread (the reaper joins it). Called from `stop_pty_io`.
    pub(super) fn shutdown(&self) {
        if let Some(parse) = self.parse.borrow_mut().take() {
            parse.shutdown();
        }
        self.writer.borrow_mut().take();
        self.pty_process.borrow_mut().take();
    }
}

/// Posts a pane's wake to the GTK main context at `G_PRIORITY_HIGH_IDLE`:
/// below input, above resize and redraw. Holds only a weak reference.
struct GlibWake {
    ctx: glib::MainContext,
    /// An `Arc`, cloned on the parse thread: cloning the weak ref itself
    /// takes a strong ref for a moment, whose release could run `dispose`
    /// off the main thread.
    widget: Arc<glib::SendWeakRef<crate::terminal_widget::TerminalWidget>>,
}

impl tililix_term::wake::WakeSink for GlibWake {
    fn wake(&self) {
        let widget = Arc::clone(&self.widget);
        post_wake(&self.ctx, move || {
            if let Some(widget) = widget.upgrade() {
                widget.imp().on_wake();
            }
        });
    }
}

/// Runs `f` once from `ctx`'s loop at `G_PRIORITY_HIGH_IDLE`, never inline:
/// `MainContext::invoke` would run it on the calling (parse) thread whenever
/// no loop owns `ctx`, and `f` touches main-thread-only objects.
pub(super) fn post_wake(ctx: &glib::MainContext, f: impl FnOnce() + Send + 'static) {
    let mut f = Some(f);
    let source = glib::idle_source_new(None, glib::Priority::HIGH_IDLE, move || {
        if let Some(f) = f.take() {
            f();
        }
        glib::ControlFlow::Break
    });
    source.attach(Some(ctx));
}

/// How long the pane waits for the agent to create its PTY: one fork on the
/// host, normally milliseconds.
const AGENT_SPAWN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// What a pane spawned on the agent is told of its environment: the
/// Tililix-owned overlay (same rule as the local `child_env`), with `TERM`
/// left to the agent, which knows the host's terminfo. The rest of the child's
/// environment is the host session's own; the sandbox's is never sent.
fn agent_env(pane_number: Option<u32>, clipboard_write: bool) -> tililix_pty::wire::EnvSpec {
    let overlay = tililix_core::child_env::agent_overlay(pane_number, clipboard_write);
    tililix_pty::wire::EnvSpec {
        auto_term: true,
        set: overlay.set,
        unset: overlay.unset,
        unset_prefixes: overlay.unset_prefixes,
    }
}

impl super::TerminalWidget {
    /// Starts the pane's process on the host agent when the app runs that way,
    /// else as a local child. Returns the process and the `TERM` its child got.
    /// An agent that fails to spawn must not take the app down: the pane falls
    /// back to a sandbox `/bin/sh`.
    fn spawn_pane_process(
        &self,
        pending: tililix_pty::PaneLaunch,
        pane_number: Option<u32>,
    ) -> (tililix_pty::PtyProcess, String) {
        if let Some(client) = crate::host_mode::select() {
            let request = tililix_pty::wire::SpawnRequest {
                launch: pending.to_spec(),
                env: agent_env(
                    pane_number,
                    !super::clipboard::current_config().writes_denied(),
                ),
                size: tililix_pty::wire::Size {
                    cols: INITIAL_COLS as u16,
                    rows: INITIAL_ROWS as u16,
                    x_pixels: 0,
                    y_pixels: 0,
                },
            };
            match client.spawn(request, AGENT_SPAWN_TIMEOUT) {
                Ok(process) => {
                    let term = process
                        .term()
                        .unwrap_or(tililix_pty::terminfo::TERM_FALLBACK)
                        .to_owned();
                    return (tililix_pty::PtyProcess::Agent(process), term);
                }
                Err(e) => {
                    log::warn!(
                        "the host agent could not start the pane: {e}; using a sandbox shell"
                    );
                    crate::host_mode::report(tililix_pty::mode::FallbackReason::from_client_error(
                        e,
                    ));
                }
            }
        }
        let launch = pending.to_local().unwrap_or_else(|e| {
            log::warn!("pane launch: {e}; falling back to /bin/sh");
            tililix_pty::Launch::login_shell(
                std::ffi::OsStr::new("/bin/sh"),
                std::path::Path::new("/"),
            )
            .expect("/bin/sh in / is always launchable")
        });
        let term = tililix_pty::terminfo::choose_term();
        let env = tililix_core::child_env::child_env(
            std::env::vars_os(),
            term,
            pane_number,
            &crate::launcher_env::child_restores(),
            !super::clipboard::current_config().writes_denied(),
        );
        let process = tililix_pty::spawn_pty(
            &launch,
            &env,
            INITIAL_COLS as u16,
            INITIAL_ROWS as u16,
            0,
            0,
        )
        .expect("PTY spawn should succeed");
        (process, term.to_owned())
    }

    /// Turns what the agent reports into what a local pane already does: its
    /// death into `shell-exited`, a changed foreground job or directory into a
    /// title re-read. Both handlers run on the agent client's thread and only
    /// post to the main loop.
    fn attach_agent_handlers(&self, process: &tililix_pty::PtyProcess) {
        let ctx = glib::MainContext::default();
        let widget = Arc::new(glib::SendWeakRef::from(self.obj().downgrade()));
        {
            let (ctx, widget) = (ctx.clone(), Arc::clone(&widget));
            process.set_lost_handler(Arc::new(move || {
                let widget = Arc::clone(&widget);
                post_wake(&ctx, move || {
                    if let Some(widget) = widget.upgrade() {
                        log::info!("the host agent died, emitting shell-exited signal");
                        widget.emit_by_name::<()>("shell-exited", &[]);
                    }
                });
            }));
        }
        process.set_info_handler(Arc::new(move || {
            let widget = Arc::clone(&widget);
            post_wake(&ctx, move || {
                if let Some(widget) = widget.upgrade() {
                    widget.note_shader_event(ShaderEvent::Directory);
                    widget.refresh_derived_title();
                    widget.imp().check_clipboard_asker();
                }
            });
        }));
    }

    /// Spawns the child on a fresh PTY and starts the pane's parse thread, which
    /// does all PTY I/O from now on; keystrokes are written from here through the
    /// shared `PtyWriter`. Consumes the launch `set_pending_launch` seeded, and
    /// stores the pane number and the launch title. The terminal must already be shared.
    pub(super) fn start_pty_io(&self) {
        let (pending, pane_number) = PENDING_LAUNCH
            .with(|s| s.borrow_mut().take())
            .expect("create_terminal seeds the launch before TerminalWidget::new");
        self.pane_number.set(pane_number);
        #[cfg(feature = "bench")]
        self.bench
            .borrow_mut()
            .set_tap(Arc::new(crate::bench::BenchTap::new(
                pane_number.unwrap_or(0),
            )));
        if let Some(title) = pending.title() {
            *self.current_title.borrow_mut() = title;
        }
        let (pty_process, term) = self.spawn_pane_process(pending, pane_number);
        // XTGETTCAP "TN" names the entry the child was actually given.
        self.with_terminal(LockSite::Other, |t| t.set_terminfo_name(&term));
        self.attach_agent_handlers(&pty_process);
        log::info!("PTY spawned, child PID = {:?}", pty_process.child_pid());

        let wakeup = Arc::new(
            tililix_pty::eventfd::EventFd::new().expect("an eventfd for the parse thread"),
        );
        let signal: Arc<dyn tililix_pty::writer::WriteSignal> = wakeup.clone();
        let writer = Arc::new(PtyWriter::new(pty_process.master(), signal));
        #[cfg(feature = "bench")]
        writer.set_observer(Some(Arc::new(crate::bench::PtyWriteObserver(
            pane_number.unwrap_or(0),
        ))));

        let shared = self
            .shared
            .borrow()
            .clone()
            .expect("the terminal exists before the PTY starts");
        let wake = Arc::new(GlibWake {
            ctx: glib::MainContext::default(),
            widget: Arc::new(glib::SendWeakRef::from(self.obj().downgrade())),
        });
        #[cfg(feature = "bench")]
        let tap = self
            .bench
            .borrow()
            .tap()
            .map(|tap| tap as Arc<dyn tililix_term::parse::FeedTap>);
        #[cfg(not(feature = "bench"))]
        let tap = None;
        // Once the parse thread has reset its nice, the main loop asks rtkit to raise it.
        let main_ctx = glib::MainContext::default();
        let on_started: Box<dyn FnOnce(u64) + Send> = Box::new(move |tid| {
            post_wake(&main_ctx, move || {
                crate::priority::boost_thread(
                    crate::priority::system_backend(),
                    tid,
                    crate::priority::PARSE_THREAD_NICE,
                    crate::priority::BoostTarget::Parse,
                );
            });
        });
        self.start_kitty_host(
            &shared,
            &writer,
            &wakeup,
            &(wake.clone() as Arc<dyn tililix_term::wake::WakeSink>),
        );
        self.apply_file_mediums(
            &pty_process,
            PROFILE_KITTY_FILE_MEDIUMS
                .with(|s| s.borrow_mut().take())
                .unwrap_or(false),
        );
        let parse = tililix_term::parse::ParseThread::spawn(
            shared,
            tililix_term::parse::ParseIo {
                master: pty_process.master(),
                writer: writer.clone(),
                wakeup,
            },
            tililix_term::parse::ParseConfig {
                pane: pane_number.unwrap_or(0),
                hostname: local_hostname().to_owned(),
                wake,
                tap,
                on_started: Some(on_started),
            },
        )
        .expect("the parse thread should start");
        *self.io.parse.borrow_mut() = Some(parse);
        *self.io.writer.borrow_mut() = Some(writer);
        *self.io.pty_process.borrow_mut() = Some(pty_process);
    }

    /// Stops the pane's PTY I/O; called once, from `dispose`. Stops the parse
    /// thread first without waiting for it, then drops the writer, then the
    /// process (which hangs up and reaps the child).
    pub(super) fn stop_pty_io(&self) {
        // Parse thread first (non-blocking), then the writer, then the child.
        self.io.shutdown();
    }

    /// Writes `bytes` to the PTY from this (main) thread, or queues them
    /// behind earlier input while the kernel buffer is full (the parse thread
    /// drains the queue); input is never dropped. Input to the focused pane
    /// holds its window's slow tick until its echo is painted. Then asks for
    /// a draw (echo fallback), paced like output when the pane is unfocused
    /// (mouse reports). Debug builds also append the bytes to
    /// `TILILIX_PTY_LOG`.
    pub(super) fn send_pty_bytes(&self, bytes: Vec<u8>) {
        self.send_input(&bytes, true);
    }

    /// Arms a single-shot re-read of the derived title (key press, focus-in, output),
    /// unless a program sent a title or one is already pending. This catches a program
    /// that prints nothing after it starts (`sleep`), which no output wake would. Nothing
    /// runs while the pane is idle; the closure holds a weak reference.
    pub(super) fn arm_title_refresh(&self) {
        let title_sent = !self.current_title.borrow().is_empty();
        let pending = self.title_refresh.borrow().is_some();
        if !should_arm_title_refresh(title_sent, pending) {
            return;
        }
        let weak = self.obj().downgrade();
        let id = glib::timeout_add_local_once(TITLE_REFRESH_DELAY, move || {
            if let Some(widget) = weak.upgrade() {
                widget.imp().title_refresh.borrow_mut().take();
                widget.refresh_derived_title();
            }
        });
        *self.title_refresh.borrow_mut() = Some(id);
    }

    /// Cancels the pending title refresh, if any.
    pub(in crate::terminal_widget) fn stop_title_refresh(&self) {
        let id = self.title_refresh.borrow_mut().take();
        if let Some(id) = id {
            id.remove();
        }
    }

    /// The body of both senders; `logged` picks the writer entry point.
    fn send_input(&self, bytes: &[u8], logged: bool) {
        let Some(writer) = self.io.writer.borrow().clone() else {
            return;
        };
        let written = if logged {
            writer.write_input(bytes)
        } else {
            writer.write_unlogged_input(bytes)
        };
        if let Err(e) = written {
            self.note_write_error(&e);
        }
        if self.is_focused_pane() {
            self.note_input();
        }
        // Echo fallback: the draw does its own lock and dirty-row copy, so an echo
        // is painted even if the wake callback has not been dispatched yet.
        self.request_output_draw();
    }

    /// Tells the terminal whether the pane has the keyboard and, when the
    /// program enabled focus reporting (DECSET 1004) and the focus changed,
    /// writes `CSI I` / `CSI O`. Not input: no echo wait, no draw.
    pub(in crate::terminal_widget) fn report_focus(&self, focused: bool) {
        let Some(shared) = self.shared.borrow().clone() else {
            return;
        };
        let Some(replies) = shared.with_terminal(LockSite::Other, |t| {
            t.set_focused(focused);
            let mut replies = Replies::default();
            t.take_replies(&mut replies);
            replies
        }) else {
            return;
        };
        let Some(writer) = self.io.writer.borrow().clone() else {
            return;
        };
        for report in replies.iter() {
            if let Err(e) = writer.write_input(report) {
                self.note_write_error(&e);
                break;
            }
        }
    }

    /// Input reached the focused pane: remembers the feed count at its first
    /// unanswered input and opens its window's echo wait.
    fn note_input(&self) {
        if self.frame.echo_fed.get().is_none() {
            let fed = self.shared.borrow().as_ref().map_or(0, |s| s.fed_count());
            self.frame.echo_fed.set(Some(fed));
        }
        if let Some(window) = self.pacing_window() {
            window.pacer_input(&self.obj());
        }
    }

    /// Queues each terminal reply whole, or drops it whole past the reply cap.
    #[cfg(test)]
    pub(super) fn write_replies<'a>(&self, replies: impl IntoIterator<Item = &'a [u8]>) {
        let Some(writer) = self.io.writer.borrow().clone() else {
            return;
        };
        for reply in replies {
            if let Err(e) = writer.write_reply(reply) {
                self.note_write_error(&e);
                break;
            }
        }
    }

    /// Main-thread wake callback (`G_PRIORITY_HIGH_IDLE`): applies what was merged
    /// since the last wake in a fixed order, then asks for one draw (through
    /// the window's pacer) unless the last painted snapshot already holds
    /// every feed or the program holds its frame (mode 2026), which arms the
    /// hold's deadline timer instead. Takes no terminal lock
    /// (under a flood each take waits behind a parse slice, and re-posted wakes
    /// would starve the paint); the draw's snapshot moves the scrollbar and
    /// pointer shape. Pokes the search maintainer. `shell-exited` comes
    /// after this wake's other events, and nothing runs after it (its
    /// handler may close the pane).
    /// Does nothing once `dispose` has stopped the parse thread.
    pub(super) fn on_wake(&self) {
        use tililix_term::events::AppliedEvent;

        // dispose has run: a wake posted just before it carries nothing to show.
        if self.io.parse.borrow().is_none() {
            return;
        }
        let Some(shared) = self.shared.borrow().clone() else {
            return;
        };
        let batch = shared.begin_wake_apply();
        #[cfg(feature = "bench")]
        {
            if let Some(tap) = self.bench.borrow().tap() {
                tap.drain_to_log();
            }
            let writer = self.io.writer.borrow().as_ref().map(|w| w.stats());
            self.bench.borrow_mut().queue_stats(
                self.pane_number.get().unwrap_or(0),
                writer,
                shared.event_stats(),
            );
        }
        let obj = self.obj();
        obj.note_output(shared.bytes_fed());
        self.note_maintain_output(shared.bytes_fed());
        for event in batch.into_ordered() {
            match event {
                // pwd and the shaders' copy of its path are stored on the parse thread.
                AppliedEvent::PwdChanged => {
                    self.osc7_seen.set(true);
                    obj.note_shader_event(ShaderEvent::Directory);
                }
                AppliedEvent::Title(title) => {
                    *self.current_title.borrow_mut() = title.clone();
                    obj.note_shader_event(ShaderEvent::Title);
                    obj.emit_by_name::<()>("title-changed", &[&title]);
                }
                AppliedEvent::Progress(state) => {
                    let (kind, value) = crate::notifications::encode_progress(state);
                    obj.emit_by_name::<()>("progress", &[&kind, &value]);
                }
                AppliedEvent::Notification(note) => {
                    obj.note_shader_event(ShaderEvent::Notification);
                    obj.emit_by_name::<()>("desktop-notification", &[&note.title, &note.body]);
                }
                AppliedEvent::Bell => {
                    obj.note_shader_event(ShaderEvent::Bell);
                    obj.emit_by_name::<()>("bell", &[]);
                }
                AppliedEvent::ClipboardWrite(write) => self.apply_clipboard_write(write),
                AppliedEvent::ClipboardReadCancelled(id) => self.cancel_clipboard_read(id),
                AppliedEvent::ClipboardRead(read) => self.apply_clipboard_read(read),
                AppliedEvent::Exited => {
                    log::info!("shell exited, emitting shell-exited signal");
                    obj.emit_by_name::<()>("shell-exited", &[]);
                    return;
                }
            }
        }
        // Stock bash on Ubuntu/Debian/Fedora sends no OSC 7, and Fedora's login shell no title
        // either: every batch of output may be a new prompt, so re-read the shell's directory.
        // Not rate-limited on purpose: the prompt is the last wake after a `cd`.
        if directory_follows_shell(self.osc7_seen.get(), || obj.foreground_job().is_some()) {
            obj.note_shader_event(ShaderEvent::Directory);
        }
        obj.refresh_derived_title();
        self.arm_title_refresh();
        // The maintainer reads the new rows (a hidden pane's pokes are spaced out by it).
        self.search_poke();
        // A frame already in flight usually copied this output: draw only for newer feeds.
        if !self.is_visible() || !shared.has_unpainted_output(self.frame.painted_fed.get()) {
            return;
        }
        // The program holds its frame: the hold's end (its own wake) or the
        // deadline draws. A pane that has not drawn since the hold began has
        // no timer yet, so arm it here.
        if let Some(since) = self.young_hold() {
            self.track_hold_deadline(true, Some(since));
            return;
        }
        #[cfg(test)]
        self.frame.wake_draws.set(self.frame.wake_draws.get() + 1);
        self.request_output_draw();
    }

    /// Logs this pane's first failed write; the program is gone and the pane closes at EOF.
    fn note_write_error(&self, e: &tililix_pty::PtyError) {
        if !self.io.write_failed.replace(true) {
            log::warn!("PTY write failed, the program no longer receives input: {e}");
        }
    }
}

/// This machine's host name, which a local OSC 7 report may carry; read once.
fn local_hostname() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| glib::host_name().to_string())
}

impl crate::terminal_widget::TerminalWidget {
    /// Feeds `data` synchronously on the main thread, through the same lock,
    /// reply path and apply path as the parse thread (a test seam).
    #[cfg(test)]
    pub(crate) fn process_output(&self, data: &[u8]) {
        let imp = self.imp();
        let Some(shared) = imp.shared.borrow().clone() else {
            return;
        };
        let mut scratch = tililix_term::parse::FeedScratch::default();
        let Some(mut term) = shared.lock() else {
            return;
        };
        tililix_term::parse::feed_locked(&mut term, data, local_hostname(), &mut scratch);
        term.note_fed(data.len());
        drop(term);
        imp.write_replies(scratch.replies.iter());
        shared.merge_events(&mut scratch.events);
        imp.on_wake();
    }

    /// Runs the wake callback while another thread holds the terminal lock
    /// for `held`; returns how long the callback took. A callback that takes
    /// the lock waits out most of `held`.
    #[cfg(test)]
    pub(crate) fn wake_while_terminal_locked(
        &self,
        held: std::time::Duration,
    ) -> std::time::Duration {
        let imp = self.imp();
        let shared = imp.shared.borrow().clone().expect("the terminal exists");
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _guard = shared.lock().expect("the terminal lock");
            locked_tx.send(()).expect("the test waits");
            std::thread::sleep(held);
        });
        locked_rx.recv().expect("the holder locked the terminal");
        let started = std::time::Instant::now();
        imp.on_wake();
        let took = started.elapsed();
        holder.join().expect("the holder thread");
        took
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

    /// The directory the shaders see: the shell's last OSC 7 report (any host), as the parse
    /// thread stored it, empty when none or once the terminal is gone. A pane whose shell never
    /// sent one gets the shell's `/proc` directory instead (see [`shader_directory`]).
    pub(crate) fn directory_path(&self) -> Vec<u8> {
        let imp = self.imp();
        let reported = imp
            .shared
            .borrow()
            .as_ref()
            .map_or_else(Vec::new, |shared| shared.directory_path());
        shader_directory(imp.osc7_seen.get(), reported, || self.child_dir())
    }

    /// The `/proc` directory of the job in the foreground on this pane's PTY.
    pub(crate) fn child_dir(&self) -> Option<std::path::PathBuf> {
        self.imp().io.pty_process.borrow().as_ref()?.cwd()
    }

    /// The command this pane's shell is running, if it is not at its prompt;
    /// see [`tililix_pty::PtyProcess::foreground_job`].
    pub(crate) fn foreground_job(&self) -> Option<tililix_pty::ForegroundJob> {
        self.imp()
            .io
            .pty_process
            .borrow()
            .as_ref()?
            .foreground_job()
    }

    /// The pane's own process name when it is not a shell: a command that replaced the
    /// shell (`exec sleep`, `-e vim`) holds the foreground itself, so it reads as no job.
    fn child_program_name(&self) -> Option<String> {
        let name = self.imp().io.pty_process.borrow().as_ref()?.child_name()?;
        (!is_shell_name(&name)).then_some(name)
    }

    /// Re-derives the Konsole-style title (see [`derived_title`]) when no program sent one,
    /// and emits `title-changed` only when its text changed. Costs one `tcgetpgrp` plus one
    /// `/proc` read, and nothing once a title was sent. Runs on each output wake and from
    /// the interaction timer (`arm_title_refresh`).
    pub(super) fn refresh_derived_title(&self) {
        let imp = self.imp();
        if !imp.current_title.borrow().is_empty() {
            return;
        }
        let job = self.foreground_job();
        let exec_name = match job {
            Some(_) => None,
            None => self.child_program_name(),
        };
        let Some(title) = derived_title(
            job.as_ref()
                .map(|job| job.name.as_deref())
                .or(exec_name.as_deref().map(Some)),
            || self.child_dir(),
            Some(&glib::home_dir()),
        ) else {
            return;
        };
        if *imp.derived_title.borrow() == title {
            return;
        }
        *imp.derived_title.borrow_mut() = title.clone();
        self.emit_by_name::<()>("title-changed", &[&title]);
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

    /// Writes `bytes` to the PTY as plain bytes (`send_pty_bytes`): no key instant is
    /// recorded, so cell ages read their echo as written, never typed. Test-only.
    #[cfg(test)]
    pub(crate) fn send_bytes(&self, bytes: &[u8]) {
        self.imp().send_pty_bytes(bytes.to_vec());
    }

    /// Writes `bytes` the way a key press does (`send_typed_bytes`): the key instant is
    /// recorded, so their echo can be typed. Test-only.
    #[cfg(test)]
    pub(crate) fn type_keys(&self, bytes: &[u8]) {
        self.imp().send_typed_bytes(bytes.to_vec());
    }
}

/// Whether an output wake should re-read the shell's `/proc` directory: only without any
/// OSC 7 report and with the shell at its prompt. While a job runs (vim sets a title, `make`
/// prints) the last known directory stays instead of flipping to a job's or to none. The
/// unchanged-path case costs one `tcgetpgrp` and one `readlink`: the shaders ignore it.
fn directory_follows_shell(osc7_seen: bool, job_running: impl FnOnce() -> bool) -> bool {
    !osc7_seen && !job_running()
}

/// Whether `name` (a `comm`) is a login shell listed in `/etc/shells`; read once.
fn is_shell_name(name: &str) -> bool {
    static SHELLS: OnceLock<Vec<String>> = OnceLock::new();
    let shells = SHELLS.get_or_init(|| {
        let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
        shell_names(&listed)
    });
    shells.iter().any(|shell| shell == name)
}

/// The program names `/etc/shells` lists (its path lines' basenames, `#` comments skipped).
fn shell_names(listed: &str) -> Vec<String> {
    listed
        .lines()
        .filter(|line| line.starts_with('/'))
        .filter_map(|path| path.rsplit('/').next())
        .map(str::to_owned)
        .collect()
}

/// How long after a key press, focus-in or output the derived title is re-read, as
/// Konsole's single-shot interaction timer does (it uses 2 s; 1 s here).
const TITLE_REFRESH_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether an interaction should arm the derived-title refresh: only while no program sent
/// a title and none is already pending (a pending one keeps its deadline).
fn should_arm_title_refresh(title_sent: bool, pending: bool) -> bool {
    !title_sent && !pending
}

/// The title for a pane no program titled, as Konsole's `%d : %n` does from `/proc`: the
/// foreground program's name, else the idle shell's directory with home as `~`.
///
/// `job` is `None` at the prompt, `Some(None)` for a program whose name could not be read.
/// `None` result: unknown, so the caller keeps the last title.
fn derived_title(
    job: Option<Option<&str>>,
    shell_dir: impl FnOnce() -> Option<std::path::PathBuf>,
    home: Option<&std::path::Path>,
) -> Option<String> {
    match job {
        Some(name) => name.filter(|n| !n.is_empty()).map(str::to_owned),
        None => shell_dir().map(|dir| crate::close_confirm::shown_dir(&dir, home)),
    }
}

/// The directory a pane's shaders get: the OSC 7 report once the shell has ever sent one
/// (even an empty, clearing one), else `shell_dir` (`None`: unknown, so empty).
fn shader_directory(
    osc7_seen: bool,
    reported: Vec<u8>,
    shell_dir: impl FnOnce() -> Option<std::path::PathBuf>,
) -> Vec<u8> {
    use std::os::unix::ffi::OsStringExt;
    if osc7_seen {
        return reported;
    }
    shell_dir().map_or_else(Vec::new, |dir| dir.into_os_string().into_vec())
}

#[cfg(test)]
mod shader_directory_tests {
    use super::shader_directory;
    use std::path::PathBuf;

    #[test]
    fn without_an_osc_7_report_the_shells_proc_directory_is_used() {
        let got = shader_directory(false, Vec::new(), || Some(PathBuf::from("/srv/proj")));
        assert_eq!(got, b"/srv/proj");
        assert!(shader_directory(false, Vec::new(), || None).is_empty());
    }

    #[test]
    fn an_idle_shell_is_titled_by_its_directory_with_home_as_tilde() {
        let home = PathBuf::from("/srv/me");
        let title =
            |dir: &str| super::derived_title(None, || Some(PathBuf::from(dir)), Some(&home));
        assert_eq!(title("/srv/me").as_deref(), Some("~"));
        assert_eq!(title("/srv/me/Projets").as_deref(), Some("~/Projets"));
        assert_eq!(title("/srv/mexico").as_deref(), Some("/srv/mexico"));
        assert_eq!(title("/etc").as_deref(), Some("/etc"));
        assert_eq!(super::derived_title(None, || None, Some(&home)), None);
    }

    #[test]
    fn a_title_refresh_is_armed_once_and_only_without_a_sent_title() {
        assert!(super::should_arm_title_refresh(false, false));
        assert!(!super::should_arm_title_refresh(false, true));
        assert!(!super::should_arm_title_refresh(true, false));
        assert!(!super::should_arm_title_refresh(true, true));
    }

    #[test]
    fn shell_names_are_the_basenames_of_the_listed_paths() {
        let listed = "# comment\n/bin/sh\n/usr/bin/bash\n\n/bin/zsh\n";
        assert_eq!(super::shell_names(listed), ["sh", "bash", "zsh"]);
    }

    #[test]
    fn a_running_program_is_titled_by_its_name_without_reading_the_directory() {
        let never = || -> Option<PathBuf> { panic!("a job runs: no directory lookup") };
        assert_eq!(
            super::derived_title(Some(Some("nano")), never, None).as_deref(),
            Some("nano")
        );
        assert_eq!(super::derived_title(Some(None), never, None), None);
        assert_eq!(super::derived_title(Some(Some("")), never, None), None);
    }

    #[test]
    fn a_wake_rereads_only_without_osc_7_and_at_the_prompt() {
        assert!(super::directory_follows_shell(false, || false));
        assert!(
            !super::directory_follows_shell(false, || true),
            "a job runs"
        );
        let never = || -> bool { panic!("no job lookup once OSC 7 was seen") };
        assert!(!super::directory_follows_shell(true, never));
    }

    #[test]
    fn a_launch_built_for_the_other_mode_is_converted_not_dropped() {
        use tililix_pty::wire::{LaunchKind, LaunchSpec};
        let spec = tililix_pty::PaneLaunch::Agent(LaunchSpec {
            kind: LaunchKind::Shell {
                shell: Some("/bin/sh".into()),
            },
            cwds: vec!["/tmp".into()],
            strict: false,
        });
        let local = spec.to_local().expect("a local launch");
        assert_eq!(local.cwd(), std::path::Path::new("/tmp"));
        let back = tililix_pty::PaneLaunch::Local(local).to_spec();
        assert!(!back.strict);
    }

    #[test]
    fn once_an_osc_7_report_arrived_it_stays_authoritative() {
        let never = || -> Option<PathBuf> { panic!("/proc must not be read") };
        assert_eq!(
            shader_directory(true, b"/home/u".to_vec(), never),
            b"/home/u"
        );
        assert!(
            shader_directory(true, Vec::new(), never).is_empty(),
            "a clearing report"
        );
    }
}

#[cfg(test)]
mod wake_tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    /// No loop owns the context (display tests between iterations, app
    /// shutdown): the closure must still wait for the context's loop, never
    /// run inline on the posting (parse) thread.
    #[test]
    fn a_wake_never_runs_on_the_posting_thread() {
        let ctx = glib::MainContext::new();
        let ran = Arc::new(AtomicBool::new(false));
        ctx.with_thread_default(|| {
            let ran = ran.clone();
            super::post_wake(&ctx, move || ran.store(true, Ordering::SeqCst));
        })
        .expect("the context is free");
        assert!(!ran.load(Ordering::SeqCst), "the wake ran inline");
        while ctx.iteration(false) {}
        assert!(ran.load(Ordering::SeqCst), "the wake never ran");
    }
}

#[cfg(test)]
mod agent_env_tests {
    use super::agent_env;

    #[test]
    fn an_agent_pane_is_sent_the_overlay_and_asks_the_agent_for_term() {
        let env = agent_env(Some(3), true);
        assert!(env.auto_term);
        let has = |k: &str| env.set.iter().any(|(name, _)| name == k);
        assert!(env.set.contains(&("TILILIX_PANE".into(), "3".into())));
        assert!(env.set.contains(&("COLORTERM".into(), "truecolor".into())));
        assert!(env.set.contains(&("TERM_PROGRAM".into(), "tililix".into())));
        assert!(has("TERM_PROGRAM_VERSION") && has("TERM_FEATURES"));
        assert!(!has("TERM") && !has("TERMINFO") && !has("TERMINFO_DIRS"));
        assert!(env.unset_prefixes.contains(&"GHOSTTY_".into()));
        assert!(env.unset_prefixes.contains(&"ALACRITTY_".into()));
        assert!(
            env.unset.contains(&"KITTY_WINDOW_ID".into()),
            "foreign terminals are stripped"
        );
        assert!(env.unset.contains(&"TILILIX_PANE".into()));
        let denied = agent_env(Some(3), false);
        let features = |e: &tililix_pty::wire::EnvSpec| {
            e.set
                .iter()
                .find(|(k, _)| k == "TERM_FEATURES")
                .map(|(_, v)| v.clone())
        };
        assert_ne!(
            features(&env),
            features(&denied),
            "the clipboard policy shows in TERM_FEATURES"
        );
    }
}
