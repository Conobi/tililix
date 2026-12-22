//! One client connection's state: the handshake, the table of panes and the
//! request handlers. No socket code here, so every rule is unit-testable.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tililix_pty::terminfo::{choose_term_in, SearchEnv};
use tililix_pty::wire::{
    EnvSpec, ErrorCode, ForegroundInfo, LaunchKind, LaunchSpec, Message, QueryReply, SpawnReply,
    SpawnRequest, PROTOCOL_VERSION,
};
use tililix_pty::{spawn_local, Launch, LocalProcess, PtyError};

/// Most live panes one agent serves; a client asking for more is refused.
pub const MAX_PANES: usize = 256;

/// Signals a client may send to a pane's child.
const ALLOWED_SIGNALS: [i32; 6] = [
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGKILL,
    libc::SIGCONT,
];

/// Cap on reading the systemd user manager's environment at start.
const SESSION_ENV_TIMEOUT: Duration = Duration::from_millis(800);
/// Cap on the `getent passwd` shell lookup at start.
const GETENT_TIMEOUT: Duration = Duration::from_millis(500);

/// What the agent knows about the host, fixed at start.
pub struct Host {
    /// The environment children derive theirs from.
    pub base_env: Vec<(OsString, OsString)>,
    /// The login shell used when a spawn names none.
    pub preferred_shell: OsString,
}

impl Host {
    /// The host session's environment (the agent's own, overridden by the
    /// systemd user manager's) and the user's login shell: passwd, then
    /// `getent passwd $USER`, then `$SHELL`, then `/bin/sh`.
    pub fn detect() -> Self {
        let base_env = crate::hostenv::merge(
            std::env::vars_os().collect(),
            crate::hostenv::session_environment(SESSION_ENV_TIMEOUT),
        );
        let var = |name: &str| {
            base_env
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        };
        let preferred_shell = tililix_pty::host::passwd_login_shell()
            .or_else(|| {
                var("USER")
                    .and_then(|user| crate::hostenv::getent_shell(&user, GETENT_TIMEOUT))
                    .filter(|shell| tililix_pty::host::usable_shell(shell))
            })
            .or_else(|| var("SHELL").filter(|shell| tililix_pty::host::usable_shell(shell)))
            .unwrap_or_else(|| OsString::from("/bin/sh"));
        Self {
            base_env,
            preferred_shell,
        }
    }
}

/// A reply, and the PTY master that must ride along as its only descriptor.
pub struct Reply {
    pub message: Message,
    pub master: Option<Arc<OwnedFd>>,
}

/// The result of one request.
pub struct Outcome {
    pub reply: Reply,
    /// The connection must end after the reply is sent.
    pub stop: bool,
}

fn answer(message: Message) -> Outcome {
    Outcome {
        reply: Reply {
            message,
            master: None,
        },
        stop: false,
    }
}

pub(crate) fn refused(code: ErrorCode, text: impl Into<String>) -> Outcome {
    answer(Message::Error {
        code,
        message: text.into(),
    })
}

/// The panes of one connection and the rules for touching them.
pub struct Session {
    host: Host,
    panes: BTreeMap<u64, LocalProcess>,
    next_pane: u64,
    max_panes: usize,
    /// Closed panes still being hung up on their own threads; they count
    /// toward `max_panes` so a child ignoring SIGHUP cannot be cycled for free.
    hanging_up: Arc<AtomicUsize>,
    handshaken: bool,
}

impl Session {
    /// An empty session that serves at most `max_panes` live panes.
    pub fn new(host: Host, max_panes: usize) -> Self {
        Self {
            host,
            panes: BTreeMap::new(),
            next_pane: 1,
            max_panes,
            hanging_up: Arc::new(AtomicUsize::new(0)),
            handshaken: false,
        }
    }

