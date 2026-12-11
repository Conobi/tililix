//! Whether panes run through the host agent, decided once per app instance.
//!
//! Outside a Flatpak there is no launcher and every pane is local. Inside, the
//! first caller starts the agent and the answer sticks: the agent, or the
//! sandbox shell with a reason the UI turns into a one-time notice. An agent
//! that dies gets one restart attempt, made by the next caller.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::agent_start::{AgentLauncher, Launcher, FLATPAK_INFO};
use crate::client::{lock, AgentClient, ClientError};

/// How long the agent has to answer the handshake.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

/// Why panes run in the sandbox although a host agent was wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FallbackReason {
    /// The agent could not be started or hung up at once (most often the
    /// `org.freedesktop.Flatpak` talk permission was removed); the text is for logs.
    CannotStart(String),
    /// It started but did not answer the handshake in time.
    NoAnswer,
    /// It speaks another protocol version than this app.
    VersionMismatch,
}

impl FallbackReason {
    /// The reason a failed request to the agent stands for: no answer in time,
    /// another protocol version, or anything else as a failed start.
    pub fn from_client_error(error: ClientError) -> Self {
        match error {
            ClientError::Timeout => Self::NoAnswer,
            ClientError::Version => Self::VersionMismatch,
            other => Self::CannotStart(other.to_string()),
        }
    }

    /// A short stable name, for logs and tests.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::CannotStart(_) => "cannot start",
            Self::NoAnswer => "no answer",
            Self::VersionMismatch => "version",
        }
    }
}

/// What [`HostMode::select`] decided for one pane.
pub struct Selection {
    /// The agent to spawn on; `None` means a local child.
    pub client: Option<Arc<AgentClient>>,
    /// Set only on the call that fell back, so the notice shows once.
    pub fallback: Option<FallbackReason>,
}

enum State {
    Unchosen,
    Agent(Arc<AgentClient>),
    Local,
}

/// The process-wide choice between the agent and local children.
pub struct HostMode {
    launcher: Option<Box<dyn Launcher>>,
    handshake_timeout: Duration,
    state: Mutex<State>,
}

impl HostMode {
    /// A mode with `launcher` (`None` = never use an agent).
    pub fn new(launcher: Option<Box<dyn Launcher>>, handshake_timeout: Duration) -> Self {
        Self {
            launcher,
            handshake_timeout,
            state: Mutex::new(State::Unchosen),
        }
    }

    /// The mode of this process: the agent launcher inside a Flatpak, none outside.
    /// A sandbox whose `/.flatpak-info` names no `app-path` cannot start an agent
    /// and reports it as a failed start.
    pub fn detect() -> Self {
        let launcher: Option<Box<dyn Launcher>> = match std::fs::read_to_string(FLATPAK_INFO) {
            Err(_) => None,
            Ok(info) => Some(match AgentLauncher::for_info(&info) {
                Some(launcher) => Box::new(launcher),
                None => Box::new(Unusable),
            }),
        };
        Self::new(launcher, HANDSHAKE_TIMEOUT)
    }

    /// The agent to use for a pane spawned now, starting (or restarting) it if
    /// needed; blocks other callers meanwhile, for at most the handshake timeout.
    pub fn select(&self) -> Selection {
        let Some(launcher) = &self.launcher else {
            return Selection {
                client: None,
                fallback: None,
            };
        };
        let mut state = lock(&self.state);
        match &*state {
            State::Local => {
                return Selection {
                    client: None,
                    fallback: None,
                }
            }
            State::Agent(client) if client.is_alive() => {
                return Selection {
                    client: Some(Arc::clone(client)),
                    fallback: None,
                };
            }
            State::Agent(_) | State::Unchosen => {}
        }
        match self.start(launcher.as_ref()) {
            Ok(client) => {
                *state = State::Agent(Arc::clone(&client));
                Selection {
                    client: Some(client),
                    fallback: None,
                }
            }
            Err(reason) => {
                log::warn!("host agent unavailable, panes run in the sandbox: {reason:?}");
                *state = State::Local;
                Selection {
                    client: None,
                    fallback: Some(reason),
                }
            }
        }
    }

    fn start(&self, launcher: &dyn Launcher) -> Result<Arc<AgentClient>, FallbackReason> {
        let stream = launcher
            .launch()
            .map_err(|e| FallbackReason::CannotStart(e.to_string()))?;
        AgentClient::connect(stream, self.handshake_timeout)
            .map_err(FallbackReason::from_client_error)
    }
}

/// The launcher of a sandbox without a usable `app-path`.
struct Unusable;

