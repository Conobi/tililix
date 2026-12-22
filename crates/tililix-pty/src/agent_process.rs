//! A pane on the host agent: its cached process state and its handlers.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::client::lock;
use crate::wire::QueryReply;

/// Called when something a pane's owner cares about changed or happened.
pub type Handler = Arc<dyn Fn() + Send + Sync>;

/// The last answer to `Query` and how it is being refreshed.
#[derive(Default)]
pub(crate) struct Cache {
    pub(crate) snapshot: Option<QueryReply>,
    pub(crate) fetched: Option<Instant>,
    pub(crate) in_flight: bool,
    /// The pane's process exited or the agent died: no more queries.
    pub(crate) finished: bool,
}

#[derive(Default)]
struct LostState {
    lost: bool,
    handler: Option<Handler>,
}

/// What the reader thread updates and the pane's owner reads.
#[derive(Default)]
pub(crate) struct PaneState {
    pub(crate) cache: Mutex<Cache>,
    on_change: Mutex<Option<Handler>>,
    lost: Mutex<LostState>,
}

impl PaneState {
    /// The pane's process exited: forget its state, tell the owner.
    pub(crate) fn exited(&self) {
        self.finish();
        self.notify_change();
    }

    /// The agent died: as `exited`, and run the lost handler (now or when it is set).
    pub(crate) fn lost(&self) {
        self.finish();
        let handler = {
            let mut lost = lock(&self.lost);
            lost.lost = true;
            lost.handler.clone()
        };
        if let Some(handler) = handler {
            handler();
        }
    }

    fn finish(&self) {
        let mut cache = lock(&self.cache);
        cache.finished = true;
        cache.snapshot = None;
    }

    pub(crate) fn notify_change(&self) {
        let handler = lock(&self.on_change).clone();
        if let Some(handler) = handler {
            handler();
        }
    }

    pub(crate) fn set_info_handler(&self, handler: Handler) {
        *lock(&self.on_change) = Some(handler);
    }

    pub(crate) fn set_lost_handler(&self, handler: Handler) {
        let already = {
            let mut lost = lock(&self.lost);
            lost.handler = Some(handler.clone());
            lost.lost
        };
        if already {
            handler();
        }
    }
}
use std::os::unix::io::OwnedFd;
use std::path::PathBuf;
use std::time::Duration;

use crate::client::{AgentClient, ClientError, Reply};
use crate::spawn::ForegroundJob;
use crate::wire::{ErrorCode, Message, SpawnReply};
use crate::PtyError;

/// How old a cached answer may be before a read triggers a refresh.
const QUERY_MAX_AGE: Duration = Duration::from_millis(250);

impl PaneState {
    /// Stores the answer of one `Query` and reports whether it changed what readers see.
    fn apply(&self, reply: Result<Reply, ClientError>) {
        let changed = {
            let mut cache = lock(&self.cache);
            cache.in_flight = false;
            match reply {
                Ok((Message::QueryOk(info), _)) => {
                    let changed = cache.snapshot.as_ref() != Some(&info);
                    cache.snapshot = Some(info);
                    cache.fetched = Some(Instant::now());
                    changed
                }
                Ok((
                    Message::Error {
                        code: ErrorCode::UnknownPane,
                        ..
                    },
                    _,
                )) => {
                    cache.finished = true;
                    cache.snapshot.take().is_some()
                }
                // A transient failure: keep the old answer and retry after the max age.
                _ => {
                    cache.fetched = Some(Instant::now());
                    false
                }
            }
        };
        if changed {
            self.notify_change();
        }
    }
}

/// A pane whose process the host agent owns. Reads (`cwd`, `foreground_job`,
/// `child_name`) never wait on the socket: they return the last cached answer
/// and, when it is older than 250 ms and none is in flight, start a refresh
/// whose reply updates the cache (and calls the info handler if it changed).
/// Dropping it asks the agent to hang the child up.
pub struct AgentProcess {
    client: Arc<AgentClient>,
    pane: u64,
    master: Arc<OwnedFd>,
    state: Arc<PaneState>,
    term: Option<String>,
    max_age: Mutex<Duration>,
}

