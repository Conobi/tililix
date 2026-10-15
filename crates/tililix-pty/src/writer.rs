//! Single-writer FIFO over the PTY master: every byte the child receives —
//! keystrokes, pastes, terminal replies — passes through one [`PtyWriter`].
//!
//! Each `write(2)` happens under the writer mutex, so entries never
//! interleave. Input is never dropped. Replies are dropped whole once the
//! queued reply bytes would pass [`REPLY_QUEUE_CAP`], so a program that floods
//! queries without reading its input cannot grow memory and never receives a
//! truncated escape sequence. Callers must not hold a terminal lock
//! ([`crate::lock_flag`]) while calling in.

use std::collections::VecDeque;
use std::os::unix::io::{AsFd, OwnedFd};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::PtyError;

/// Bytes of queued replies above which a new reply is dropped whole.
pub const REPLY_QUEUE_CAP: usize = 64 * 1024;

/// Minimum time between two "reply dropped" log lines.
const DROP_LOG_INTERVAL: Duration = Duration::from_secs(1);

/// Debug-assertion text: writing while holding the terminal lock would stall
/// the other thread for as long as the kernel blocks.
const LOCK_HELD: &str = "PTY write while holding the terminal lock";

/// What an entry carries: input is never dropped, replies are capped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Input,
    Reply,
}

/// Told when the queue goes from empty to non-empty, so whoever drains it
/// starts waiting for writability.
pub trait WriteSignal: Send + Sync {
    /// Called with the writer mutex held: returns at once and never calls back into the writer.
    fn queue_nonempty(&self);
}

/// Sees every entry once it is fully written. Runs on the writing thread, with the writer mutex held.
pub trait WriteObserver: Send + Sync {
    /// `bytes` is the whole entry, however many writes it took.
    fn on_written(&self, kind: EntryKind, bytes: &[u8]);
}

/// What became of an entry handed to the writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    /// The kernel took every byte before the call returned.
    Written,
    /// Some or all of it waits in the queue for the next drain.
    Queued,
    /// A reply refused whole by [`REPLY_QUEUE_CAP`]; never returned for input.
    Dropped,
}

/// Whether a drain emptied the queue or stopped at `EAGAIN`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drained {
    Empty,
    Pending,
}

/// Queue counters, read with [`PtyWriter::stats`]. `reply_high_water` never exceeds [`REPLY_QUEUE_CAP`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriterStats {
    pub queued_reply_bytes: usize,
    pub reply_high_water: usize,
    pub queued_input_bytes: usize,
    pub replies_dropped: u64,
}

/// One queued entry; its first `written` bytes already reached the kernel.
struct Entry {
    kind: EntryKind,
    bytes: Vec<u8>,
    written: usize,
}

/// Everything the writer mutex guards.
#[derive(Default)]
struct State {
    queue: VecDeque<Entry>,
    stats: WriterStats,
    last_drop_log: Option<Instant>,
    drops_since_log: u64,
    observer: Option<Arc<dyn WriteObserver>>,
    #[cfg(any(test, feature = "test-tap"))]
    tap: Option<std::sync::mpsc::Sender<Vec<u8>>>,
}

impl State {
    /// Queues `bytes[written..]` behind every earlier entry and counts it.
    fn push(&mut self, kind: EntryKind, bytes: &[u8], written: usize) {
        *self.queued_mut(kind) += bytes.len() - written;
        self.queue.push_back(Entry {
            kind,
            bytes: bytes.to_vec(),
            written,
        });
    }

    /// The queued-bytes counter of `kind`.
    fn queued_mut(&mut self, kind: EntryKind) -> &mut usize {
        match kind {
            EntryKind::Input => &mut self.stats.queued_input_bytes,
            EntryKind::Reply => &mut self.stats.queued_reply_bytes,
        }
    }

    /// Forgets every queued entry: the program is gone, nothing will read them.
    fn clear(&mut self) {
        self.queue.clear();
        self.stats.queued_input_bytes = 0;
        self.stats.queued_reply_bytes = 0;
    }

