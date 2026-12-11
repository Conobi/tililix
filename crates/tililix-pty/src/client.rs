//! The UI's end of the agent connection.
//!
//! One reader thread decodes everything the agent sends and one writer thread
//! sends what callers queue, so no caller ever blocks on the socket (only on a
//! reply, with a timeout, when it asks to). Replies are matched to requests by
//! id; unsolicited `Exited` events go to the pane they name.

use std::collections::HashMap;
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use crate::agent_process::PaneState;
use crate::frame::{read_frame, write_frame};
use crate::wire::{self, ErrorCode, Message};

/// A reply and the descriptors that came with it.
pub type Reply = (Message, Vec<OwnedFd>);

/// Runs once with the reply, or the reason there is none, on the reader thread.
type Callback = Box<dyn FnOnce(Result<Reply, ClientError>) + Send>;

/// How long the writer waits for the agent to accept a frame before giving the connection up.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Exits remembered for panes not registered yet, at most.
const EARLY_EXITS_MAX: usize = 1024;

/// Why a request to the agent produced no answer.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The socket could not be set up or used.
    #[error("agent socket: {0}")]
    Io(#[from] std::io::Error),
    /// The agent is gone (or the connection was abandoned).
    #[error("the agent is gone")]
    Disconnected,
    /// No answer within the time given.
    #[error("the agent did not answer in time")]
    Timeout,
    /// The agent sent something the protocol does not allow.
    #[error("the agent breaks the protocol: {0}")]
    Protocol(String),
    /// The agent speaks another protocol version.
    #[error("the agent speaks another protocol version")]
    Version,
    /// The agent understood and said no.
    #[error("the agent refused ({code:?}): {message}")]
    Refused { code: ErrorCode, message: String },
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A live connection to one agent. Cheap to share (`Arc`); dropping the last
/// handle closes the socket, which makes the agent hang every child up.
pub struct AgentClient {
    /// Encoded frames for the writer thread; `None` once the client is dead.
    out: Mutex<Option<Sender<Vec<u8>>>>,
    next_id: AtomicU32,
    pending: Mutex<HashMap<u32, Callback>>,
    panes: Mutex<HashMap<u64, Weak<PaneState>>>,
    early_exits: Mutex<HashMap<u64, i32>>,
    alive: AtomicBool,
    stream: UnixStream,
}

impl AgentClient {
    /// Takes over `stream`, starts the threads and performs the handshake.
    ///
    /// # Errors
    ///
    /// [`ClientError::Timeout`] if the agent does not answer within `timeout`,
    /// [`ClientError::Version`] for another protocol version,
    /// [`ClientError::Disconnected`] if it hangs up, [`ClientError::Io`] if the
    /// threads or socket halves cannot be created.
    pub fn connect(stream: UnixStream, timeout: Duration) -> Result<Arc<Self>, ClientError> {
        let read_half = stream.try_clone()?;
        let write_half = stream.try_clone()?;
        write_half.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>();
        let client = Arc::new(Self {
            out: Mutex::new(Some(out_tx)),
            next_id: AtomicU32::new(1),
            pending: Mutex::new(HashMap::new()),
            panes: Mutex::new(HashMap::new()),
            early_exits: Mutex::new(HashMap::new()),
            alive: AtomicBool::new(true),
            stream,
        });
        let weak = Arc::downgrade(&client);
        std::thread::Builder::new()
            .name("tililix-agent-read".into())
            .spawn(move || Self::read_loop(&weak, &read_half))?;
        let weak = Arc::downgrade(&client);
        std::thread::Builder::new()
            .name("tililix-agent-write".into())
            .spawn(move || Self::write_loop(&weak, &write_half, &out_rx))?;
        let reply = client.request(
            Message::Hello {
                version: wire::PROTOCOL_VERSION,
            },
            timeout,
        );
        match reply {
            Ok((Message::HelloOk { version }, _)) if version == wire::PROTOCOL_VERSION => {
                Ok(client)
            }
            Ok((
                Message::Error {
                    code: ErrorCode::Version,
                    ..
                },
                _,
            )) => {
                client.die();
                Err(ClientError::Version)
            }
            Ok((other, _)) => {
                client.die();
                Err(ClientError::Protocol(format!(
                    "unexpected handshake answer {other:?}"
                )))
            }
            Err(e) => {
                client.die();
                Err(e)
            }
        }
    }

    /// Whether the connection still works; false for good once it failed.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Sends `message` and waits at most `timeout` for its reply.
    ///
    /// # Errors
    ///
    /// [`ClientError::Timeout`] (the late reply is discarded), [`ClientError::Disconnected`].
    pub fn request(&self, message: Message, timeout: Duration) -> Result<Reply, ClientError> {
        let (tx, rx) = mpsc::channel();
        let id = self.send(
            message,
            Box::new(move |reply| {
                let _ = tx.send(reply);
            }),
        );
        match rx.recv_timeout(timeout) {
            Ok(reply) => reply,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(id) = id {
                    lock(&self.pending).remove(&id);
                }
                Err(ClientError::Timeout)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(ClientError::Disconnected),
        }
    }

    /// Sends `message` without waiting; `done` runs once on the reader thread
    /// with the reply, or with the error if the agent goes away first.
    pub fn request_async(&self, message: Message, done: Callback) {
        self.send(message, done);
    }

    /// Queues one request; returns its id, or `None` when it failed at once
    /// (`done` has then already run with `Disconnected`).
    fn send(&self, message: Message, done: Callback) -> Option<u32> {
        if !self.is_alive() {
            done(Err(ClientError::Disconnected));
            return None;
        }
        let id = loop {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            if id != 0 {
                break id;
            }
        };
        lock(&self.pending).insert(id, done);
        let frame = wire::encode(id, &message);
        let queued = lock(&self.out)
            .as_ref()
            .is_some_and(|out| out.send(frame).is_ok());
        if queued {
            return Some(id);
        }
        if let Some(done) = lock(&self.pending).remove(&id) {
            done(Err(ClientError::Disconnected));
        }
        None
    }

    /// Marks the client dead once: closes the socket, fails every pending
    /// request and tells every live pane its agent is gone. Never called with a lock held.
    pub(crate) fn die(&self) {
        if self.alive.swap(false, Ordering::AcqRel) {
            let _ = self.stream.shutdown(Shutdown::Both);
            lock(&self.out).take();
            let pending: Vec<Callback> = lock(&self.pending).drain().map(|(_, cb)| cb).collect();
            for done in pending {
                done(Err(ClientError::Disconnected));
            }
            let panes: Vec<Arc<PaneState>> = lock(&self.panes)
                .values()
                .filter_map(Weak::upgrade)
                .collect();
            for pane in panes {
                pane.lost();
            }
        }
    }

    /// Makes `state` receive the `Exited` event of `pane`, including one that
    /// arrived before this call.
    pub(crate) fn register(&self, pane: u64, state: &Arc<PaneState>) {
        lock(&self.panes).insert(pane, Arc::downgrade(state));
        if lock(&self.early_exits).remove(&pane).is_some() {
            state.exited();
        }
        if !self.is_alive() {
            state.lost();
        }
    }

    /// Forgets `pane` and asks the agent to hang its child up; never blocks.
    pub(crate) fn release(&self, pane: u64) {
        lock(&self.panes).remove(&pane);
        self.request_async(Message::Close { pane }, Box::new(|_| {}));
    }

    /// Spawns a pane on the agent and returns its process (blocking at most `timeout`).
    ///
    /// # Errors
    ///
    /// [`ClientError::Refused`] with the agent's reason, [`ClientError::Protocol`]
    /// if the reply does not carry exactly one PTY master, or a transport error.
    pub fn spawn(
        self: &Arc<Self>,
        request: wire::SpawnRequest,
        timeout: Duration,
    ) -> Result<crate::agent_process::AgentProcess, ClientError> {
        let (reply, fds) = self.request_spawn(request, timeout)?;
        match reply {
            Message::SpawnOk(reply) => {
                let master =
                    wire::take_master(fds).map_err(|e| ClientError::Protocol(e.to_string()))?;
                Ok(crate::agent_process::AgentProcess::new(
                    Arc::clone(self),
                    reply,
                    master,
                ))
            }
            other => Err(refusal(other)),
        }
    }

    /// Like [`Self::request`] for a spawn, except that a reply arriving after
    /// the timeout makes the client send `Close` for its pane, so the agent
    /// does not keep a pane nobody holds.
    fn request_spawn(
        self: &Arc<Self>,
        request: wire::SpawnRequest,
        timeout: Duration,
    ) -> Result<Reply, ClientError> {
        // Set once the caller stopped waiting.
        let gave_up = Arc::new(Mutex::new(false));
        let (tx, rx) = mpsc::channel();
        let (flag, weak) = (Arc::clone(&gave_up), Arc::downgrade(self));
        self.send(
            Message::Spawn(request),
            Box::new(move |reply| {
                let gave_up = lock(&flag);
                if !*gave_up {
                    let _ = tx.send(reply);
                } else if let (Ok((Message::SpawnOk(ok), _)), Some(client)) =
                    (reply, weak.upgrade())
                {
                    client.request_async(Message::Close { pane: ok.pane }, Box::new(|_| {}));
                }
            }),
        );
        match rx.recv_timeout(timeout) {
            Ok(reply) => reply,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let mut gave_up = lock(&gave_up);
                // The reply may have landed between the timeout and the lock.
                if let Ok(reply) = rx.try_recv() {
                    return reply;
                }
                *gave_up = true;
                // The callback stays registered: it closes the pane if the reply comes late.
                Err(ClientError::Timeout)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(ClientError::Disconnected),
        }
    }

    /// Whether `path` is an absolute directory on the host.
    ///
    /// # Errors
    ///
    /// Transport errors and timeouts.
    pub fn check_dir(
        &self,
        path: &std::ffi::OsStr,
        timeout: Duration,
    ) -> Result<bool, ClientError> {
        match self
            .request(
                Message::CheckDir {
                    path: path.to_owned(),
                },
                timeout,
            )?
            .0
        {
            Message::Resolved { path } => Ok(path.is_some()),
            other => Err(refusal(other)),
        }
    }

    /// Where `program` resolves on the host, searched from `cwd`; `None` when it does not.
    ///
    /// # Errors
    ///
    /// Transport errors and timeouts.
    pub fn resolve(
        &self,
        program: &std::ffi::OsStr,
        cwd: &std::ffi::OsStr,
        timeout: Duration,
    ) -> Result<Option<std::ffi::OsString>, ClientError> {
        let message = Message::Resolve {
            program: program.to_owned(),
            cwd: cwd.to_owned(),
        };
        match self.request(message, timeout)?.0 {
            Message::Resolved { path } => Ok(path),
            other => Err(refusal(other)),
        }
    }

    fn on_exited(&self, pane: u64) {
        let state = lock(&self.panes).get(&pane).and_then(Weak::upgrade);
        match state {
            Some(state) => state.exited(),
            None => {
                let mut early = lock(&self.early_exits);
                if early.len() < EARLY_EXITS_MAX {
                    early.insert(pane, 0);
                }
            }
        }
    }

    fn read_loop(weak: &Weak<Self>, stream: &UnixStream) {
        loop {
            let Ok(Some(frame)) = read_frame(stream) else {
                break;
            };
            let Some(client) = weak.upgrade() else {
                return;
            };
            match wire::decode(&frame.payload) {
                Ok((0, Message::Exited { pane, .. })) => client.on_exited(pane),
                Ok((0, _)) | Err(_) => break,
                Ok((id, message)) => {
                    let done = lock(&client.pending).remove(&id);
                    if let Some(done) = done {
                        done(Ok((message, frame.fds)));
                    }
                }
            }
        }
        if let Some(client) = weak.upgrade() {
            client.die();
        }
    }

    fn write_loop(weak: &Weak<Self>, stream: &UnixStream, frames: &mpsc::Receiver<Vec<u8>>) {
        for frame in frames {
            if write_frame(stream, &frame, &[]).is_err() {
                break;
            }
        }
        // The channel closed (the client dropped or died) or a write failed.
        if let Some(client) = weak.upgrade() {
            client.die();
        }
    }
}

/// Turns an unexpected reply into the error it means.
fn refusal(message: Message) -> ClientError {
    match message {
        Message::Error {
            code: ErrorCode::Version,
            ..
        } => ClientError::Version,
        Message::Error { code, message } => ClientError::Refused { code, message },
        other => ClientError::Protocol(format!("unexpected reply {other:?}")),
    }
}

impl std::fmt::Debug for AgentClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentClient")
            .field("alive", &self.is_alive())
            .finish_non_exhaustive()
    }
}

