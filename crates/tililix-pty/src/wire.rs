//! The agent protocol: message types and their binary encoding.
//!
//! Requests flow UI to agent and carry a non-zero id the reply echoes; the
//! agent also sends unsolicited events with id 0. Decoding enforces every
//! limit below, so a peer's length field never decides an allocation.

use std::ffi::OsString;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

/// Bumped on any incompatible change; the handshake refuses a mismatch.
pub const PROTOCOL_VERSION: u32 = 1;
/// Longest path, program or shell name (`PATH_MAX`).
pub const MAX_PATH_LEN: usize = 4096;
/// Longest argument or environment value.
pub const MAX_VALUE_LEN: usize = 128 * 1024;
/// Longest environment name and longest text field (messages, command names).
pub const MAX_TEXT_LEN: usize = 4096;
/// Most entries in any list (argv, environment, candidate directories).
pub const MAX_ITEMS: usize = 4096;

/// Why a payload is not a message, or a descriptor set not a master.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    /// The payload ended inside a field.
    #[error("payload ends inside a field")]
    Truncated,
    /// Bytes remain after the last field.
    #[error("bytes remain after the message")]
    Trailing,
    /// A field is longer than its limit.
    #[error("a field exceeds its length limit")]
    TooLong,
    /// A list has more than [`MAX_ITEMS`] entries.
    #[error("a list exceeds its item limit")]
    TooManyItems,
    /// A text field is not UTF-8.
    #[error("a text field is not UTF-8")]
    NotUtf8,
    /// A flag byte other than 0 or 1.
    #[error("a flag byte is neither 0 nor 1")]
    BadBool,
    /// A message kind this version does not know.
    #[error("unknown message kind {0}")]
    UnknownKind(u8),
    /// An error code this version does not know.
    #[error("unknown error code {0}")]
    UnknownCode(u8),
    /// A reply that should carry one master descriptor carried this many.
    #[error("expected exactly one descriptor, got {0}")]
    FdCount(usize),
    /// The descriptor is not the master side of a PTY.
    #[error("the descriptor is not a PTY master")]
    NotAPty,
}

/// Why the agent refused a request; the message text is for logs, the code for logic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ErrorCode {
    /// The request did not decode or broke a rule of its own.
    Malformed = 1,
    /// A request arrived with descriptors attached.
    UnexpectedFds = 2,
    /// No live pane has this id.
    UnknownPane = 3,
    /// The directory does not exist, is not absolute or is not a directory.
    BadCwd = 4,
    /// The program was not found or is not executable.
    CommandNotFound = 5,
    /// A path, argument or variable holds a NUL byte.
    Nul = 6,
    /// The system refused to create the PTY or the process.
    Spawn = 7,
    /// The agent already holds its maximum of live panes.
    TooMany = 8,
    /// The client speaks another protocol version.
    Version = 9,
    /// A signal outside the allowed set.
    BadSignal = 10,
    /// A request other than `Hello` before the handshake.
    NotHandshaken = 11,
}

impl ErrorCode {
    fn from_u8(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Self::Malformed,
            2 => Self::UnexpectedFds,
            3 => Self::UnknownPane,
            4 => Self::BadCwd,
            5 => Self::CommandNotFound,
            6 => Self::Nul,
            7 => Self::Spawn,
            8 => Self::TooMany,
            9 => Self::Version,
            10 => Self::BadSignal,
            11 => Self::NotHandshaken,
            _ => return None,
        })
    }
}

/// The terminal grid and its pixel size, as `TIOCSWINSZ` takes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub x_pixels: u16,
    pub y_pixels: u16,
}

/// What to run: the user's login shell, or an argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchKind {
    /// A login shell; `None` asks for the host's preferred shell.
    Shell { shell: Option<OsString> },
    /// `argv[0]` resolved on the child's `PATH`, argv passed verbatim.
    Command { argv: Vec<OsString> },
}

