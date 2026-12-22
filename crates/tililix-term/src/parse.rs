//! The per-pane parse thread: it does all of a pane's PTY I/O and feeds the
//! terminal one `FEED_SLICE` per lock hold, so the main thread waits at most one slice.

use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use tililix_pty::eventfd::EventFd;
use tililix_pty::reader::{poll_master_for, PtyReader, ReadOutcome};
use tililix_pty::writer::PtyWriter;
use tililix_pty::PtyError;

use crate::events::TerminalEvent;
use crate::shared::TerminalShared;
pub use crate::term::Replies;
use crate::term::{Term, MAX_PARKED_BYTES};
use crate::wake::WakeSink;
use tililix_engine::effects::RequestId;

/// Bytes fed per terminal-lock hold: the main thread's worst wait is one slice's parse. Tunable.
pub const FEED_SLICE: usize = 16 * 1024;
/// The single read buffer, allocated once per thread; a flood waits in the kernel, not here.
pub const READ_BUF_LEN: usize = 256 * 1024;
/// Parse thread stack; the read buffer lives on the heap.
pub const PARSE_STACK_SIZE: usize = 256 * 1024;
/// Thread name is this plus the pane number (Linux keeps 15 bytes: panes ≥ 10 are cut).
pub const THREAD_NAME_PREFIX: &str = "tililix-parse-";

/// Buffers reused for every slice, so steady-state parsing allocates nothing.
#[derive(Debug, Default)]
pub struct FeedScratch {
    pub replies: Replies,
    pub events: Vec<TerminalEvent>,
}

/// One feed step under the lock: feed (parked input first), apply pwd reports, drain events and
/// replies into `scratch`. Shared by the parse loop and the GTK test seam `process_output`.
///
/// A Kitty file read or decode suspends the feed. With a request sink installed
/// ([`Term::set_request_sink`]) the unconsumed rest is parked in the `Term` and fed before anything
/// newer once the request is answered; without one the request is cancelled and the feed goes on, so
/// no input is ever stuck. `scratch.replies` holds only this step's replies afterwards;
/// `scratch.events` is appended to, and the caller empties it with `TerminalShared::merge_events`.
pub fn feed_locked(term: &mut Term, slice: &[u8], hostname: &str, scratch: &mut FeedScratch) {
    match term.take_parked() {
        Some(mut parked) => {
            // Appended in place: a request that stays unanswered costs one memcpy per slice, never a
            // re-copy of what waits.
            parked.bytes.extend_from_slice(slice);
            let mut from = 0usize;
            let mut on = parked.on;
            // Over the cap, the request holding the input is cancelled and the feed goes on; a later
            // request in the same bytes may hold it again, so repeat until the rest fits.
            let mut over = parked.bytes.len() > MAX_PARKED_BYTES;
            loop {
                if over {
                    log::warn!(
                        "cancelled a Kitty request that held over {MAX_PARKED_BYTES} bytes of input unanswered"
                    );
                    term.cancel_request(on);
                }
                let rest = parked.bytes.get(from..).unwrap_or_default();
                match feed_all(term, rest) {
                    None => {
                        from = parked.bytes.len();
                        break;
                    }
                    Some((at, id)) => {
                        from = from.saturating_add(at);
                        on = id;
                        over = parked.bytes.len().saturating_sub(from) > MAX_PARKED_BYTES;
                        if !over {
                            break;
                        }
                    }
                }
            }
            if from < parked.bytes.len() {
                parked.bytes.drain(..from);
                parked.on = on;
                term.restore_parked(parked);
            }
        }
        None => {
            if let Some((from, on)) = feed_all(term, slice) {
                term.park(slice.get(from..).unwrap_or_default(), on);
            }
        }
    }
    let first_new = scratch.events.len();
    term.drain_events_into(&mut scratch.events);
    term.take_replies(&mut scratch.replies);
    for event in scratch.events.get(first_new..).unwrap_or_default() {
        if let TerminalEvent::PwdReported(raw) = event {
            apply_pwd_report(term, raw, hostname);
        }
    }
}