    /// Raises the high-water mark to the reply bytes queued now.
    fn note_high_water(&mut self) {
        self.stats.reply_high_water = self
            .stats
            .reply_high_water
            .max(self.stats.queued_reply_bytes);
    }

    /// Counts a dropped reply; logs the drops at most once per [`DROP_LOG_INTERVAL`].
    fn record_drop(&mut self, now: Instant) {
        self.stats.replies_dropped += 1;
        self.drops_since_log += 1;
        if drop_log_due(self.last_drop_log, now) {
            log::warn!(
                "PTY reply queue full: dropped {} terminal replies; the program is not reading its input",
                self.drops_since_log
            );
            self.last_drop_log = Some(now);
            self.drops_since_log = 0;
        }
    }
}

/// True when no drop was logged yet or the last log is at least [`DROP_LOG_INTERVAL`] old.
fn drop_log_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|t| now.saturating_duration_since(t) >= DROP_LOG_INTERVAL)
}

/// Single-writer FIFO over the shared non-blocking master fd. Every write(2) happens under its mutex.
pub struct PtyWriter {
    fd: Arc<OwnedFd>,
    signal: Arc<dyn WriteSignal>,
    state: Mutex<State>,
}

impl PtyWriter {
    /// `fd` must be non-blocking (spawn sets `O_NONBLOCK`), or a full PTY would block the caller.
    pub fn new(fd: Arc<OwnedFd>, signal: Arc<dyn WriteSignal>) -> Self {
        Self {
            fd,
            signal,
            state: Mutex::new(State::default()),
        }
    }

    /// Keystrokes, paste: never dropped, order kept, written directly when the queue is empty.
    ///
    /// # Errors
    ///
    /// [`PtyError::Write`] when the program is gone (`EIO`, `EPIPE`).
    pub fn write_input(&self, bytes: &[u8]) -> Result<Enqueued, PtyError> {
        debug_assert!(!crate::lock_flag::inside_terminal_lock(), "{LOCK_HELD}");
        self.enqueue(EntryKind::Input, bytes, true)
    }

    /// Input that the debug `TILILIX_PTY_LOG` must not keep: the clipboard
    /// contents a program was given. Otherwise as [`Self::write_input`].
    ///
    /// # Errors
    ///
    /// [`PtyError::Write`] when the program is gone (`EIO`, `EPIPE`).
    pub fn write_unlogged_input(&self, bytes: &[u8]) -> Result<Enqueued, PtyError> {
        debug_assert!(!crate::lock_flag::inside_terminal_lock(), "{LOCK_HELD}");
        self.enqueue(EntryKind::Input, bytes, false)
    }

    /// Terminal replies: dropped whole when queued reply bytes + len > REPLY_QUEUE_CAP.
    ///
    /// # Errors
    ///
    /// [`PtyError::Write`] when the program is gone (`EIO`, `EPIPE`).
    pub fn write_reply(&self, bytes: &[u8]) -> Result<Enqueued, PtyError> {
        debug_assert!(!crate::lock_flag::inside_terminal_lock(), "{LOCK_HELD}");
        self.enqueue(EntryKind::Reply, bytes, false)
    }

    /// Writes from the queue head until EAGAIN or empty; called on writability.
    ///
    /// # Errors
    ///
    /// [`PtyError::Write`] when the program is gone (`EIO`, `EPIPE`); the
    /// queue is cleared. Callers log it once and carry on.
    pub fn drain(&self) -> Result<Drained, PtyError> {
        debug_assert!(!crate::lock_flag::inside_terminal_lock(), "{LOCK_HELD}");
        let mut state = self.lock();
        self.write_queue(&mut state)
    }

    /// True while some entry waits for a drain.
    pub fn has_pending(&self) -> bool {
        !self.lock().queue.is_empty()
    }