/// A launch the agent resolves on the host. `cwds` are candidates in order;
/// `strict` makes the first one mandatory and every failure an error, while
/// non-strict falls back (first existing candidate, else the host `$HOME`, else
/// `/`; shell, else `/bin/sh`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub kind: LaunchKind,
    pub cwds: Vec<OsString>,
    pub strict: bool,
}

/// How the child's environment derives from the agent's base environment.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EnvSpec {
    /// The agent chooses `TERM` (the Tililix entry when the host has it) and overrides any `TERM` in `set`.
    pub auto_term: bool,
    /// Variables to set, replacing the base's. `TERMINFO` and `TERMINFO_DIRS` are refused.
    pub set: Vec<(OsString, OsString)>,
    /// Variable names removed from the base.
    pub unset: Vec<OsString>,
    /// Every base variable starting with one of these (non-empty) prefixes is removed.
    pub unset_prefixes: Vec<OsString>,
}

/// A `Spawn` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnRequest {
    pub launch: LaunchSpec,
    pub env: EnvSpec,
    pub size: Size,
}

/// The answer to `Spawn`; the PTY master rides along as the frame's only descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnReply {
    pub pane: u64,
    /// The launch's title (`Launch::title`), `None` for a login shell.
    pub title: Option<String>,
    /// The `TERM` given to the child when `auto_term` was set.
    pub term: Option<String>,
}

/// A job holding a pane's foreground.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundInfo {
    pub pgid: i32,
    pub name: Option<String>,
}

/// The answer to `Query`: one snapshot of the pane's process state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryReply {
    pub cwd: Option<OsString>,
    pub foreground: Option<ForegroundInfo>,
    pub child_name: Option<String>,
}

/// Every message of both directions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    // UI to agent
    Hello { version: u32 },
    Spawn(SpawnRequest),
    Query { pane: u64 },
    CheckDir { path: OsString },
    Resolve { program: OsString, cwd: OsString },
    PreferredShell,
    Close { pane: u64 },
    Signal { pane: u64, signo: i32 },
    // agent to UI
    HelloOk { version: u32 },
    SpawnOk(SpawnReply),
    QueryOk(QueryReply),
    Resolved { path: Option<OsString> },
    Shell { path: OsString },
    Ack,
    Error { code: ErrorCode, message: String },
    Exited { pane: u64, status: i32 },
}

const K_HELLO: u8 = 1;
const K_SPAWN: u8 = 2;
const K_QUERY: u8 = 3;
const K_CHECK_DIR: u8 = 4;
const K_RESOLVE: u8 = 5;
const K_PREFERRED_SHELL: u8 = 6;
const K_CLOSE: u8 = 7;
const K_SIGNAL: u8 = 8;
const K_HELLO_OK: u8 = 64;
const K_SPAWN_OK: u8 = 65;
const K_QUERY_OK: u8 = 66;
const K_RESOLVED: u8 = 67;
const K_SHELL: u8 = 68;
const K_ACK: u8 = 69;
const K_ERROR: u8 = 127;
const K_EXITED: u8 = 96;

/// Appends fields to a payload.
struct Out(Vec<u8>);

impl Out {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    fn bytes(&mut self, v: &[u8]) {
        // A field beyond u32 cannot fit a frame; the frame layer refuses the whole payload.
        self.u32(u32::try_from(v.len()).unwrap_or(u32::MAX));
        self.0.extend_from_slice(v);
    }
    fn os(&mut self, v: &OsString) {
        self.bytes(v.as_bytes());
    }
    fn opt_os(&mut self, v: &Option<OsString>) {
        self.bool(v.is_some());
        if let Some(v) = v {
            self.os(v);
        }
    }
    fn opt_text(&mut self, v: &Option<String>) {
        self.bool(v.is_some());
        if let Some(v) = v {
            self.bytes(v.as_bytes());
        }
    }
    fn list(&mut self, items: &[OsString]) {
        self.u32(u32::try_from(items.len()).unwrap_or(u32::MAX));
        for item in items {
            self.os(item);
        }
    }
}