/// Feeds `bytes` through every suspension that has no one to serve it. At one that has, returns where
/// the unfed rest starts and the request it waits on.
fn feed_all(term: &mut Term, bytes: &[u8]) -> Option<(usize, RequestId)> {
    let mut at = 0usize;
    loop {
        let rest = bytes.get(at..).unwrap_or_default();
        let fed = term.feed(rest);
        at = at.saturating_add(fed.consumed);
        let id = fed.suspended?;
        if term.has_request_sink() {
            return Some((at, id));
        }
        term.cancel_unserved(id);
        if at >= bytes.len() {
            return None;
        }
    }
}

/// Stores a valid local OSC 7 / OSC 9;9 report in `term`, or clears it on an
/// empty one; remote, malformed or possibly truncated reports leave it alone.
///
/// Runs on the parse thread under the lock, so `current_dir()` is never stale
/// while a wake is pending. `hostname` is looked up once, at thread start.
pub fn apply_pwd_report(term: &mut Term, raw: &[u8], hostname: &str) {
    use tililix_core::osc7::{parse, PwdReport};
    match parse(raw, hostname) {
        Some(PwdReport::Set(dir)) => term.set_pwd(Some(&dir)),
        Some(PwdReport::Clear) => term.set_pwd(None),
        None => log::debug!(
            "ignored OSC 7 report {:?}",
            String::from_utf8_lossy(&raw[..raw.len().min(256)])
        ),
    }
}

/// Bench only: sees each fed slice on the parse thread while the terminal lock
/// is held. Must not block and must not do I/O: implementations buffer in memory.
pub trait FeedTap: Send + Sync {
    fn on_fed(&self, slice: &[u8]);
}

/// What the parse thread knows about its pane; owned by the thread.
pub struct ParseConfig {
    pub pane: u32,
    /// This machine's host name, which a local OSC 7 report may carry.
    pub hostname: String,
    pub wake: Arc<dyn WakeSink>,
    pub tap: Option<Arc<dyn FeedTap>>,
    /// Called once on the parse thread with its kernel tid, after the thread reset its nice
    /// (so the reset never undoes a boost). Must not block.
    pub on_started: Option<Box<dyn FnOnce(u64) + Send>>,
}

/// The pane's PTY I/O. The main thread writes keystrokes through the same `writer`;
/// `wakeup` is both the writer's `WriteSignal` and the shutdown line.
pub struct ParseIo {
    pub master: Arc<OwnedFd>,
    pub writer: Arc<PtyWriter>,
    pub wakeup: Arc<EventFd>,
}

/// Owner's handle on a pane's parse thread. Stopping it never waits for the thread.
pub struct ParseThread {
    wakeup: Arc<EventFd>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ParseThread {
    /// Spawns `tililix-parse-<pane>` (256 KiB stack). The thread resets its nice to 0, then
    /// hands its kernel tid to `config.on_started`, so its owner can raise it above nice-0 work.
    pub fn spawn(
        shared: Arc<TerminalShared>,
        io: ParseIo,
        config: ParseConfig,
    ) -> std::io::Result<Self> {
        let mut config = config;
        let on_started = config.on_started.take();
        let wakeup = io.wakeup.clone();
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop = shutdown.clone();
        let handle = std::thread::Builder::new()
            .name(format!("{THREAD_NAME_PREFIX}{}", config.pane))
            .stack_size(PARSE_STACK_SIZE)
            .spawn(move || run(&shared, &io, &config, on_started, &stop))?;
        Ok(Self {
            wakeup,
            shutdown,
            handle: Some(handle),
        })
    }

    /// Sets the flag, signals the eventfd, hands the JoinHandle to the reaper. Never joins.
    ///
    /// The thread then exits without posting an `exited` marker: a stop is
    /// not a shell exit.
    pub fn shutdown(mut self) {
        self.stop();
    }

    /// Flag first, then the signal: the woken thread always sees the flag.
    fn stop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.shutdown.store(true, Ordering::Release);
            self.wakeup.signal();
            crate::reaper::hand_off(handle);
        }
    }
}

impl Drop for ParseThread {
    /// Same as `shutdown` when it has not run yet.
    fn drop(&mut self) {
        self.stop();
    }
}

/// How a feed ended.
enum Flow {
    Continue,
    /// The owner asked the thread to stop: exit without an `exited` marker.
    Shutdown,
    /// The lock was refused (a bug): end like an EOF so the pane closes.
    Broken,
}