impl Launcher for Unusable {
    fn launch(&self) -> std::io::Result<std::os::unix::net::UnixStream> {
        Err(std::io::Error::other("/.flatpak-info has no app-path"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timeout_is_no_answer_and_any_other_transport_error_cannot_start() {
        assert_eq!(
            FallbackReason::from_client_error(ClientError::Timeout),
            FallbackReason::NoAnswer
        );
        assert_eq!(
            FallbackReason::from_client_error(ClientError::Version),
            FallbackReason::VersionMismatch
        );
        assert!(matches!(
            FallbackReason::from_client_error(ClientError::Disconnected),
            FallbackReason::CannotStart(_)
        ));
    }
    use crate::frame::{read_frame, write_frame};
    use crate::wire;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// What a fake launch does with the agent end of the socketpair.
    #[derive(Clone, Copy)]
    enum Behaviour {
        Accept,
        Silent,
        WrongVersion,
        Refuse,
        SpawnFails,
    }

    struct Fake {
        behaviour: std::sync::Mutex<Vec<Behaviour>>,
        launches: AtomicUsize,
        /// Sockets of accepted agents, so a test can kill one by dropping its end.
        kept: std::sync::Mutex<Vec<UnixStream>>,
    }

    impl Fake {
        fn new(script: &[Behaviour]) -> Arc<Self> {
            Arc::new(Self {
                behaviour: std::sync::Mutex::new(script.iter().rev().copied().collect()),
                launches: AtomicUsize::new(0),
                kept: std::sync::Mutex::new(Vec::new()),
            })
        }
    }

    impl Launcher for Arc<Fake> {
        fn launch(&self) -> std::io::Result<UnixStream> {
            self.launches.fetch_add(1, Ordering::SeqCst);
            let next = self
                .behaviour
                .lock()
                .expect("lock")
                .pop()
                .unwrap_or(Behaviour::Refuse);
            let (ui, agent) = UnixStream::pair()?;
            match next {
                Behaviour::SpawnFails => return Err(std::io::Error::other("no flatpak-spawn")),
                Behaviour::Refuse => drop(agent),
                Behaviour::Silent => self.kept.lock().expect("lock").push(agent),
                Behaviour::Accept | Behaviour::WrongVersion => {
                    let wrong = matches!(next, Behaviour::WrongVersion);
                    let keep = agent.try_clone()?;
                    std::thread::spawn(move || {
                        let Ok(Some(frame)) = read_frame(&agent) else {
                            return;
                        };
                        let (id, _) = wire::decode(&frame.payload).expect("hello");
                        let reply = if wrong {
                            wire::Message::Error {
                                code: wire::ErrorCode::Version,
                                message: "x".into(),
                            }
                        } else {
                            wire::Message::HelloOk {
                                version: wire::PROTOCOL_VERSION,
                            }
                        };
                        write_frame(&agent, &wire::encode(id, &reply), &[]).expect("answer");
                    });
                    self.kept.lock().expect("lock").push(keep);
                }
            }
            Ok(ui)
        }
    }

    const T: Duration = Duration::from_millis(400);

    fn mode(fake: &Arc<Fake>) -> HostMode {
        HostMode::new(Some(Box::new(fake.clone())), T)
    }

    #[test]
    fn outside_a_flatpak_every_pane_is_local_with_no_notice() {
        let mode = HostMode::new(None, T);
        for _ in 0..3 {
            let selection = mode.select();
            assert!(selection.client.is_none() && selection.fallback.is_none());
        }
    }

    #[test]
    fn an_answering_agent_is_chosen_once_and_reused() {
        let fake = Fake::new(&[Behaviour::Accept]);
        let mode = mode(&fake);
        let first = mode.select().client.expect("agent mode");
        let second = mode.select().client.expect("agent mode");
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(fake.launches.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn each_failure_falls_back_to_local_with_one_notice() {
        for (behaviour, expected) in [
            (Behaviour::SpawnFails, "cannot start"),
            (Behaviour::Refuse, "cannot start"),
            (Behaviour::Silent, "no answer"),
            (Behaviour::WrongVersion, "version"),
        ] {
            let fake = Fake::new(&[behaviour]);
            let mode = mode(&fake);
            let first = mode.select();
            assert!(first.client.is_none());
            let reason = first
                .fallback
                .expect("the deciding call carries the notice");
            assert_eq!(reason.kind(), expected, "{reason:?}");
            let again = mode.select();
            assert!(
                again.client.is_none() && again.fallback.is_none(),
                "one notice only"
            );
            assert_eq!(
                fake.launches.load(Ordering::SeqCst),
                1,
                "no further launch attempts"
            );
        }
    }

    #[test]
    fn a_dead_agent_gets_exactly_one_restart() {
        let fake = Fake::new(&[Behaviour::Accept, Behaviour::Accept]);
        let mode = mode(&fake);
        let first = mode.select().client.expect("agent");
        fake.kept.lock().expect("lock").clear(); // the agent end closes: the client dies
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while first.is_alive() {
            assert!(
                std::time::Instant::now() < deadline,
                "the client never noticed"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let second = mode.select();
        assert!(second.fallback.is_none());
        let second = second.client.expect("restarted");
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(fake.launches.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_failed_restart_falls_back_for_good_with_the_notice() {
        let fake = Fake::new(&[Behaviour::Accept, Behaviour::Refuse]);
        let mode = mode(&fake);
        let first = mode.select().client.expect("agent");
        fake.kept.lock().expect("lock").clear();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while first.is_alive() {
            assert!(
                std::time::Instant::now() < deadline,
                "the client never noticed"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let after = mode.select();
        assert!(after.client.is_none());
        assert!(after.fallback.is_some());
        let later = mode.select();
        assert!(later.client.is_none() && later.fallback.is_none());
        assert_eq!(fake.launches.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn concurrent_first_spawns_start_one_agent() {
        let fake = Fake::new(&[Behaviour::Accept]);
        let mode = Arc::new(mode(&fake));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let mode = mode.clone();
                std::thread::spawn(move || mode.select().client.is_some())
            })
            .collect();
        for t in threads {
            assert!(t.join().expect("thread"));
        }
        assert_eq!(fake.launches.load(Ordering::SeqCst), 1);
    }
}