/// `text` cut on a char boundary, with a trailing "…", to fit [`MAX_TEXT_LEN`].
///
/// Free-text fields the peer builds from untrusted input (an error naming a
/// path) must never make a reply the other side refuses to decode.
fn clip_text(text: &str) -> std::borrow::Cow<'_, str> {
    const ELLIPSIS: &str = "…";
    if text.len() <= MAX_TEXT_LEN {
        return text.into();
    }
    let mut end = MAX_TEXT_LEN - ELLIPSIS.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ELLIPSIS}", &text[..end]).into()
}

/// Encodes `message` with request id `id` (0 for events). An `Error` message
/// longer than [`MAX_TEXT_LEN`] is clipped.
pub fn encode(id: u32, message: &Message) -> Vec<u8> {
    let mut out = Out(Vec::new());
    let kind = match message {
        Message::Hello { .. } => K_HELLO,
        Message::Spawn(_) => K_SPAWN,
        Message::Query { .. } => K_QUERY,
        Message::CheckDir { .. } => K_CHECK_DIR,
        Message::Resolve { .. } => K_RESOLVE,
        Message::PreferredShell => K_PREFERRED_SHELL,
        Message::Close { .. } => K_CLOSE,
        Message::Signal { .. } => K_SIGNAL,
        Message::HelloOk { .. } => K_HELLO_OK,
        Message::SpawnOk(_) => K_SPAWN_OK,
        Message::QueryOk(_) => K_QUERY_OK,
        Message::Resolved { .. } => K_RESOLVED,
        Message::Shell { .. } => K_SHELL,
        Message::Ack => K_ACK,
        Message::Error { .. } => K_ERROR,
        Message::Exited { .. } => K_EXITED,
    };
    out.u8(kind);
    out.u32(id);
    match message {
        Message::Hello { version } | Message::HelloOk { version } => out.u32(*version),
        Message::Spawn(req) => {
            match &req.launch.kind {
                LaunchKind::Shell { shell } => {
                    out.u8(0);
                    out.opt_os(shell);
                }
                LaunchKind::Command { argv } => {
                    out.u8(1);
                    out.list(argv);
                }
            }
            out.list(&req.launch.cwds);
            out.bool(req.launch.strict);
            out.bool(req.env.auto_term);
            out.u32(u32::try_from(req.env.set.len()).unwrap_or(u32::MAX));
            for (key, value) in &req.env.set {
                out.os(key);
                out.os(value);
            }
            out.list(&req.env.unset);
            out.list(&req.env.unset_prefixes);
            for v in [
                req.size.cols,
                req.size.rows,
                req.size.x_pixels,
                req.size.y_pixels,
            ] {
                out.u16(v);
            }
        }
        Message::Query { pane } | Message::Close { pane } => out.u64(*pane),
        Message::CheckDir { path } => out.os(path),
        Message::Resolve { program, cwd } => {
            out.os(program);
            out.os(cwd);
        }
        Message::PreferredShell | Message::Ack => {}
        Message::Signal { pane, signo } => {
            out.u64(*pane);
            out.i32(*signo);
        }
        Message::SpawnOk(reply) => {
            out.u64(reply.pane);
            out.opt_text(&reply.title);
            out.opt_text(&reply.term);
        }
        Message::QueryOk(reply) => {
            out.opt_os(&reply.cwd);
            out.bool(reply.foreground.is_some());
            if let Some(job) = &reply.foreground {
                out.i32(job.pgid);
                out.opt_text(&job.name);
            }
            out.opt_text(&reply.child_name);
        }
        Message::Resolved { path } => out.opt_os(path),
        Message::Shell { path } => out.os(path),
        Message::Error { code, message } => {
            out.u8(*code as u8);
            out.bytes(clip_text(message).as_bytes());
        }
        Message::Exited { pane, status } => {
            out.u64(*pane);
            out.i32(*status);
        }
    }
    out.0
}