impl AgentProcess {
    /// Wraps an accepted `SpawnOk`: registers the pane for events and starts its
    /// first query at once, so a read soon after creation (the close
    /// confirmation asks for the foreground job of a pane that never printed)
    /// finds an answer on its way instead of an empty cache.
    pub(crate) fn new(client: Arc<AgentClient>, reply: SpawnReply, master: OwnedFd) -> Self {
        let state = Arc::new(PaneState::default());
        client.register(reply.pane, &state);
        let process = Self {
            client,
            pane: reply.pane,
            master: Arc::new(master),
            state,
            term: reply.term,
            max_age: Mutex::new(QUERY_MAX_AGE),
        };
        let _ = process.snapshot();
        process
    }

    /// The master fd shared with the reader and the writer.
    pub fn master(&self) -> Arc<OwnedFd> {
        Arc::clone(&self.master)
    }

    /// The `TERM` the agent gave the child, when it chose it.
    pub fn term(&self) -> Option<&str> {
        self.term.as_deref()
    }

    /// Whether the child exited or the agent died (no more answers will come).
    pub fn is_finished(&self) -> bool {
        lock(&self.state.cache).finished
    }

    /// Runs `handler` (on the reader thread) whenever a refresh changed what the reads return.
    pub fn set_info_handler(&self, handler: Handler) {
        self.state.set_info_handler(handler);
    }

    /// Runs `handler` (on the reader thread) when the agent dies, or now if it already did.
    pub fn set_lost_handler(&self, handler: Handler) {
        self.state.set_lost_handler(handler);
    }

    /// Test hook: how old an answer may be before a read refreshes it.
    #[cfg(test)]
    pub(crate) fn set_max_age(&self, age: Duration) {
        *lock(&self.max_age) = age;
    }

    /// The last cached snapshot, starting a refresh when it is stale.
    fn snapshot(&self) -> Option<crate::wire::QueryReply> {
        let max_age = *lock(&self.max_age);
        let (value, refresh) = {
            let mut cache = lock(&self.state.cache);
            if cache.finished {
                return None;
            }
            let stale = !cache.in_flight && cache.fetched.is_none_or(|at| at.elapsed() >= max_age);
            if stale {
                cache.in_flight = true;
            }
            (cache.snapshot.clone(), stale)
        };
        if refresh {
            let state = Arc::clone(&self.state);
            self.client.request_async(
                Message::Query { pane: self.pane },
                Box::new(move |reply| state.apply(reply)),
            );
        }
        value
    }

    /// The directory of the foreground job (or the pane's process), as of the last refresh.
    pub fn cwd(&self) -> Option<PathBuf> {
        self.snapshot()?.cwd.map(PathBuf::from)
    }

    /// The job in the foreground, as of the last refresh.
    pub fn foreground_job(&self) -> Option<ForegroundJob> {
        self.snapshot()?.foreground.map(|job| ForegroundJob {
            pgid: job.pgid,
            name: job.name,
        })
    }

    /// Who holds the foreground as of the last refresh; `Unreadable` before any.
    pub fn foreground_state(&self) -> crate::ForegroundState {
        match self.snapshot() {
            None => crate::ForegroundState::Unreadable,
            Some(snap) => match snap.foreground {
                None => crate::ForegroundState::Shell,
                Some(job) => crate::ForegroundState::Job(ForegroundJob {
                    pgid: job.pgid,
                    name: job.name,
                }),
            },
        }
    }

    /// The pane's own process name, as of the last refresh.
    pub fn child_name(&self) -> Option<String> {
        self.snapshot()?.child_name
    }

    /// Resizes the PTY; the master is a host-devpts descriptor and answers the ioctl here.
    ///
    /// # Errors
    ///
    /// [`PtyError::Ioctl`] if the ioctl fails.
    pub fn resize(
        &self,
        cols: u16,
        rows: u16,
        x_pixels: u16,
        y_pixels: u16,
    ) -> Result<(), PtyError> {
        crate::spawn::set_window_size_on(&self.master, cols, rows, x_pixels, y_pixels)
    }

    /// Asks the agent to signal the child; returns once the request is queued.
    ///
    /// # Errors
    ///
    /// [`PtyError::Ioctl`] with `ESRCH` when the agent is gone.
    pub fn kill(&self, signal: libc::c_int) -> Result<(), PtyError> {
        if !self.client.is_alive() {
            return Err(PtyError::Ioctl(std::io::Error::from_raw_os_error(
                libc::ESRCH,
            )));
        }
        self.client.request_async(
            Message::Signal {
                pane: self.pane,
                signo: signal,
            },
            Box::new(|_| {}),
        );
        Ok(())
    }
}