    /// Whether no pane is alive.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.panes.is_empty()
    }

    /// Serves one decoded request; `fd_count` is how many descriptors arrived
    /// with it (a request never legitimately carries any).
    pub fn handle(&mut self, message: Message, fd_count: usize) -> Outcome {
        if fd_count > 0 {
            return refused(ErrorCode::UnexpectedFds, "requests carry no descriptors");
        }
        if !self.handshaken && !matches!(message, Message::Hello { .. }) {
            return refused(ErrorCode::NotHandshaken, "send Hello first");
        }
        match message {
            Message::Hello { version } if version == PROTOCOL_VERSION => {
                self.handshaken = true;
                answer(Message::HelloOk {
                    version: PROTOCOL_VERSION,
                })
            }
            Message::Hello { .. } => {
                let mut out = refused(
                    ErrorCode::Version,
                    format!("this agent speaks protocol {PROTOCOL_VERSION}"),
                );
                out.stop = true;
                out
            }
            Message::Spawn(request) => self.spawn(request),
            Message::Query { pane } => match self.panes.get(&pane) {
                Some(process) => answer(Message::QueryOk(QueryReply {
                    cwd: process.cwd().map(PathBuf::into_os_string),
                    foreground: process.foreground_job().map(|job| ForegroundInfo {
                        pgid: job.pgid,
                        name: job.name,
                    }),
                    child_name: process.child_name(),
                })),
                None => refused(ErrorCode::UnknownPane, format!("no pane {pane}")),
            },
            Message::CheckDir { path } => {
                let found = is_absolute_dir(Path::new(&path)).then_some(path);
                answer(Message::Resolved { path: found })
            }
            Message::Resolve { program, cwd } => {
                let search = path_of(&self.host.base_env, &EnvSpec::default());
                let found = is_absolute_dir(Path::new(&cwd))
                    .then(|| {
                        Launch::command_with_path(&[program], Path::new(&cwd), search.as_deref())
                            .ok()
                    })
                    .flatten()
                    .map(|launch| launch.program().as_os_str().to_owned());
                answer(Message::Resolved { path: found })
            }
            Message::PreferredShell => answer(Message::Shell {
                path: self.host.preferred_shell.clone(),
            }),
            Message::Close { pane } => match self.panes.remove(&pane) {
                Some(process) => {
                    hang_up_in_background(process, &self.hanging_up);
                    answer(Message::Ack)
                }
                None => refused(ErrorCode::UnknownPane, format!("no pane {pane}")),
            },
            Message::Signal { pane, signo } => {
                if !ALLOWED_SIGNALS.contains(&signo) {
                    return refused(
                        ErrorCode::BadSignal,
                        format!("signal {signo} is not allowed"),
                    );
                }
                match self.panes.get(&pane) {
                    Some(process) => match process.kill(signo) {
                        Ok(()) => answer(Message::Ack),
                        Err(e) => refused(ErrorCode::Spawn, e.to_string()),
                    },
                    None => refused(ErrorCode::UnknownPane, format!("no pane {pane}")),
                }
            }
            Message::HelloOk { .. }
            | Message::SpawnOk(_)
            | Message::QueryOk(_)
            | Message::Resolved { .. }
            | Message::Shell { .. }
            | Message::Ack
            | Message::Error { .. }
            | Message::Exited { .. } => refused(ErrorCode::Malformed, "not a request"),
        }
    }

    /// Reaps children that exited since the last call, forgets their panes and
    /// returns one `Exited` event for each.
    pub fn reap(&mut self) -> Vec<Message> {
        let mut events = Vec::new();
        self.panes
            .retain(|&pane, process| match process.try_wait() {
                Ok(None) => true,
                Ok(Some(status)) => {
                    events.push(Message::Exited { pane, status });
                    false
                }
                Err(e) => {
                    log::warn!("waiting for pane {pane} failed: {e}");
                    events.push(Message::Exited { pane, status: -1 });
                    false
                }
            });
        events
    }

    /// Hangs up every child (SIGHUP, then SIGKILL after 100 ms, each bounded),
    /// in parallel so the whole takes about as long as the slowest one.
    pub fn shutdown(&mut self) {
        let workers: Vec<_> = std::mem::take(&mut self.panes)
            .into_values()
            .filter_map(|process| {
                std::thread::Builder::new()
                    .name("tililix-hangup".into())
                    .spawn(move || drop(process))
                    .ok()
            })
            .collect();
        for worker in workers {
            let _ = worker.join();
        }
    }

    /// Handles `Spawn`: validates, resolves, composes the environment, forks.
    fn spawn(&mut self, request: SpawnRequest) -> Outcome {
        let open = self.panes.len() + self.hanging_up.load(Ordering::Acquire);
        if open >= self.max_panes {
            return refused(ErrorCode::TooMany, format!("{open} panes are already open"));
        }
        if let Err(why) = validate_env(&request.env) {
            return refused(ErrorCode::Malformed, why);
        }
        let search = path_of(&self.host.base_env, &request.env);
        let home = var_of(&self.host.base_env, "HOME");
        let launch = match resolve_launch(
            &request.launch,
            search.as_deref(),
            &self.host.preferred_shell,
            home,
        ) {
            Ok(launch) => launch,
            Err(e) => return spawn_failure(e),
        };
        let without_term = compose_env(&self.host.base_env, &request.env, None);
        let term = request
            .env
            .auto_term
            .then(|| choose_term_in(&SearchEnv::from_pairs(&without_term)));
        let env = compose_env(&self.host.base_env, &request.env, term);
        let size = request.size;
        let process = match spawn_local(
            &launch,
            &env,
            size.cols,
            size.rows,
            size.x_pixels,
            size.y_pixels,
        ) {
            Ok(process) => process,
            Err(e) => return spawn_failure(e),
        };
        let pane = self.next_pane;
        self.next_pane += 1;
        let master = process.master();
        self.panes.insert(pane, process);
        Outcome {
            reply: Reply {
                message: Message::SpawnOk(SpawnReply {
                    pane,
                    title: launch.title(),
                    term: term.map(str::to_owned),
                }),
                master: Some(master),
            },
            stop: false,
        }
    }
}