/// The request id of a payload, readable even when the rest does not decode,
/// so a refusal can still be addressed.
pub fn peek_id(payload: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(payload.get(1..5)?.try_into().ok()?))
}

/// Reads fields from a payload, checking every bound.
struct In<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], WireError> {
        let end = self.pos.checked_add(n).ok_or(WireError::Truncated)?;
        let slice = self.buf.get(self.pos..end).ok_or(WireError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8, WireError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, WireError> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().map_err(|_| WireError::Truncated)?,
        ))
    }
    fn u32(&mut self) -> Result<u32, WireError> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().map_err(|_| WireError::Truncated)?,
        ))
    }
    fn u64(&mut self) -> Result<u64, WireError> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().map_err(|_| WireError::Truncated)?,
        ))
    }
    fn i32(&mut self) -> Result<i32, WireError> {
        Ok(i32::from_le_bytes(
            self.take(4)?.try_into().map_err(|_| WireError::Truncated)?,
        ))
    }
    fn bool(&mut self) -> Result<bool, WireError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(WireError::BadBool),
        }
    }
    /// A length-prefixed byte string of at most `max` bytes.
    fn bytes(&mut self, max: usize) -> Result<&'a [u8], WireError> {
        let len = self.u32()? as usize;
        if len > max {
            return Err(WireError::TooLong);
        }
        self.take(len)
    }
    fn os(&mut self, max: usize) -> Result<OsString, WireError> {
        Ok(OsString::from_vec(self.bytes(max)?.to_vec()))
    }
    fn text(&mut self) -> Result<String, WireError> {
        String::from_utf8(self.bytes(MAX_TEXT_LEN)?.to_vec()).map_err(|_| WireError::NotUtf8)
    }
    fn opt_os(&mut self, max: usize) -> Result<Option<OsString>, WireError> {
        if self.bool()? {
            self.os(max).map(Some)
        } else {
            Ok(None)
        }
    }
    fn opt_text(&mut self) -> Result<Option<String>, WireError> {
        if self.bool()? {
            self.text().map(Some)
        } else {
            Ok(None)
        }
    }
    fn count(&mut self) -> Result<usize, WireError> {
        let n = self.u32()? as usize;
        if n > MAX_ITEMS {
            return Err(WireError::TooManyItems);
        }
        Ok(n)
    }
    fn list(&mut self, max: usize) -> Result<Vec<OsString>, WireError> {
        let n = self.count()?;
        (0..n).map(|_| self.os(max)).collect()
    }
}