impl Drop for AgentProcess {
    fn drop(&mut self) {
        self.client.release(self.pane);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::AgentClient;
    use crate::frame::{read_frame, write_frame};
    use crate::wire::{self, ForegroundInfo, Message, SpawnReply, SpawnRequest};
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    const LONG: Duration = Duration::from_secs(10);

    /// A fake agent that really owns a PTY (a `sleep` child) so the master it passes is genuine.
    struct Fake {
        sock: UnixStream,
        _child: crate::LocalProcess,
        master: Arc<std::os::fd::OwnedFd>,
    }

    impl Fake {
        fn new(sock: UnixStream) -> Self {
            let launch = crate::Launch::command(
                &["/bin/sh".into(), "-c".into(), "exec sleep 30".into()],
                std::path::Path::new("/"),
            )
            .expect("sleep");
            let child = crate::spawn_local(&launch, &[], 80, 24, 0, 0).expect("spawn");
            let master = child.master();
            Self {
                sock,
                _child: child,
                master,
            }
        }

        fn recv(&self) -> (u32, Message) {
            let frame = read_frame(&self.sock).expect("read").expect("frame");
            wire::decode(&frame.payload).expect("decode")
        }

        fn send(&self, id: u32, message: &Message) {
            write_frame(&self.sock, &wire::encode(id, message), &[]).expect("send");
        }

        fn handshake(&self) {
            let (id, _) = self.recv();
            self.send(
                id,
                &Message::HelloOk {
                    version: wire::PROTOCOL_VERSION,
                },
            );
        }

        fn spawn_ok(&self, id: u32, pane: u64) {
            let frame = wire::encode(
                id,
                &Message::SpawnOk(SpawnReply {
                    pane,
                    title: None,
                    term: Some("xterm-256color".into()),
                }),
            );
            write_frame(&self.sock, &frame, &[self.master.as_fd()]).expect("send with the master");
        }
    }

    fn request() -> SpawnRequest {
        SpawnRequest {
            launch: wire::LaunchSpec {
                kind: wire::LaunchKind::Shell { shell: None },
                cwds: vec!["/".into()],
                strict: false,
            },
            env: wire::EnvSpec::default(),
            size: wire::Size {
                cols: 80,
                rows: 24,
                x_pixels: 0,
                y_pixels: 0,
            },
        }
    }

    /// Starts a client against `script`, which runs on the fake agent after the handshake.
    fn client_with(script: impl FnOnce(Fake) + Send + 'static) -> Arc<AgentClient> {
        let (ui, agent) = UnixStream::pair().expect("pair");
        std::thread::spawn(move || {
            let fake = Fake::new(agent);
            fake.handshake();
            script(fake);
        });
        AgentClient::connect(ui, LONG).expect("handshake")
    }

    #[test]
    fn a_spawn_returns_a_process_with_the_agents_master() {
        let client = client_with(|fake| {
            let (id, message) = fake.recv();
            assert!(matches!(message, Message::Spawn(_)));
            fake.spawn_ok(id, 4);
            std::thread::sleep(Duration::from_secs(2));
        });
        let process = client.spawn(request(), LONG).expect("spawn");
        assert_eq!(process.term(), Some("xterm-256color"));
        let target = std::fs::read_link(format!(
            "/proc/self/fd/{}",
            std::os::fd::AsRawFd::as_raw_fd(&*process.master())
        ))
        .expect("open fd");
        assert!(target.to_string_lossy().contains("ptmx"), "{target:?}");
    }

    #[test]
    fn a_spawn_reply_after_the_timeout_makes_the_client_close_that_pane() {
        let (tx, rx) = std::sync::mpsc::channel();
        let client = client_with(move |fake| {
            let (id, _) = fake.recv();
            std::thread::sleep(Duration::from_millis(500));
            fake.spawn_ok(id, 9);
            let (_, message) = fake.recv();
            let _ = tx.send(message);
        });
        let err = client
            .spawn(request(), Duration::from_millis(100))
            .err()
            .expect("times out");
        assert!(
            matches!(err, crate::client::ClientError::Timeout),
            "{err:?}"
        );
        let closed = rx.recv_timeout(LONG).expect("the agent hears something");
        assert_eq!(closed, Message::Close { pane: 9 });
    }

    #[test]
    fn a_refused_spawn_names_the_reason() {
        let client = client_with(|fake| {
            let (id, _) = fake.recv();
            fake.send(
                id,
                &Message::Error {
                    code: wire::ErrorCode::CommandNotFound,
                    message: "nope".into(),
                },
            );
        });
        let err = client.spawn(request(), LONG).err().expect("refused");
        assert!(
            matches!(
                err,
                crate::client::ClientError::Refused {
                    code: wire::ErrorCode::CommandNotFound,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn a_spawn_reply_without_exactly_one_pty_master_is_refused() {
        let client = client_with(|fake| {
            let (id, _) = fake.recv();
            let (r, w) = std::io::pipe().expect("pipe");
            let frame = wire::encode(
                id,
                &Message::SpawnOk(SpawnReply {
                    pane: 1,
                    title: None,
                    term: None,
                }),
            );
            write_frame(&fake.sock, &frame, &[w.as_fd()]).expect("a pipe instead of a master");
            drop(r);
            let (id, _) = fake.recv();
            let frame = wire::encode(
                id,
                &Message::SpawnOk(SpawnReply {
                    pane: 2,
                    title: None,
                    term: None,
                }),
            );
            write_frame(&fake.sock, &frame, &[]).expect("no descriptor at all");
        });
        assert!(matches!(
            client.spawn(request(), LONG),
            Err(crate::client::ClientError::Protocol(_))
        ));
        assert!(matches!(
            client.spawn(request(), LONG),
            Err(crate::client::ClientError::Protocol(_))
        ));
    }

    #[test]
    fn queries_never_block_return_the_last_answer_and_share_one_request() {
        let seen = Arc::new(AtomicUsize::new(0));
        let counted = seen.clone();
        let client = client_with(move |fake| {
            let (id, _) = fake.recv();
            fake.spawn_ok(id, 1);
            loop {
                let (id, message) = fake.recv();
                if matches!(message, Message::Query { .. }) {
                    counted.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(100));
                    fake.send(
                        id,
                        &Message::QueryOk(wire::QueryReply {
                            cwd: Some("/tmp".into()),
                            foreground: Some(ForegroundInfo {
                                pgid: 9,
                                name: Some("sleep".into()),
                            }),
                            child_name: Some("bash".into()),
                        }),
                    );
                }
            }
        });
        let process = client.spawn(request(), LONG).expect("spawn");
        let started = std::time::Instant::now();
        assert_eq!(
            process.cwd(),
            None,
            "the primed query has not been answered yet"
        );
        for _ in 0..200 {
            let _ = process.foreground_job();
            let _ = process.child_name();
        }
        assert!(
            started.elapsed() < Duration::from_millis(80),
            "a query blocked the caller"
        );
        let deadline = std::time::Instant::now() + LONG;
        while process.cwd().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "no answer ever cached"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(process.cwd().as_deref(), Some(std::path::Path::new("/tmp")));
        assert_eq!(
            process.foreground_job().and_then(|j| j.name).as_deref(),
            Some("sleep")
        );
        assert_eq!(process.child_name().as_deref(), Some("bash"));
        assert_eq!(
            seen.load(Ordering::SeqCst),
            1,
            "one in-flight query serves every caller"
        );
    }

    #[test]
    fn a_changed_answer_calls_the_info_handler_and_a_stale_cache_refreshes() {
        let client = client_with(|fake| {
            let (id, _) = fake.recv();
            fake.spawn_ok(id, 1);
            let mut n = 0;
            loop {
                let (id, _) = fake.recv();
                n += 1;
                fake.send(
                    id,
                    &Message::QueryOk(wire::QueryReply {
                        cwd: Some(format!("/dir{}", n.min(2)).into()),
                        foreground: None,
                        child_name: None,
                    }),
                );
            }
        });
        let process = client.spawn(request(), LONG).expect("spawn");
        process.set_max_age(Duration::from_millis(20));
        let changes = Arc::new(AtomicUsize::new(0));
        let counted = changes.clone();
        process.set_info_handler(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        let deadline = std::time::Instant::now() + LONG;
        while process.cwd().as_deref() != Some(std::path::Path::new("/dir2")) {
            assert!(
                std::time::Instant::now() < deadline,
                "the cache never refreshed: {:?}",
                process.cwd()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        // The answers go /dir1, /dir2, /dir2, ...: only /dir2 is certain to fire the handler
        // (the primed /dir1 may arrive before it is set), and identical answers never do.
        let at_dir2 = changes.load(Ordering::SeqCst);
        assert!(
            at_dir2 >= 1,
            "the change to /dir2 never reached the handler"
        );
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(
            changes.load(Ordering::SeqCst),
            at_dir2,
            "identical answers must not fire the handler"
        );
    }

    #[test]
    fn an_exit_event_empties_the_cache_and_stops_the_queries() {
        let client = client_with(|fake| {
            let (id, _) = fake.recv();
            fake.spawn_ok(id, 7);
            let (_, primed) = fake.recv();
            assert!(matches!(primed, Message::Query { pane: 7 }), "{primed:?}");
            fake.send(0, &Message::Exited { pane: 7, status: 0 });
            // Anything the client asks after the primed query would be a bug.
            let (_, message) = fake.recv();
            panic!("the client queried an exited pane: {message:?}");
        });
        let process = client.spawn(request(), LONG).expect("spawn");
        let deadline = std::time::Instant::now() + LONG;
        loop {
            assert_eq!(process.cwd(), None);
            if process.is_finished() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the exit never arrived"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(process.foreground_job(), None);
    }

    #[test]
    fn the_lost_handler_runs_when_the_agent_dies_and_at_once_if_it_already_did() {
        let client = client_with(|fake| {
            let (id, _) = fake.recv();
            fake.spawn_ok(id, 1);
            let (_, _) = fake.recv(); // the primed query, then the agent vanishes
        });
        let process = client.spawn(request(), LONG).expect("spawn");
        let ran = Arc::new(AtomicUsize::new(0));
        let counted = ran.clone();
        process.set_lost_handler(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        let deadline = std::time::Instant::now() + LONG;
        while ran.load(Ordering::SeqCst) == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the lost handler never ran"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let late = Arc::new(AtomicUsize::new(0));
        let counted = late.clone();
        process.set_lost_handler(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        assert_eq!(
            late.load(Ordering::SeqCst),
            1,
            "a handler set after the death runs at once"
        );
    }

    #[test]
    fn a_new_pane_asks_for_its_state_without_being_asked() {
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = asked.clone();
        let client = client_with(move |fake| {
            let (id, _) = fake.recv();
            fake.spawn_ok(id, 1);
            let (id, message) = fake.recv();
            assert!(matches!(message, Message::Query { pane: 1 }), "{message:?}");
            counted.fetch_add(1, Ordering::SeqCst);
            fake.send(
                id,
                &Message::QueryOk(wire::QueryReply {
                    cwd: Some("/tmp".into()),
                    foreground: Some(ForegroundInfo {
                        pgid: 9,
                        name: Some("vim".into()),
                    }),
                    child_name: Some("bash".into()),
                }),
            );
            std::thread::sleep(Duration::from_secs(2));
        });
        let process = client.spawn(request(), LONG).expect("spawn");
        let deadline = std::time::Instant::now() + LONG;
        while process.foreground_job().and_then(|j| j.name).as_deref() != Some("vim") {
            assert!(
                std::time::Instant::now() < deadline,
                "no state arrived on its own"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn dropping_the_process_asks_the_agent_to_close_its_pane() {
        let closed = Arc::new(AtomicUsize::new(0));
        let counted = closed.clone();
        let client = client_with(move |fake| {
            let (id, _) = fake.recv();
            fake.spawn_ok(id, 3);
            // The primed query comes first; the Close follows the drop.
            let message = loop {
                let (_, message) = fake.recv();
                if !matches!(message, Message::Query { .. }) {
                    break message;
                }
            };
            assert_eq!(message, Message::Close { pane: 3 });
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let process = client.spawn(request(), LONG).expect("spawn");
        drop(process);
        let deadline = std::time::Instant::now() + LONG;
        while closed.load(Ordering::SeqCst) == 0 {
            assert!(std::time::Instant::now() < deadline, "no Close arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn an_exit_that_beats_the_registration_is_not_lost() {
        let client = client_with(|fake| {
            let (id, _) = fake.recv();
            fake.spawn_ok(id, 5);
            fake.send(0, &Message::Exited { pane: 5, status: 0 });
            std::thread::sleep(Duration::from_secs(2));
        });
        let process = client.spawn(request(), LONG).expect("spawn");
        let deadline = std::time::Instant::now() + LONG;
        while !process.is_finished() {
            assert!(
                std::time::Instant::now() < deadline,
                "the early exit was dropped"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