/// Drops `process` (SIGHUP, a grace period, SIGKILL) on a thread of its own,
/// so a child that ignores SIGHUP never stalls the other panes. `counter`
/// counts the thread until the process is gone.
fn hang_up_in_background(process: LocalProcess, counter: &Arc<AtomicUsize>) {
    counter.fetch_add(1, Ordering::AcqRel);
    let guard = InFlight(Arc::clone(counter));
    let spawned = std::thread::Builder::new()
        .name("tililix-close".into())
        .spawn(move || {
            drop(process);
            drop(guard);
        });
    if let Err(e) = spawned {
        // The closure, and the process in it, was dropped by the failed spawn.
        log::warn!("cannot start a close thread: {e}");
    }
}

/// Decrements its counter when dropped, even if the thread never ran.
struct InFlight(Arc<AtomicUsize>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn spawn_failure(error: PtyError) -> Outcome {
    let text = error.to_string();
    match error {
        PtyError::BadCwd(_) => refused(ErrorCode::BadCwd, text),
        PtyError::CommandNotFound(_) => refused(ErrorCode::CommandNotFound, text),
        PtyError::Nul(_) => refused(ErrorCode::Nul, text),
        _ => refused(ErrorCode::Spawn, text),
    }
}

/// Whether `path` is an absolute path naming an existing directory. A path
/// with a NUL byte is never one (`metadata` fails on it).
fn is_absolute_dir(path: &Path) -> bool {
    path.is_absolute() && path.is_dir()
}

/// The `PATH` children will have: `set` wins over the base; `None` when neither has one.
fn path_of(base: &[(OsString, OsString)], spec: &EnvSpec) -> Option<OsString> {
    let find = |pairs: &[(OsString, OsString)]| {
        pairs
            .iter()
            .find(|(key, _)| key == OsStr::new("PATH"))
            .map(|(_, value)| value.clone())
    };
    find(&spec.set).or_else(|| find(base))
}

/// The value of `name` in `base`, if set.
fn var_of<'a>(base: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    base.iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_os_str())
}