/// Decodes one payload into its id and message.
///
/// # Errors
///
/// A [`WireError`] naming the first rule the payload breaks.
pub fn decode(payload: &[u8]) -> Result<(u32, Message), WireError> {
    let mut r = In {
        buf: payload,
        pos: 0,
    };
    let kind = r.u8()?;
    let id = r.u32()?;
    let message = match kind {
        K_HELLO => Message::Hello { version: r.u32()? },
        K_HELLO_OK => Message::HelloOk { version: r.u32()? },
        K_SPAWN => {
            let kind = match r.u8()? {
                0 => LaunchKind::Shell {
                    shell: r.opt_os(MAX_PATH_LEN)?,
                },
                1 => LaunchKind::Command {
                    argv: r.list(MAX_VALUE_LEN)?,
                },
                other => return Err(WireError::UnknownKind(other)),
            };
            let cwds = r.list(MAX_PATH_LEN)?;
            let strict = r.bool()?;
            let auto_term = r.bool()?;
            let n = r.count()?;
            let set = (0..n)
                .map(|_| Ok((r.os(MAX_TEXT_LEN)?, r.os(MAX_VALUE_LEN)?)))
                .collect::<Result<Vec<_>, WireError>>()?;
            let unset = r.list(MAX_TEXT_LEN)?;
            let unset_prefixes = r.list(MAX_TEXT_LEN)?;
            let size = Size {
                cols: r.u16()?,
                rows: r.u16()?,
                x_pixels: r.u16()?,
                y_pixels: r.u16()?,
            };
            Message::Spawn(SpawnRequest {
                launch: LaunchSpec { kind, cwds, strict },
                env: EnvSpec {
                    auto_term,
                    set,
                    unset,
                    unset_prefixes,
                },
                size,
            })
        }
        K_QUERY => Message::Query { pane: r.u64()? },
        K_CLOSE => Message::Close { pane: r.u64()? },
        K_CHECK_DIR => Message::CheckDir {
            path: r.os(MAX_PATH_LEN)?,
        },
        K_RESOLVE => Message::Resolve {
            program: r.os(MAX_PATH_LEN)?,
            cwd: r.os(MAX_PATH_LEN)?,
        },
        K_PREFERRED_SHELL => Message::PreferredShell,
        K_SIGNAL => Message::Signal {
            pane: r.u64()?,
            signo: r.i32()?,
        },
        K_SPAWN_OK => Message::SpawnOk(SpawnReply {
            pane: r.u64()?,
            title: r.opt_text()?,
            term: r.opt_text()?,
        }),
        K_QUERY_OK => {
            let cwd = r.opt_os(MAX_PATH_LEN)?;
            let foreground = if r.bool()? {
                Some(ForegroundInfo {
                    pgid: r.i32()?,
                    name: r.opt_text()?,
                })
            } else {
                None
            };
            Message::QueryOk(QueryReply {
                cwd,
                foreground,
                child_name: r.opt_text()?,
            })
        }
        K_RESOLVED => Message::Resolved {
            path: r.opt_os(MAX_PATH_LEN)?,
        },
        K_SHELL => Message::Shell {
            path: r.os(MAX_PATH_LEN)?,
        },
        K_ACK => Message::Ack,
        K_ERROR => {
            let code = r.u8()?;
            let code = ErrorCode::from_u8(code).ok_or(WireError::UnknownCode(code))?;
            Message::Error {
                code,
                message: r.text()?,
            }
        }
        K_EXITED => Message::Exited {
            pane: r.u64()?,
            status: r.i32()?,
        },
        other => return Err(WireError::UnknownKind(other)),
    };
    if r.pos != payload.len() {
        return Err(WireError::Trailing);
    }
    Ok((id, message))
}