/// The loop: poll with no lock held, drain queued writes, read once into the
/// one buffer, feed it slice by slice.
///
/// EOF, EIO and other errors end it like a shell exit: everything read is fed,
/// then `exited` is marked after the last events and one final wake is posted.
fn run(
    shared: &TerminalShared,
    io: &ParseIo,
    config: &ParseConfig,
    on_started: Option<Box<dyn FnOnce(u64) + Send>>,
    shutdown: &AtomicBool,
) {
    if let Err(e) = tililix_pty::sched::reset_thread_nice() {
        log::debug!("parse thread {} keeps its inherited nice: {e}", config.pane);
    }
    if let Some(started) = on_started {
        started(tililix_pty::sched::current_tid());
    }
    let reader = PtyReader::new(io.master.clone());
    let mut buf = vec![0u8; READ_BUF_LEN];
    let mut feeder = Feeder {
        shared,
        io,
        config,
        scratch: FeedScratch::default(),
        write_failed: false,
        parked: false,
    };
    loop {
        // While a request holds input, the PTY is left unread so a program that never gets its
        // answer is stopped by the kernel buffer instead of growing the parked input.
        let ready = match poll_master_for(
            io.master.as_fd(),
            !feeder.parked,
            io.writer.has_pending(),
            &io.wakeup,
        ) {
            Ok(ready) => ready,
            Err(e) => {
                log::warn!("parse thread {}: {e}", config.pane);
                break;
            }
        };
        if ready.woken {
            // Reset before the next `has_pending`: a signal after it re-wakes the poll.
            io.wakeup.reset();
            if shutdown.load(Ordering::Acquire) {
                return;
            }
            // An answer, a cancel or a resize may have freed the parked input.
            if feeder.parked {
                match feeder.feed(&[], shutdown) {
                    Flow::Continue => {}
                    Flow::Shutdown => return,
                    Flow::Broken => break,
                }
            }
        }
        if ready.writable {
            feeder.drain_writes();
        }
        if ready.readable {
            match reader.read(&mut buf) {
                Ok(ReadOutcome::Data(n)) => match feeder.feed(&buf[..n], shutdown) {
                    Flow::Continue => {}
                    Flow::Shutdown => return,
                    Flow::Broken => break,
                },
                Ok(ReadOutcome::WouldBlock) => {}
                Ok(ReadOutcome::Eof) => break,
                Err(e) => {
                    log::warn!("parse thread {}: {e}", config.pane);
                    break;
                }
            }
        }
    }
    shared.mark_exited();
    if shared.request_wake() {
        config.wake.wake();
    }
}

/// Per-thread feed state: the reused scratch buffers and the log-once flag for write errors.
struct Feeder<'a> {
    shared: &'a TerminalShared,
    io: &'a ParseIo,
    config: &'a ParseConfig,
    scratch: FeedScratch,
    write_failed: bool,
    /// Input waits behind a Kitty request; the PTY is not read until it resumes.
    parked: bool,
}

impl Feeder<'_> {
    /// Feeds `data` (nothing, to resume parked input) per lock hold, writing replies and
    /// merging events after each release.
    fn feed(&mut self, data: &[u8], shutdown: &AtomicBool) -> Flow {
        let Self {
            shared,
            io,
            config,
            scratch,
            write_failed,
            parked,
        } = self;
        // An empty `data` still runs one step: the parked input goes first.
        let mut at = 0usize;
        loop {
            let slice = data
                .get(at..(at + FEED_SLICE).min(data.len()))
                .unwrap_or_default();
            at += slice.len();
            if shutdown.load(Ordering::Acquire) {
                return Flow::Shutdown;
            }
            let Some(mut term) = shared.lock_as_feeder() else {
                log::error!(
                    "parse thread {}: the terminal lock was refused",
                    config.pane
                );
                return Flow::Broken;
            };
            feed_locked(&mut term, slice, &config.hostname, scratch);
            term.note_fed(slice.len());
            *parked = term.is_parked();
            if let Some(tap) = &config.tap {
                tap.on_fed(slice);
            }
            term.release();
            for reply in scratch.replies.iter() {
                if let Err(e) = io.writer.write_reply(reply) {
                    log_write_error(write_failed, config.pane, &e);
                }
            }
            shared.merge_events(&mut scratch.events);
            if shared.request_wake() {
                config.wake.wake();
            }
            if at >= data.len() {
                return Flow::Continue;
            }
        }
    }

    /// Writes queued input and replies on POLLOUT.
    fn drain_writes(&mut self) {
        if let Err(e) = self.io.writer.drain() {
            log_write_error(&mut self.write_failed, self.config.pane, &e);
        }
    }
}

