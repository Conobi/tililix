//! Starts the real `tililix-agent` on a socketpair and speaks the protocol to it.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tililix_pty::frame::{read_frame, write_frame};
use tililix_pty::wire::{self, EnvSpec, LaunchKind, LaunchSpec, Message, Size, SpawnRequest};

pub const TIMEOUT: Duration = Duration::from_secs(10);

/// A running agent and the UI's end of its socket.
pub struct Agent {
    pub child: Child,
    pub sock: UnixStream,
    next_id: u32,
    /// Events and out-of-order frames read while waiting for a reply.
    pub pending: VecDeque<(u32, Message, Vec<OwnedFd>)>,
}

impl Agent {
    /// Starts the agent with the socket on fd 3, as `flatpak-spawn --forward-fd=3` does.
    pub fn start() -> Self {
        let (mine, theirs) = UnixStream::pair().expect("socketpair");
        let child = Command::new("sh")
            .arg("-c")
            .arg("exec \"$0\" --socket-fd=3 3<&0 0</dev/null")
            .arg(env!("CARGO_BIN_EXE_tililix-agent"))
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .spawn()
            .expect("start the agent");
        mine.set_read_timeout(Some(TIMEOUT)).expect("timeout");
        mine.set_write_timeout(Some(TIMEOUT)).expect("timeout");
        Self {
            child,
            sock: mine,
            next_id: 1,
            pending: VecDeque::new(),
        }
    }

    /// Starts the agent and completes the handshake.
    pub fn ready() -> Self {
        let mut agent = Self::start();
        let (reply, _) = agent.request(Message::Hello {
            version: wire::PROTOCOL_VERSION,
        });
        assert_eq!(
            reply,
            Message::HelloOk {
                version: wire::PROTOCOL_VERSION
            }
        );
        agent
    }

    /// The agent's pid (the `sh` wrapper `exec`s into it).
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Sends `message` and returns its id.
    pub fn send(&mut self, message: &Message) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        write_frame(&self.sock, &wire::encode(id, message), &[]).expect("send");
        id
    }

    /// Reads the next frame, decoded.
    pub fn recv(&mut self) -> (u32, Message, Vec<OwnedFd>) {
        let frame = read_frame(&self.sock)
            .expect("read")
            .expect("the agent closed the socket");
        let (id, message) = wire::decode(&frame.payload).expect("the agent sent a bad payload");
        (id, message, frame.fds)
    }

    /// Sends `message` and waits for the reply with its id, queueing events meanwhile.
    pub fn request(&mut self, message: Message) -> (Message, Vec<OwnedFd>) {
        let id = self.send(&message);
        loop {
            let (got, reply, fds) = self.recv();
            if got == id {
                return (reply, fds);
            }
            self.pending.push_back((got, reply, fds));
        }
    }

    /// The next `Exited` event for `pane`, from the queue or the socket.
    pub fn wait_exited(&mut self, pane: u64) -> i32 {
        loop {
            let (id, message, _) = match self.pending.pop_front() {
                Some(queued) => queued,
                None => self.recv(),
            };
            if let Message::Exited { pane: p, status } = message {
                assert_eq!(id, 0, "events carry id 0");
                if p == pane {
                    return status;
                }
            }
        }
    }

    /// `Spawn` for a strict command in `/`; returns the pane and its master.
    pub fn spawn_command(&mut self, argv: &[&str]) -> (u64, std::fs::File) {
        let (reply, fds) = self.request(Message::Spawn(command_request(argv, "/")));
        let Message::SpawnOk(reply) = reply else {
            panic!("spawn refused: {reply:?}")
        };
        let master = wire::take_master(fds).expect("a PTY master");
        (reply.pane, std::fs::File::from(master))
    }

    /// Open descriptors of the agent process.
    pub fn fd_count(&self) -> usize {
        std::fs::read_dir(format!("/proc/{}/fd", self.pid()))
            .expect("agent fds")
            .count()
    }

    /// Waits for the agent to exit; panics if it outlives `TIMEOUT`.
    pub fn wait_exit(&mut self) -> std::process::ExitStatus {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                return status;
            }
            assert!(Instant::now() < deadline, "the agent never exited");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A strict `Spawn` of `argv` in `cwd` with an empty environment spec.
pub fn command_request(argv: &[&str], cwd: &str) -> SpawnRequest {
    SpawnRequest {
        launch: LaunchSpec {
            kind: LaunchKind::Command {
                argv: argv.iter().map(OsString::from).collect(),
            },
            cwds: vec![OsString::from(cwd)],
            strict: true,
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

/// Reads the (non-blocking) master until `done` accepts what was read so far
/// (or the child hung up), failing after `TIMEOUT`.
pub fn read_while(master: &mut std::fs::File, done: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + TIMEOUT;
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match master.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break,
        }
        if done(&String::from_utf8_lossy(&out)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "never saw what was waited for, got {:?}",
            String::from_utf8_lossy(&out)
        );
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads the master until `needle` shows up.
pub fn read_until(master: &mut std::fs::File, needle: &str) -> String {
    read_while(master, |out| out.contains(needle))
}

/// The pid a `echo PID=$$.` command printed (the final dot marks a complete number).
pub fn read_pid(master: &mut std::fs::File) -> i32 {
    let out = read_while(master, |out| {
        out.find("PID=").is_some_and(|at| out[at..].contains('.'))
    });
    let at = out.find("PID=").expect("a PID= marker") + 4;
    out[at..]
        .split('.')
        .next()
        .expect("digits")
        .parse()
        .expect("a pid")
}

/// Types `text` into the pane.
pub fn type_into(master: &mut std::fs::File, text: &str) {
    master
        .write_all(text.as_bytes())
        .expect("write to the master");
}

/// Whether process `pid` still exists.
pub fn pid_alive(pid: i32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
        && std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|s| !s.contains(") Z"))
            .unwrap_or(false)
}