impl Drop for AgentClient {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{read_frame, write_frame};
    use crate::wire::{self, ErrorCode};

    /// The agent's end of the socketpair, played by the test.
    struct Fake(UnixStream);

    impl Fake {
        fn recv(&self) -> (u32, Message) {
            let frame = read_frame(&self.0).expect("read").expect("a frame");
            let (id, message) = wire::decode(&frame.payload).expect("decode");
            (id, message)
        }

        fn send(&self, id: u32, message: &Message) {
            write_frame(&self.0, &wire::encode(id, message), &[]).expect("send");
        }

        /// Answers the handshake the way a matching agent does.
        fn accept(&self) {
            let (id, message) = self.recv();
            assert_eq!(
                message,
                Message::Hello {
                    version: wire::PROTOCOL_VERSION
                }
            );
            self.send(
                id,
                &Message::HelloOk {
                    version: wire::PROTOCOL_VERSION,
                },
            );
        }
    }

    fn pair() -> (UnixStream, Fake) {
        let (ui, agent) = UnixStream::pair().expect("socketpair");
        (ui, Fake(agent))
    }

    const SHORT: Duration = Duration::from_millis(300);
    const LONG: Duration = Duration::from_secs(10);

    #[test]
    fn the_handshake_succeeds_against_a_matching_agent() {
        let (ui, fake) = pair();
        // The fake is handed back, not dropped: hanging up would kill the client at once.
        let agent = std::thread::spawn(move || {
            fake.accept();
            fake
        });
        let client = AgentClient::connect(ui, LONG).expect("handshake");
        assert!(client.is_alive());
        let _fake = agent.join().expect("fake");
    }