/// The PTY master of a `SpawnOk` frame: exactly one descriptor, and a real
/// master. A peer that passes none, several or an unrelated file is refused,
/// so a confused or hostile agent cannot make the UI read or write a random fd.
///
/// # Errors
///
/// [`WireError::FdCount`] or [`WireError::NotAPty`]; every descriptor is closed.
pub fn take_master(mut fds: Vec<OwnedFd>) -> Result<OwnedFd, WireError> {
    if fds.len() != 1 {
        return Err(WireError::FdCount(fds.len()));
    }
    let fd = fds.remove(0);
    if crate::ffi::is_pty_master(fd.as_fd()) {
        Ok(fd)
    } else {
        Err(WireError::NotAPty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    fn os(s: &str) -> OsString {
        OsString::from(s)
    }

    /// One of every message, with every optional field both present and absent somewhere.
    fn samples() -> Vec<Message> {
        vec![
            Message::Hello { version: 1 },
            Message::Spawn(SpawnRequest {
                launch: LaunchSpec {
                    kind: LaunchKind::Shell {
                        shell: Some(os("/bin/zsh")),
                    },
                    cwds: vec![os("/home/u"), os("/")],
                    strict: false,
                },
                env: EnvSpec {
                    auto_term: true,
                    set: vec![(os("TERM_PROGRAM"), os("tililix"))],
                    unset: vec![os("TMUX")],
                    unset_prefixes: vec![os("GHOSTTY_")],
                },
                size: Size {
                    cols: 80,
                    rows: 24,
                    x_pixels: 800,
                    y_pixels: 600,
                },
            }),
            Message::Spawn(SpawnRequest {
                launch: LaunchSpec {
                    kind: LaunchKind::Command {
                        argv: vec![os("ls"), os("-l")],
                    },
                    cwds: vec![],
                    strict: true,
                },
                env: EnvSpec::default(),
                size: Size {
                    cols: 1,
                    rows: 1,
                    x_pixels: 0,
                    y_pixels: 0,
                },
            }),
            Message::Spawn(SpawnRequest {
                launch: LaunchSpec {
                    kind: LaunchKind::Shell { shell: None },
                    cwds: vec![os("/")],
                    strict: false,
                },
                env: EnvSpec::default(),
                size: Size {
                    cols: 80,
                    rows: 24,
                    x_pixels: 0,
                    y_pixels: 0,
                },
            }),
            Message::Query { pane: 7 },
            Message::CheckDir {
                path: OsString::from_vec(vec![b'/', 0xff, 0xfe]),
            },
            Message::Resolve {
                program: os("sh"),
                cwd: os("/"),
            },
            Message::PreferredShell,
            Message::Close { pane: 7 },
            Message::Signal { pane: 7, signo: 15 },
            Message::HelloOk { version: 1 },
            Message::SpawnOk(SpawnReply {
                pane: 9,
                title: Some("btop".into()),
                term: Some("xterm-256color".into()),
            }),
            Message::SpawnOk(SpawnReply {
                pane: 9,
                title: None,
                term: None,
            }),
            Message::QueryOk(QueryReply {
                cwd: Some(os("/tmp")),
                foreground: Some(ForegroundInfo {
                    pgid: 321,
                    name: Some("sleep".into()),
                }),
                child_name: Some("bash".into()),
            }),
            Message::QueryOk(QueryReply {
                cwd: None,
                foreground: None,
                child_name: None,
            }),
            Message::Resolved {
                path: Some(os("/bin/sh")),
            },
            Message::Resolved { path: None },
            Message::Shell {
                path: os("/bin/zsh"),
            },
            Message::Ack,
            Message::Error {
                code: ErrorCode::UnknownPane,
                message: "no pane 3".into(),
            },
            Message::Exited {
                pane: 7,
                status: 256,
            },
        ]
    }

    #[test]
    fn every_message_round_trips_with_its_id() {
        for (n, message) in samples().into_iter().enumerate() {
            let id = n as u32 + 1;
            let bytes = encode(id, &message);
            assert_eq!(peek_id(&bytes), Some(id));
            let (got_id, got) = decode(&bytes).expect("decodes");
            assert_eq!((got_id, got), (id, message));
        }
    }

    #[test]
    fn a_truncated_payload_never_decodes() {
        for message in samples() {
            let bytes = encode(1, &message);
            for cut in 0..bytes.len() {
                assert!(decode(&bytes[..cut]).is_err(), "{message:?} cut at {cut}");
            }
        }
    }

    #[test]
    fn trailing_bytes_are_refused() {
        let mut bytes = encode(1, &Message::Ack);
        bytes.push(0);
        assert!(matches!(decode(&bytes), Err(WireError::Trailing)));
    }

    #[test]
    fn an_unknown_kind_and_an_unknown_error_code_are_refused() {
        let mut bytes = encode(1, &Message::Ack);
        bytes[0] = 250;
        assert!(matches!(decode(&bytes), Err(WireError::UnknownKind(250))));
        let mut bytes = encode(
            1,
            &Message::Error {
                code: ErrorCode::Malformed,
                message: String::new(),
            },
        );
        bytes[5] = 200;
        assert!(matches!(decode(&bytes), Err(WireError::UnknownCode(200))));
    }

    #[test]
    fn text_fields_must_be_utf8_but_paths_may_be_any_bytes() {
        let mut bytes = encode(
            1,
            &Message::Error {
                code: ErrorCode::Spawn,
                message: "ab".into(),
            },
        );
        let last = bytes.len() - 1;
        bytes[last] = 0xff;
        assert!(matches!(decode(&bytes), Err(WireError::NotUtf8)));
        let path = Message::CheckDir {
            path: OsString::from_vec(vec![b'/', 0xff]),
        };
        assert!(decode(&encode(1, &path)).is_ok());
    }

    #[test]
    fn an_over_long_error_message_is_cut_so_it_still_decodes() {
        for message in ["a".repeat(5000), "é".repeat(3000)] {
            let bytes = encode(
                1,
                &Message::Error {
                    code: ErrorCode::Spawn,
                    message,
                },
            );
            let (_, Message::Error { message, .. }) = decode(&bytes).expect("decodes") else {
                panic!("not an error")
            };
            assert!(message.len() <= MAX_TEXT_LEN, "{}", message.len());
            assert!(message.ends_with('…'));
        }
    }

    #[test]
    fn over_long_values_and_counts_are_refused() {
        let long_path = Message::CheckDir {
            path: OsString::from_vec(vec![b'a'; MAX_PATH_LEN + 1]),
        };
        assert!(matches!(
            decode(&encode(1, &long_path)),
            Err(WireError::TooLong)
        ));
        let ok_path = Message::CheckDir {
            path: OsString::from_vec(vec![b'a'; MAX_PATH_LEN]),
        };
        assert!(decode(&encode(1, &ok_path)).is_ok());

        let many = Message::Spawn(SpawnRequest {
            launch: LaunchSpec {
                kind: LaunchKind::Command {
                    argv: vec![os("x"); MAX_ITEMS + 1],
                },
                cwds: vec![os("/")],
                strict: true,
            },
            env: EnvSpec::default(),
            size: Size {
                cols: 1,
                rows: 1,
                x_pixels: 0,
                y_pixels: 0,
            },
        });
        assert!(matches!(
            decode(&encode(1, &many)),
            Err(WireError::TooManyItems)
        ));

        let long_value = Message::Spawn(SpawnRequest {
            launch: LaunchSpec {
                kind: LaunchKind::Shell { shell: None },
                cwds: vec![os("/")],
                strict: false,
            },
            env: EnvSpec {
                set: vec![(os("A"), OsString::from_vec(vec![b'v'; MAX_VALUE_LEN + 1]))],
                ..EnvSpec::default()
            },
            size: Size {
                cols: 1,
                rows: 1,
                x_pixels: 0,
                y_pixels: 0,
            },
        });
        assert!(matches!(
            decode(&encode(1, &long_value)),
            Err(WireError::TooLong)
        ));
    }

    #[test]
    fn a_length_field_larger_than_the_payload_cannot_overallocate() {
        let mut bytes = encode(1, &Message::CheckDir { path: os("/x") });
        bytes[5..9].copy_from_slice(&(MAX_PATH_LEN as u32).to_le_bytes());
        assert!(matches!(decode(&bytes), Err(WireError::Truncated)));
    }

    #[test]
    fn a_bool_other_than_zero_or_one_is_refused() {
        let mut bytes = encode(1, &Message::Resolved { path: None });
        bytes[5] = 2;
        assert!(matches!(decode(&bytes), Err(WireError::BadBool)));
    }

    #[test]
    fn the_master_must_be_exactly_one_pty_master() {
        let none: Vec<OwnedFd> = vec![];
        assert!(matches!(take_master(none), Err(WireError::FdCount(0))));
        let (r1, w1) = std::io::pipe().expect("pipe");
        let (r2, _w2) = std::io::pipe().expect("pipe");
        assert!(matches!(
            take_master(vec![OwnedFd::from(r1), OwnedFd::from(r2)]),
            Err(WireError::FdCount(2))
        ));
        assert!(matches!(
            take_master(vec![OwnedFd::from(w1)]),
            Err(WireError::NotAPty)
        ));
        let process = crate::spawn_pty(
            &crate::Launch::command(
                &["/bin/sh".into(), "-c".into(), "exec sleep 5".into()],
                std::path::Path::new("/"),
            )
            .expect("sleep"),
            &[],
            80,
            24,
            0,
            0,
        )
        .expect("spawn");
        let dup = process.master().try_clone().expect("dup the master");
        assert!(take_master(vec![dup]).is_ok());
    }
}