    /// A copy of the counters, taken under the writer mutex.
    pub fn stats(&self) -> WriterStats {
        self.lock().stats
    }

    /// Replaces the observer. It runs on the writing thread with the writer
    /// mutex held, so it must not call back into this writer.
    pub fn set_observer(&self, observer: Option<Arc<dyn WriteObserver>>) {
        self.lock().observer = observer;
    }

    /// Diverts every later write to the receiver; the child stops receiving
    /// bytes. Entries queued before the call still drain to the fd.
    #[cfg(any(test, feature = "test-tap"))]
    pub fn tap(&self) -> std::sync::mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.lock().tap = Some(tx);
        rx
    }

    /// The state; a panic elsewhere while it was held does not disable the writer.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes from the head until the queue is empty or the kernel refuses
    /// more. A head entry already partly written is always finished first.
    fn write_queue(&self, state: &mut State) -> Result<Drained, PtyError> {
        while let Some(head) = state.queue.front_mut() {
            let result =
                crate::ffi::write_nonblocking(self.fd.as_fd(), &head.bytes[head.written..]);
            let n = match result {
                Ok(Some(n)) if n > 0 => n,
                Ok(_) => return Ok(Drained::Pending),
                Err(e) => {
                    state.clear();
                    return Err(PtyError::Write(e));
                }
            };
            head.written += n;
            let (kind, done) = (head.kind, head.written == head.bytes.len());
            *state.queued_mut(kind) -= n;
            if done {
                let entry = state.queue.pop_front().expect("the head was just written");
                if let Some(observer) = &state.observer {
                    observer.on_written(entry.kind, &entry.bytes);
                }
            }
        }
        Ok(Drained::Empty)
    }

    /// Shared by both entry kinds, under the writer mutex: behind a non-empty
    /// queue the entry waits its turn; otherwise it is written at once and only
    /// what the kernel refuses is queued, which signals the drainer. A reply
    /// that would push queued reply bytes past [`REPLY_QUEUE_CAP`] is refused
    /// before any byte is written; entries already queued are never dropped.
    /// `logged` input is also appended to the debug PTY log.
    fn enqueue(&self, kind: EntryKind, bytes: &[u8], logged: bool) -> Result<Enqueued, PtyError> {
        let mut state = self.lock();
        if kind == EntryKind::Reply
            && state.stats.queued_reply_bytes.saturating_add(bytes.len()) > REPLY_QUEUE_CAP
        {
            state.record_drop(Instant::now());
            return Ok(Enqueued::Dropped);
        }
        if kind == EntryKind::Input && logged {
            pty_log::record_input(bytes);
        }
        #[cfg(any(test, feature = "test-tap"))]
        if let Some(tap) = &state.tap {
            let _ = tap.send(bytes.to_vec());
            return Ok(Enqueued::Written);
        }
        if bytes.is_empty() {
            return Ok(Enqueued::Written);
        }
        if !state.queue.is_empty() {
            state.push(kind, bytes, 0);
            state.note_high_water();
            return Ok(Enqueued::Queued);
        }
        let written = match crate::ffi::write_nonblocking(self.fd.as_fd(), bytes) {
            Ok(Some(n)) => n,
            Ok(None) => 0,
            Err(e) => return Err(PtyError::Write(e)),
        };
        if written == bytes.len() {
            if let Some(observer) = &state.observer {
                observer.on_written(kind, bytes);
            }
            return Ok(Enqueued::Written);
        }
        state.push(kind, bytes, written);
        state.note_high_water();
        self.signal.queue_nonempty();
        Ok(Enqueued::Queued)
    }
}

/// Debug builds: typed input appended to the file named by `TILILIX_PTY_LOG`,
/// which is read once per process. It lets a debug session see exactly what
/// the keyboard sent.
#[cfg(debug_assertions)]
mod pty_log {
    use std::fs::File;
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::{Mutex, OnceLock, PoisonError};

    static LOG: OnceLock<Option<Mutex<File>>> = OnceLock::new();