/// Logs the first PTY write error of a thread; the child has usually gone and EOF follows.
fn log_write_error(failed: &mut bool, pane: u32, e: &PtyError) {
    if !std::mem::replace(failed, true) {
        log::warn!("parse thread {pane}: PTY write failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::TermConfig;

    fn term() -> Term {
        Term::new(TermConfig::test(24, 80)).expect("term")
    }

    fn fed(bytes: &[u8]) -> (Term, FeedScratch) {
        let mut term = term();
        let mut scratch = FeedScratch::default();
        feed_locked(&mut term, bytes, "testhost", &mut scratch);
        (term, scratch)
    }

    #[test]
    fn a_flood_of_titles_keeps_the_event_buffer_bounded() {
        use crate::events::{
            PendingEvents, NOTIFICATION_BODY_CAP, NOTIFICATION_TITLE_CAP, TITLE_CAP,
        };
        let flood = "\x1b]2;x\x07".repeat(10_000);
        let (_, mut scratch) = fed(flood.as_bytes());
        let mut pending = PendingEvents::default();
        for event in scratch.events.drain(..) {
            pending.merge(event);
        }
        let bound = TITLE_CAP + 8 * (NOTIFICATION_TITLE_CAP + NOTIFICATION_BODY_CAP);
        assert!(pending.approx_bytes() < bound, "{}", pending.approx_bytes());
        assert_eq!(pending.take().title.as_deref(), Some("x"));
    }

    #[test]
    fn device_attributes_and_size_reports_come_back_as_two_replies() {
        let (_, scratch) = fed(b"\x1b[c\x1b[18t");
        let replies: Vec<&[u8]> = scratch.replies.iter().collect();
        assert_eq!(replies.len(), 2, "{replies:?}");
        assert!(replies[0].starts_with(b"\x1b[?"), "{replies:?}");
        assert!(replies[1].starts_with(b"\x1b[8;24;80"), "{replies:?}");
    }

    #[test]
    fn xtversion_is_answered() {
        let (_, scratch) = fed(b"\x1b[>q");
        assert!(
            scratch.replies.iter().any(|r| r.starts_with(b"\x1bP>|")),
            "{:?}",
            scratch.replies
        );
    }

    #[test]
    fn a_local_pwd_report_is_stored_and_still_reported() {
        let (term, scratch) = fed(b"\x1b]7;file://testhost/tmp\x07");
        assert_eq!(term.pwd().as_deref(), Some(std::path::Path::new("/tmp")));
        assert!(matches!(
            scratch.events.as_slice(),
            [TerminalEvent::PwdReported(_)]
        ));
    }

    #[test]
    fn a_remote_pwd_report_is_ignored() {
        let (term, _) = fed(b"\x1b]7;file://elsewhere/tmp\x07");
        assert_eq!(term.pwd(), None);
    }

    #[test]
    fn events_accumulate_until_merged() {
        let mut term = term();
        let mut scratch = FeedScratch::default();
        feed_locked(&mut term, b"\x07", "h", &mut scratch);
        feed_locked(&mut term, b"\x1b]2;t\x07", "h", &mut scratch);
        assert_eq!(
            scratch.events,
            [TerminalEvent::Bell, TerminalEvent::TitleChanged("t".into())]
        );
    }

    /// Every reply callback (DA, XTVERSION, size) runs fine on a parse-sized stack.
    #[test]
    fn callbacks_run_on_a_parse_thread_stack() {
        let replies = std::thread::Builder::new()
            .stack_size(PARSE_STACK_SIZE)
            .spawn(|| fed(b"\x1b[c\x1b[>q\x1b[18t").1.replies.len())
            .expect("spawn")
            .join()
            .expect("join");
        assert_eq!(replies, 3);
    }
}