/// Refuses an environment spec that breaks a protocol rule: a variable name
/// that cannot be one, `TERMINFO`/`TERMINFO_DIRS` (never set), an empty
/// prefix (it would match, and so remove, everything).
fn validate_env(spec: &EnvSpec) -> Result<(), String> {
    for (key, _) in &spec.set {
        let bytes = key.as_bytes();
        if bytes.is_empty() || bytes.contains(&b'=') || bytes.contains(&0) {
            return Err(format!("{key:?} cannot be a variable name"));
        }
        if key == "TERMINFO" || key == "TERMINFO_DIRS" {
            return Err(format!("{key:?} is never set"));
        }
    }
    if spec.unset_prefixes.iter().any(|prefix| prefix.is_empty()) {
        return Err("an empty prefix would remove every variable".to_owned());
    }
    Ok(())
}

/// The child's environment: `base` without the names in `unset`, without
/// those starting with an `unset_prefixes` entry and without those `set`
/// replaces, then `set`, then `TERM` when `term` is given.
pub fn compose_env(
    base: &[(OsString, OsString)],
    spec: &EnvSpec,
    term: Option<&str>,
) -> Vec<(OsString, OsString)> {
    let dropped = |key: &OsStr| {
        spec.unset.iter().any(|name| name == key)
            || spec
                .unset_prefixes
                .iter()
                .any(|prefix| key.as_bytes().starts_with(prefix.as_bytes()))
            || spec.set.iter().any(|(name, _)| name == key)
            || (term.is_some() && key == "TERM")
    };
    let mut env: Vec<_> = base
        .iter()
        .filter(|(key, _)| !dropped(key.as_os_str()))
        .cloned()
        .collect();
    env.extend(
        spec.set
            .iter()
            .filter(|(key, _)| !(term.is_some() && key == "TERM"))
            .cloned(),
    );
    if let Some(term) = term {
        env.push((OsString::from("TERM"), OsString::from(term)));
    }
    env
}

/// Builds the validated [`Launch`] a [`LaunchSpec`] asks for, on this host.
fn resolve_launch(
    spec: &LaunchSpec,
    search_path: Option<&OsStr>,
    preferred_shell: &OsStr,
    home: Option<&OsStr>,
) -> Result<Launch, PtyError> {
    let cwd = pick_cwd(&spec.cwds, spec.strict, home)?;
    match &spec.kind {
        LaunchKind::Command { argv } => Launch::command_with_path(argv, &cwd, search_path),
        LaunchKind::Shell { shell } => {
            let wanted = shell.as_deref().unwrap_or(preferred_shell);
            let first = Launch::login_shell_with_path(wanted, &cwd, search_path);
            if spec.strict {
                first
            } else {
                first.or_else(|_| {
                    Launch::login_shell_with_path(OsStr::new("/bin/sh"), &cwd, search_path)
                })
            }
        }
    }
}