    #[test]
    fn a_version_refusal_is_reported_as_such() {
        let (ui, fake) = pair();
        std::thread::spawn(move || {
            let (id, _) = fake.recv();
            fake.send(
                id,
                &Message::Error {
                    code: ErrorCode::Version,
                    message: "old".into(),
                },
            );
        });
        assert!(matches!(
            AgentClient::connect(ui, LONG),
            Err(ClientError::Version)
        ));
    }

    #[test]
    fn a_silent_agent_times_out_and_the_client_dies() {
        let (ui, fake) = pair();
        let started = std::time::Instant::now();
        let result = AgentClient::connect(ui, SHORT);
        assert!(matches!(result, Err(ClientError::Timeout)), "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(fake);
    }

    #[test]
    fn an_agent_that_closes_during_the_handshake_is_a_disconnect() {
        let (ui, fake) = pair();
        drop(fake);
        assert!(matches!(
            AgentClient::connect(ui, LONG),
            Err(ClientError::Disconnected | ClientError::Io(_))
        ));
    }

    #[test]
    fn replies_are_matched_by_id_even_out_of_order() {
        let (ui, fake) = pair();
        let agent = std::thread::spawn(move || {
            fake.accept();
            let (first, _) = fake.recv();
            let (second, _) = fake.recv();
            fake.send(
                second,
                &Message::Shell {
                    path: "/second".into(),
                },
            );
            fake.send(
                first,
                &Message::Shell {
                    path: "/first".into(),
                },
            );
        });
        let client = AgentClient::connect(ui, LONG).expect("handshake");
        let (tx, rx) = std::sync::mpsc::channel();
        for name in ["first", "second"] {
            let tx = tx.clone();
            client.request_async(
                Message::PreferredShell,
                Box::new(move |reply| {
                    let _ = tx.send((name, reply.expect("a reply").0));
                }),
            );
        }
        let mut got: Vec<_> = (0..2)
            .map(|_| rx.recv_timeout(LONG).expect("reply"))
            .collect();
        got.sort_by_key(|(name, _)| *name);
        assert_eq!(
            got[0],
            (
                "first",
                Message::Shell {
                    path: "/first".into()
                }
            )
        );
        assert_eq!(
            got[1],
            (
                "second",
                Message::Shell {
                    path: "/second".into()
                }
            )
        );
        agent.join().expect("fake");
    }

    #[test]
    fn a_request_times_out_and_its_late_reply_is_ignored() {
        let (ui, fake) = pair();
        let agent = std::thread::spawn(move || {
            fake.accept();
            let (id, _) = fake.recv();
            std::thread::sleep(Duration::from_millis(600));
            fake.send(id, &Message::Ack);
            let (id, _) = fake.recv();
            fake.send(
                id,
                &Message::Shell {
                    path: "/bin/sh".into(),
                },
            );
        });
        let client = AgentClient::connect(ui, LONG).expect("handshake");
        assert!(matches!(
            client.request(Message::PreferredShell, SHORT),
            Err(ClientError::Timeout)
        ));
        let (reply, _) = client
            .request(Message::PreferredShell, LONG)
            .expect("the next one works");
        assert_eq!(
            reply,
            Message::Shell {
                path: "/bin/sh".into()
            }
        );
        agent.join().expect("fake");
    }

    #[test]
    fn the_agent_dying_fails_every_pending_request_and_marks_the_client_dead() {
        let (ui, fake) = pair();
        let agent = std::thread::spawn(move || {
            fake.accept();
            let _ = fake.recv();
            drop(fake);
        });
        let client = AgentClient::connect(ui, LONG).expect("handshake");
        let result = client.request(Message::PreferredShell, LONG);
        assert!(
            matches!(result, Err(ClientError::Disconnected)),
            "{result:?}"
        );
        assert!(!client.is_alive());
        assert!(matches!(
            client.request(Message::PreferredShell, LONG),
            Err(ClientError::Disconnected)
        ));
        agent.join().expect("fake");
    }

    #[test]
    fn a_payload_that_does_not_decode_kills_the_connection() {
        let (ui, fake) = pair();
        let agent = std::thread::spawn(move || {
            fake.accept();
            write_frame(&fake.0, &[250, 0, 0, 0, 0], &[]).expect("garbage");
            fake
        });
        let client = AgentClient::connect(ui, LONG).expect("handshake");
        let _fake = agent.join().expect("fake");
        let result = client.request(Message::PreferredShell, LONG);
        assert!(
            matches!(result, Err(ClientError::Disconnected)),
            "{result:?}"
        );
    }

    #[test]
    fn a_request_before_any_reply_survives_a_flood_of_unknown_ids() {
        let (ui, fake) = pair();
        let agent = std::thread::spawn(move || {
            fake.accept();
            let (id, _) = fake.recv();
            for stray in 5000..5100 {
                fake.send(stray, &Message::Ack);
            }
            fake.send(id, &Message::Ack);
        });
        let client = AgentClient::connect(ui, LONG).expect("handshake");
        let (reply, _) = client
            .request(Message::PreferredShell, LONG)
            .expect("reply");
        assert_eq!(reply, Message::Ack);
        agent.join().expect("fake");
    }

    #[test]
    fn dropping_the_client_closes_the_socket() {
        let (ui, fake) = pair();
        let agent = std::thread::spawn(move || {
            fake.accept();
            fake
        });
        let client = AgentClient::connect(ui, LONG).expect("handshake");
        let fake = agent.join().expect("fake");
        drop(client);
        assert!(matches!(read_frame(&fake.0), Ok(None) | Err(_)));
    }
}