    /// Appends `bytes`, opening the log on first use; write errors are ignored.
    pub(super) fn record_input(bytes: &[u8]) {
        let Some(file) = LOG.get_or_init(open) else {
            return;
        };
        let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = file.write_all(bytes);
    }

    /// Opens `$TILILIX_PTY_LOG` for append (mode 0600 when created); `None`
    /// when unset, or when it cannot be opened, which is logged once.
    fn open() -> Option<Mutex<File>> {
        let path = std::env::var_os("TILILIX_PTY_LOG")?;
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => Some(Mutex::new(file)),
            Err(e) => {
                log::warn!(
                    "TILILIX_PTY_LOG: failed to open {}: {e}",
                    std::path::Path::new(&path).display()
                );
                None
            }
        }
    }
}

/// Release builds log nothing.
#[cfg(not(debug_assertions))]
mod pty_log {
    /// No-op: the log exists only in debug builds.
    pub(super) fn record_input(_bytes: &[u8]) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Read};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The pipe standing in for the child takes this many bytes before EAGAIN.
    const PIPE_SIZE: usize = 4096;

    /// Counts `queue_nonempty` calls.
    #[derive(Default)]
    struct CountingSignal(AtomicUsize);

    impl WriteSignal for CountingSignal {
        fn queue_nonempty(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl CountingSignal {
        /// Signals received so far.
        fn count(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    /// A writer over a one-page non-blocking pipe, its signal, and the pipe's
    /// non-blocking read end (the "child").
    fn writer() -> (PtyWriter, Arc<CountingSignal>, std::io::PipeReader) {
        let (reader, writer) = std::io::pipe().expect("pipe");
        let writer = OwnedFd::from(writer);
        crate::ffi::set_nonblocking(writer.as_fd()).expect("non-blocking write end");
        crate::ffi::set_nonblocking(reader.as_fd()).expect("non-blocking read end");
        assert_eq!(
            crate::ffi::set_pipe_size(writer.as_fd(), PIPE_SIZE).expect("F_SETPIPE_SZ"),
            PIPE_SIZE
        );
        let signal = Arc::new(CountingSignal::default());
        (
            PtyWriter::new(Arc::new(writer), signal.clone()),
            signal,
            reader,
        )
    }

    /// Everything the pipe holds right now.
    fn read_available(reader: &mut std::io::PipeReader) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => return out,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return out,
                Err(e) => panic!("pipe read failed: {e}"),
            }
        }
    }

    /// `PtyWriter` crosses threads: the main thread, the drainer, later the parse thread.
    #[test]
    fn the_writer_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<PtyWriter>();
    }

    #[test]
    fn input_on_an_empty_queue_is_written_at_once() {
        let (w, signal, mut reader) = writer();
        assert_eq!(w.write_input(b"ls\r").expect("write"), Enqueued::Written);
        assert_eq!(read_available(&mut reader), b"ls\r");
        assert!(!w.has_pending());
        assert_eq!(signal.count(), 0, "nothing queued, nothing to signal");
    }

    /// A paste larger than the kernel buffer keeps its tail queued; only the
    /// empty -> non-empty transition signals the drainer.
    #[test]
    fn input_the_kernel_refuses_is_queued_and_signalled_once() {
        let (w, signal, _reader) = writer();
        let paste = vec![b'p'; 3 * PIPE_SIZE];
        assert_eq!(w.write_input(&paste).expect("paste"), Enqueued::Queued);
        assert!(w.has_pending());
        assert_eq!(
            w.write_input(b"\x03").expect("ctrl-c"),
            Enqueued::Queued,
            "behind the paste"
        );
        assert_eq!(signal.count(), 1);
        let stats = w.stats();
        assert_eq!(stats.queued_input_bytes, paste.len() + 1 - PIPE_SIZE);
        assert_eq!(stats.queued_reply_bytes, 0);
    }

    /// Alternates the child reading the pipe and the writer draining, until
    /// the queue is empty; returns every byte the child received.
    fn drain_all(writer: &PtyWriter, reader: &mut std::io::PipeReader) -> Vec<u8> {
        let mut out = read_available(reader);
        while writer.drain().expect("drain") == Drained::Pending {
            out.extend(read_available(reader));
        }
        out.extend(read_available(reader));
        out
    }

    #[test]
    fn draining_an_empty_queue_reports_empty() {
        let (w, _signal, _reader) = writer();
        assert_eq!(w.drain().expect("drain"), Drained::Empty);
    }

    /// Keystrokes typed during a paste land after it, never inside it or
    /// between its bracketed-paste markers.
    #[test]
    fn keystrokes_typed_during_a_paste_land_after_it() {
        let (w, _signal, mut reader) = writer();
        let mut paste = b"\x1b[200~".to_vec();
        paste.extend(std::iter::repeat_n(b'p', 1 << 20));
        paste.extend_from_slice(b"\x1b[201~");
        assert_eq!(w.write_input(&paste).expect("paste"), Enqueued::Queued);
        w.write_input(b"\x03").expect("ctrl-c");
        w.write_input(b"x").expect("key");
        let mut expected = paste;
        expected.extend_from_slice(b"\x03x");
        let received = drain_all(&w, &mut reader);
        assert!(
            received == expected,
            "{} bytes received, {} expected, or out of order",
            received.len(),
            expected.len()
        );
        assert!(!w.has_pending());
        assert_eq!(w.stats().queued_input_bytes, 0);
    }

    /// Adversary: a program floods queries and never reads. Replies past the
    /// cap are dropped whole; the kept ones arrive whole and in order; input
    /// is still accepted.
    #[test]
    fn a_reply_flood_stays_under_the_cap_and_drops_whole_replies() {
        let (w, _signal, mut reader) = writer();
        let reply = |n: usize| format!("\x1b[?{n};22c").into_bytes();
        let mut kept = Vec::new();
        for n in 0..100_000 {
            if w.write_reply(&reply(n)).expect("reply") != Enqueued::Dropped {
                kept.push(n);
            }
        }
        let stats = w.stats();
        assert!(stats.replies_dropped > 0, "the flood never reached the cap");
        assert_eq!(stats.replies_dropped as usize + kept.len(), 100_000);
        assert!(stats.queued_reply_bytes <= REPLY_QUEUE_CAP, "{stats:?}");
        assert!(stats.reply_high_water <= REPLY_QUEUE_CAP, "{stats:?}");
        assert!(
            stats.reply_high_water > REPLY_QUEUE_CAP - 16,
            "the queue never filled: {stats:?}"
        );
        assert_eq!(
            w.write_input(b"\x03").expect("input"),
            Enqueued::Queued,
            "input is never dropped"
        );
        let mut expected: Vec<u8> = kept.iter().flat_map(|&n| reply(n)).collect();
        expected.extend_from_slice(b"\x03");
        let received = drain_all(&w, &mut reader);
        assert!(
            received == expected,
            "a kept reply was lost, cut or reordered"
        );
    }

    /// Only reply bytes count toward the cap: a queued paste never makes a reply drop.
    #[test]
    fn a_queued_paste_does_not_count_toward_the_reply_cap() {
        let (w, _signal, _reader) = writer();
        w.write_input(&vec![b'p'; 4 * REPLY_QUEUE_CAP])
            .expect("paste");
        assert_eq!(
            w.write_reply(b"\x1b[?62;22c").expect("reply"),
            Enqueued::Queued
        );
        assert_eq!(w.stats().replies_dropped, 0);
    }

    /// A reply already partly written is finished, never dropped (the child
    /// would see a cut escape sequence); the new reply that would pass the cap
    /// is the one dropped, before any byte of it is written.
    #[test]
    fn a_partly_written_reply_is_finished_never_dropped() {
        let (w, _signal, mut reader) = writer();
        let filler = vec![b'f'; 3 * PIPE_SIZE];
        w.write_input(&filler).expect("filler");
        let big = vec![b'r'; 40_000];
        assert_eq!(w.write_reply(&big).expect("big reply"), Enqueued::Queued);
        let mut received = Vec::new();
        loop {
            let stats = w.stats();
            if stats.queued_input_bytes == 0 && stats.queued_reply_bytes < big.len() {
                break;
            }
            received.extend(read_available(&mut reader));
            w.drain().expect("drain");
        }
        assert_eq!(
            w.write_reply(&vec![b's'; 30_000]).expect("second reply"),
            Enqueued::Dropped,
            "the partly written 40 000-byte head still counts toward the cap"
        );
        received.extend(drain_all(&w, &mut reader));
        let mut expected = filler;
        expected.extend_from_slice(&big);
        assert!(
            received == expected,
            "the head reply was cut or the dropped one started"
        );
    }

    #[test]
    fn a_reply_drop_is_logged_at_most_once_per_second() {
        let t0 = Instant::now();
        assert!(drop_log_due(None, t0));
        assert!(!drop_log_due(Some(t0), t0 + Duration::from_millis(999)));
        assert!(drop_log_due(Some(t0), t0 + DROP_LOG_INTERVAL));
    }

    /// A gone child (EPIPE here, EIO on a PTY) clears the queue and reports
    /// the error; later writes fail the same way instead of piling up.
    #[test]
    fn a_gone_reader_clears_the_queue_and_errors() {
        let (w, _signal, reader) = writer();
        w.write_input(&vec![b'p'; 3 * PIPE_SIZE]).expect("paste");
        w.write_reply(b"\x1b[?62c").expect("reply");
        drop(reader);
        // A PTY test forking on another thread holds a copy of the read end
        // until its child execs (the pipe is CLOEXEC), so EPIPE may come late.
        let deadline = Instant::now() + Duration::from_secs(2);
        let outcome = loop {
            match w.drain() {
                Ok(Drained::Pending) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                other => break other,
            }
        };
        assert!(matches!(outcome, Err(PtyError::Write(_))), "{outcome:?}");
        assert!(!w.has_pending(), "the queue survived the error");
        let stats = w.stats();
        assert_eq!((stats.queued_input_bytes, stats.queued_reply_bytes), (0, 0));
        assert!(matches!(w.write_input(b"x"), Err(PtyError::Write(_))));
    }

    /// Records each entry the observer sees.
    #[derive(Default)]
    struct Seen(Mutex<Vec<(EntryKind, Vec<u8>)>>);

    impl WriteObserver for Seen {
        fn on_written(&self, kind: EntryKind, bytes: &[u8]) {
            self.0.lock().expect("seen").push((kind, bytes.to_vec()));
        }
    }

    /// The observer sees each entry once, whole, when its last byte is
    /// written: a direct write at once, a queued one when the drain ends it.
    #[test]
    fn the_observer_sees_each_entry_once_when_fully_written() {
        let (w, _signal, mut reader) = writer();
        let seen = Arc::new(Seen::default());
        w.set_observer(Some(seen.clone()));
        w.write_input(b"a").expect("key");
        let paste = vec![b'p'; 3 * PIPE_SIZE];
        w.write_input(&paste).expect("paste");
        w.write_reply(b"\x1b[?62c").expect("reply");
        assert_eq!(
            *seen.0.lock().expect("seen"),
            [(EntryKind::Input, b"a".to_vec())],
            "the paste is not finished yet"
        );
        drain_all(&w, &mut reader);
        assert_eq!(
            *seen.0.lock().expect("seen"),
            [
                (EntryKind::Input, b"a".to_vec()),
                (EntryKind::Input, paste),
                (EntryKind::Reply, b"\x1b[?62c".to_vec()),
            ]
        );
    }

    /// The tap takes every later write; the child receives none of it.
    #[test]
    fn the_tap_diverts_later_writes_from_the_child() {
        let (w, _signal, mut reader) = writer();
        let tap = w.tap();
        assert_eq!(w.write_input(b"ab").expect("input"), Enqueued::Written);
        assert_eq!(
            w.write_reply(b"\x1b[?62c").expect("reply"),
            Enqueued::Written
        );
        assert_eq!(
            tap.try_iter().collect::<Vec<_>>(),
            [b"ab".to_vec(), b"\x1b[?62c".to_vec()]
        );
        assert!(
            read_available(&mut reader).is_empty(),
            "the child received tapped bytes"
        );
    }

    /// Adversary: input written while this thread holds the terminal lock.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "terminal lock")]
    fn input_under_the_terminal_lock_panics_in_debug() {
        let (w, _signal, _reader) = writer();
        let _inside = crate::lock_flag::InsideTerminalLock::enter().expect("not nested");
        let _ = w.write_input(b"x");
    }

    /// Same rule on another thread (where the parse thread will run), for
    /// replies and for drain.
    #[cfg(debug_assertions)]
    #[test]
    fn replies_and_drain_under_the_terminal_lock_panic_on_any_thread() {
        let (w, _signal, _reader) = writer();
        let w = Arc::new(w);
        for call in ["write_reply", "drain"] {
            let w = Arc::clone(&w);
            let joined = std::thread::spawn(move || {
                let _inside = crate::lock_flag::InsideTerminalLock::enter().expect("not nested");
                if call == "write_reply" {
                    let _ = w.write_reply(b"\x1b[?62c");
                } else {
                    let _ = w.drain();
                }
            })
            .join();
            assert!(
                joined.is_err(),
                "{call} under the terminal lock did not panic"
            );
        }
    }

    /// Reads the non-blocking master until `needle` appears; panics after 5 s.
    fn wait_for_output(master: &OwnedFd, needle: &[u8]) {
        let mut file = std::fs::File::from(master.try_clone().expect("dup the master"));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = Vec::new();
        let mut buf = [0u8; 256];
        while !seen.windows(needle.len()).any(|w| w == needle) {
            assert!(
                Instant::now() < deadline,
                "no {needle:?} from the child; got {seen:?}"
            );
            match file.read(&mut buf) {
                Ok(n) => seen.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("master read failed: {e}"),
            }
        }
    }

    /// Adversary on a real PTY: a child in raw mode that never reads its
    /// input. The kernel buffers what it can, then replies queue up to the
    /// cap and the rest drop whole; memory stays bounded and input is still
    /// accepted.
    #[test]
    fn a_child_that_never_reads_cannot_grow_the_reply_queue() {
        let launch = crate::Launch::command(
            &[
                "/bin/sh".into(),
                "-c".into(),
                "stty raw -echo && echo ready && exec sleep 30".into(),
            ],
            std::path::Path::new("/"),
        )
        .expect("sh exists");
        let env: Vec<_> = std::env::vars_os().collect();
        let size = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let process = crate::spawn::spawn(&launch, &env, size).expect("spawn");
        wait_for_output(&process.master(), b"ready");
        let w = PtyWriter::new(process.master(), Arc::new(CountingSignal::default()));
        let mut kept = 0usize;
        for _ in 0..500_000 {
            if w.write_reply(b"\x1b[?62;22c").expect("the child is alive") != Enqueued::Dropped {
                kept += 1;
            }
        }
        let stats = w.stats();
        assert!(
            stats.replies_dropped > 0,
            "the kernel never pushed back ({kept} replies kept)"
        );
        assert!(stats.queued_reply_bytes <= REPLY_QUEUE_CAP, "{stats:?}");
        assert!(stats.reply_high_water <= REPLY_QUEUE_CAP, "{stats:?}");
        assert_eq!(
            w.write_input(b"\x03").expect("input"),
            Enqueued::Queued,
            "input is never dropped"
        );
    }
}