/// The directory a pane starts in. Strict: the first candidate, which must be an
/// absolute directory (an error otherwise); with no candidate, the default.
/// Not strict: the first candidate that is one, else the default. The default is
/// `home` when that is an absolute directory, else `/`.
fn pick_cwd(
    candidates: &[OsString],
    strict: bool,
    home: Option<&OsStr>,
) -> Result<PathBuf, PtyError> {
    let default = home
        .map(Path::new)
        .filter(|dir| is_absolute_dir(dir))
        .unwrap_or(Path::new("/"));
    if strict {
        let first = candidates.first().map_or(default, |c| Path::new(c));
        return if is_absolute_dir(first) {
            Ok(first.to_path_buf())
        } else {
            Err(PtyError::BadCwd(first.to_path_buf()))
        };
    }
    Ok(candidates
        .iter()
        .map(Path::new)
        .find(|candidate| is_absolute_dir(candidate))
        .unwrap_or(default)
        .to_path_buf())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;
    use tililix_pty::wire::{
        EnvSpec, ErrorCode, LaunchKind, LaunchSpec, Message, Size, SpawnRequest, PROTOCOL_VERSION,
    };

    fn os(s: &str) -> OsString {
        OsString::from(s)
    }

    fn host() -> Host {
        Host {
            base_env: vec![
                (os("PATH"), os("/usr/bin:/bin")),
                (os("HOME"), os("/nonexistent-home")),
                (os("TMUX"), os("/tmp/tmux-1/default,1,0")),
                (os("GHOSTTY_RESOURCES_DIR"), os("/x")),
                (os("KEEP"), os("base")),
            ],
            preferred_shell: os("/bin/sh"),
        }
    }

    fn session() -> Session {
        let mut session = Session::new(host(), 8);
        let out = session.handle(
            Message::Hello {
                version: PROTOCOL_VERSION,
            },
            0,
        );
        assert_eq!(
            out.reply.message,
            Message::HelloOk {
                version: PROTOCOL_VERSION
            }
        );
        session
    }

    fn command(argv: &[&str], cwd: &str, strict: bool) -> SpawnRequest {
        SpawnRequest {
            launch: LaunchSpec {
                kind: LaunchKind::Command {
                    argv: argv.iter().map(|a| os(a)).collect(),
                },
                cwds: vec![os(cwd)],
                strict,
            },
            env: EnvSpec::default(),
            size: Size {
                cols: 80,
                rows: 24,
                x_pixels: 0,
                y_pixels: 0,
            },
        }
    }

    fn error_code(out: &Outcome) -> ErrorCode {
        match &out.reply.message {
            Message::Error { code, .. } => *code,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    #[test]
    fn nothing_but_hello_is_served_before_the_handshake() {
        let mut session = Session::new(host(), 8);
        let out = session.handle(Message::PreferredShell, 0);
        assert_eq!(error_code(&out), ErrorCode::NotHandshaken);
        assert!(!out.stop);
    }

    #[test]
    fn another_protocol_version_is_refused_and_ends_the_session() {
        let mut session = Session::new(host(), 8);
        let out = session.handle(
            Message::Hello {
                version: PROTOCOL_VERSION + 1,
            },
            0,
        );
        assert_eq!(error_code(&out), ErrorCode::Version);
        assert!(out.stop);
    }

    #[test]
    fn a_request_with_descriptors_attached_is_refused() {
        let mut session = session();
        assert_eq!(
            error_code(&session.handle(Message::PreferredShell, 1)),
            ErrorCode::UnexpectedFds
        );
    }

    #[test]
    fn replies_and_events_are_not_requests() {
        let mut session = session();
        for message in [
            Message::Ack,
            Message::Exited { pane: 1, status: 0 },
            Message::HelloOk { version: 1 },
        ] {
            assert_eq!(
                error_code(&session.handle(message, 0)),
                ErrorCode::Malformed
            );
        }
    }

    #[test]
    fn spawn_returns_a_master_and_a_fresh_pane_id_each_time() {
        let mut session = session();
        let first = session.handle(
            Message::Spawn(command(&["/bin/sh", "-c", "exec sleep 30"], "/", true)),
            0,
        );
        let second = session.handle(
            Message::Spawn(command(&["/bin/sh", "-c", "exec sleep 30"], "/", true)),
            0,
        );
        let ids: Vec<u64> = [&first, &second]
            .iter()
            .map(|o| match &o.reply.message {
                Message::SpawnOk(reply) => reply.pane,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(ids, [1, 2]);
        assert!(first.reply.master.is_some() && second.reply.master.is_some());
        session.shutdown();
    }

    #[test]
    fn a_strict_spawn_reports_a_missing_directory_and_program() {
        let mut session = session();
        let bad_dir = session.handle(
            Message::Spawn(command(&["/bin/sh"], "/nonexistent/x", true)),
            0,
        );
        assert_eq!(error_code(&bad_dir), ErrorCode::BadCwd);
        let relative = session.handle(Message::Spawn(command(&["/bin/sh"], "tmp", true)), 0);
        assert_eq!(error_code(&relative), ErrorCode::BadCwd);
        let missing = session.handle(
            Message::Spawn(command(&["tililix-no-such-program"], "/", true)),
            0,
        );
        assert_eq!(error_code(&missing), ErrorCode::CommandNotFound);
    }

    #[test]
    fn a_non_strict_shell_falls_back_to_an_existing_directory_and_a_shell() {
        let mut session = session();
        let req = SpawnRequest {
            launch: LaunchSpec {
                kind: LaunchKind::Shell {
                    shell: Some(os("tililix-no-such-shell")),
                },
                cwds: vec![os("/nonexistent/a"), os("relative"), os("/tmp")],
                strict: false,
            },
            env: EnvSpec::default(),
            size: Size {
                cols: 80,
                rows: 24,
                x_pixels: 0,
                y_pixels: 0,
            },
        };
        let out = session.handle(Message::Spawn(req), 0);
        assert!(
            matches!(out.reply.message, Message::SpawnOk(_)),
            "{:?}",
            out.reply.message
        );
        session.shutdown();
    }

    #[test]
    fn nul_bytes_and_bad_variable_names_are_refused_without_forking() {
        let mut session = session();
        let nul_cwd = session.handle(Message::Spawn(command(&["/bin/sh"], "/tmp\0x", true)), 0);
        assert!(matches!(
            error_code(&nul_cwd),
            ErrorCode::BadCwd | ErrorCode::Nul
        ));
        let nul_arg = session.handle(Message::Spawn(command(&["/bin/sh", "a\0b"], "/", true)), 0);
        assert_eq!(error_code(&nul_arg), ErrorCode::Nul);
        for key in ["", "A=B", "A\0B"] {
            let mut req = command(&["/bin/sh"], "/", true);
            req.env.set = vec![(os(key), os("v"))];
            assert_eq!(
                error_code(&session.handle(Message::Spawn(req), 0)),
                ErrorCode::Malformed,
                "{key:?}"
            );
        }
        let mut req = command(&["/bin/sh"], "/", true);
        req.env.set = vec![(os("A"), OsString::from_vec(b"v\0w".to_vec()))];
        assert_eq!(
            error_code(&session.handle(Message::Spawn(req), 0)),
            ErrorCode::Nul
        );
        assert!(
            session.is_empty(),
            "a refused spawn must leave no pane behind"
        );
    }

    #[test]
    fn terminfo_variables_are_never_set_and_empty_prefixes_are_refused() {
        let mut session = session();
        for name in ["TERMINFO", "TERMINFO_DIRS"] {
            let mut req = command(&["/bin/sh"], "/", true);
            req.env.set = vec![(os(name), os("/x"))];
            assert_eq!(
                error_code(&session.handle(Message::Spawn(req), 0)),
                ErrorCode::Malformed
            );
        }
        let mut req = command(&["/bin/sh"], "/", true);
        req.env.unset_prefixes = vec![os("")];
        assert_eq!(
            error_code(&session.handle(Message::Spawn(req), 0)),
            ErrorCode::Malformed
        );
    }

    #[test]
    fn the_environment_is_the_base_minus_unset_plus_set() {
        let spec = EnvSpec {
            auto_term: false,
            set: vec![(os("KEEP"), os("ui")), (os("NEW"), os("1"))],
            unset: vec![os("TMUX")],
            unset_prefixes: vec![os("GHOSTTY_")],
        };
        let env = compose_env(&host().base_env, &spec, Some("xterm-256color"));
        let get = |k: &str| env.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        assert_eq!(get("KEEP"), Some(os("ui")), "set replaces the base value");
        assert_eq!(get("NEW"), Some(os("1")));
        assert_eq!(
            get("PATH"),
            Some(os("/usr/bin:/bin")),
            "unmentioned base variables stay"
        );
        assert_eq!(get("TMUX"), None);
        assert_eq!(get("GHOSTTY_RESOURCES_DIR"), None);
        assert_eq!(get("TERM"), Some(os("xterm-256color")));
        assert_eq!(env.iter().filter(|(k, _)| k == "KEEP").count(), 1);
    }

    #[test]
    fn auto_term_is_chosen_on_the_host_and_terminfo_is_left_alone() {
        let mut session = session();
        let mut req = command(&["/bin/sh", "-c", "exit 0"], "/", true);
        req.env.auto_term = true;
        let out = session.handle(Message::Spawn(req), 0);
        let Message::SpawnOk(reply) = &out.reply.message else {
            panic!("{:?}", out.reply.message)
        };
        assert!(
            matches!(
                reply.term.as_deref(),
                Some("xterm-tililix-256color" | "xterm-256color")
            ),
            "{:?}",
            reply.term
        );
        session.shutdown();
    }

    #[test]
    fn the_pane_limit_is_enforced() {
        let mut session = Session::new(host(), 2);
        session.handle(
            Message::Hello {
                version: PROTOCOL_VERSION,
            },
            0,
        );
        for _ in 0..2 {
            let out = session.handle(
                Message::Spawn(command(&["/bin/sh", "-c", "exec sleep 30"], "/", true)),
                0,
            );
            assert!(matches!(out.reply.message, Message::SpawnOk(_)));
        }
        let third = session.handle(
            Message::Spawn(command(&["/bin/sh", "-c", "exec sleep 30"], "/", true)),
            0,
        );
        assert_eq!(error_code(&third), ErrorCode::TooMany);
        session.shutdown();
    }

    #[test]
    fn unknown_closed_and_recycled_pane_ids_are_refused() {
        let mut session = session();
        for pane in [0, 42, u64::MAX] {
            assert_eq!(
                error_code(&session.handle(Message::Query { pane }, 0)),
                ErrorCode::UnknownPane
            );
            assert_eq!(
                error_code(&session.handle(Message::Close { pane }, 0)),
                ErrorCode::UnknownPane
            );
            assert_eq!(
                error_code(&session.handle(
                    Message::Signal {
                        pane,
                        signo: libc::SIGTERM
                    },
                    0
                )),
                ErrorCode::UnknownPane
            );
        }
        let out = session.handle(
            Message::Spawn(command(&["/bin/sh", "-c", "exec sleep 30"], "/", true)),
            0,
        );
        let Message::SpawnOk(reply) = out.reply.message else {
            panic!()
        };
        let close = session.handle(Message::Close { pane: reply.pane }, 0);
        assert_eq!(close.reply.message, Message::Ack);
        assert_eq!(
            error_code(&session.handle(Message::Query { pane: reply.pane }, 0)),
            ErrorCode::UnknownPane
        );
        assert_eq!(
            error_code(&session.handle(Message::Close { pane: reply.pane }, 0)),
            ErrorCode::UnknownPane
        );
        let next = session.handle(
            Message::Spawn(command(&["/bin/sh", "-c", "exec sleep 30"], "/", true)),
            0,
        );
        let Message::SpawnOk(next) = next.reply.message else {
            panic!()
        };
        assert!(next.pane > reply.pane, "pane ids are never reused");
        session.shutdown();
    }

    #[test]
    fn panes_still_hanging_up_count_toward_the_limit() {
        let mut session = Session::new(host(), 2);
        session.handle(
            Message::Hello {
                version: PROTOCOL_VERSION,
            },
            0,
        );
        let stubborn = ["/bin/sh", "-c", "trap '' HUP; exec sleep 30"];
        let mut panes = Vec::new();
        for _ in 0..2 {
            let out = session.handle(Message::Spawn(command(&stubborn, "/", true)), 0);
            let Message::SpawnOk(reply) = out.reply.message else {
                panic!("{:?}", out.reply.message)
            };
            panes.push(reply.pane);
        }
        for pane in panes {
            let out = session.handle(Message::Close { pane }, 0);
            assert_eq!(out.reply.message, Message::Ack);
        }
        assert!(session.is_empty());
        let refused = session.handle(
            Message::Spawn(command(&["/bin/sh", "-c", "exec sleep 30"], "/", true)),
            0,
        );
        assert_eq!(error_code(&refused), ErrorCode::TooMany);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let out = session.handle(
                Message::Spawn(command(&["/bin/sh", "-c", "exec sleep 30"], "/", true)),
                0,
            );
            if matches!(out.reply.message, Message::SpawnOk(_)) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the hang-ups never ended"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        session.shutdown();
    }

    #[test]
    fn only_the_listed_signals_can_be_sent() {
        let mut session = session();
        let out = session.handle(
            Message::Spawn(command(&["/bin/sh", "-c", "exec sleep 30"], "/", true)),
            0,
        );
        let Message::SpawnOk(reply) = out.reply.message else {
            panic!()
        };
        for signo in [
            0,
            libc::SIGSEGV,
            libc::SIGSTOP,
            libc::SIGUSR1,
            64,
            -1,
            i32::MAX,
        ] {
            assert_eq!(
                error_code(&session.handle(
                    Message::Signal {
                        pane: reply.pane,
                        signo
                    },
                    0
                )),
                ErrorCode::BadSignal,
                "{signo}"
            );
        }
        let ok = session.handle(
            Message::Signal {
                pane: reply.pane,
                signo: libc::SIGTERM,
            },
            0,
        );
        assert_eq!(ok.reply.message, Message::Ack);
        session.shutdown();
    }

    #[test]
    fn path_and_directory_probes_are_answered_on_the_host() {
        let mut session = session();
        let dir = session.handle(Message::CheckDir { path: os("/tmp") }, 0);
        assert_eq!(
            dir.reply.message,
            Message::Resolved {
                path: Some(os("/tmp"))
            }
        );
        for bad in ["/nonexistent/x", "relative", "/tmp\0x", ""] {
            let out = session.handle(Message::CheckDir { path: os(bad) }, 0);
            assert_eq!(
                out.reply.message,
                Message::Resolved { path: None },
                "{bad:?}"
            );
        }
        let sh = session.handle(
            Message::Resolve {
                program: os("sh"),
                cwd: os("/"),
            },
            0,
        );
        assert!(matches!(
            sh.reply.message,
            Message::Resolved { path: Some(_) }
        ));
        let none = session.handle(
            Message::Resolve {
                program: os("tililix-no-such"),
                cwd: os("/"),
            },
            0,
        );
        assert_eq!(none.reply.message, Message::Resolved { path: None });
        let shell = session.handle(Message::PreferredShell, 0);
        assert_eq!(
            shell.reply.message,
            Message::Shell {
                path: os("/bin/sh")
            }
        );
    }

    #[test]
    fn no_usable_candidate_means_the_home_directory_when_it_is_usable() {
        let home = Some(OsStr::new("/tmp"));
        let relative = Some(OsStr::new("relative"));
        assert_eq!(
            pick_cwd(&[], false, home).expect("ok"),
            PathBuf::from("/tmp")
        );
        assert_eq!(
            pick_cwd(&[], true, home).expect("ok"),
            PathBuf::from("/tmp")
        );
        assert_eq!(
            pick_cwd(&[os("/nonexistent")], false, home).expect("ok"),
            PathBuf::from("/tmp")
        );
        assert_eq!(pick_cwd(&[], false, None).expect("ok"), PathBuf::from("/"));
        assert_eq!(
            pick_cwd(&[], false, relative).expect("ok"),
            PathBuf::from("/")
        );
        assert!(
            pick_cwd(&[os("/nonexistent")], true, home).is_err(),
            "strict never falls back"
        );
    }

    #[test]
    fn a_child_that_exits_is_reported_once_and_forgotten() {
        let mut session = session();
        let out = session.handle(
            Message::Spawn(command(&["/bin/sh", "-c", "exit 5"], "/", true)),
            0,
        );
        let Message::SpawnOk(reply) = out.reply.message else {
            panic!()
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let events = loop {
            let events = session.reap();
            if !events.is_empty() {
                break events;
            }
            assert!(std::time::Instant::now() < deadline, "never reaped");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let [Message::Exited { pane, status }] = events.as_slice() else {
            panic!("{events:?}")
        };
        assert_eq!(*pane, reply.pane);
        assert_eq!(libc::WEXITSTATUS(*status), 5);
        assert!(session.reap().is_empty());
        assert_eq!(
            error_code(&session.handle(Message::Query { pane: reply.pane }, 0)),
            ErrorCode::UnknownPane
        );
    }
}
