//! The request vocabulary: the single definition site of `Request`, `Answer` and `Resolution`.
//! The Kitty plans append variants here in separate commits.

use super::kitty_stubs::{
    ClipboardContents, ClipboardLocation, DecodeAnswer, DecodeJob, FileAnswer, KittyResponse,
    MediumRead,
};
use super::types::Terminator;

/// Largest Kitty reply in bytes; what a suspending request's `Pending` slot reserves.
pub const KITTY_REPLY_MAX: usize = 128;

/// Largest clipboard answer in raw bytes, and the unflushed total across answers.
pub const READ_MAX_BYTES: usize = 8_388_608;

/// Engine-issued request id: monotonic, never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(pub u64);

/// Something the host must do before a reply can be written.
#[derive(Debug)]
pub enum Request {
    /// Ask the user to share the clipboard; does not suspend `feed`.
    ClipboardRead {
        /// Target clipboard.
        location: ClipboardLocation,
        /// The request's terminator kind.
        terminator: Terminator,
    },
    /// Read a Kitty medium file; suspends `feed`.
    ReadFile(MediumRead),
    /// Decode off the lock; suspends `feed`.
    Decode(DecodeJob),
}

impl Request {
    /// The payload-free description the table keeps.
    pub fn kind(&self) -> RequestKind {
        match self {
            Request::ClipboardRead {
                location,
                terminator,
            } => RequestKind::ClipboardRead {
                location: *location,
                terminator: *terminator,
            },
            Request::ReadFile(_) => RequestKind::ReadFile,
            Request::Decode(_) => RequestKind::Decode,
        }
    }

    /// Whether `feed` stops until the request is answered or cancelled.
    pub fn is_suspending(&self) -> bool {
        self.kind().is_suspending()
    }
}

/// A [`Request`] without its payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestKind {
    /// See [`Request::ClipboardRead`].
    ClipboardRead {
        /// Target clipboard.
        location: ClipboardLocation,
        /// The request's terminator kind.
        terminator: Terminator,
    },
    /// See [`Request::ReadFile`].
    ReadFile,
    /// See [`Request::Decode`].
    Decode,
}

impl RequestKind {
    /// Whether `feed` stops until it is resolved.
    pub const fn is_suspending(self) -> bool {
        !matches!(self, RequestKind::ClipboardRead { .. })
    }

    /// Whether `answer` is the host's reply to this kind of request.
    pub fn accepts(self, answer: &Answer) -> bool {
        matches!(
            (self, answer),
            (RequestKind::ClipboardRead { .. }, Answer::Clipboard(_))
                | (RequestKind::ReadFile, Answer::File(_))
                | (RequestKind::Decode, Answer::Decode(_))
        )
    }

    /// What the request's reply slot holds if nobody answers.
    pub const fn empty_answer(self) -> EmptyAnswer {
        match self {
            RequestKind::ClipboardRead {
                location,
                terminator,
            } => EmptyAnswer::ClipboardRead {
                location,
                terminator,
            },
            RequestKind::ReadFile | RequestKind::Decode => EmptyAnswer::KittyPending,
        }
    }
}

/// The host's answer to a request.
#[derive(Debug)]
pub enum Answer {
    /// Approved clipboard contents, or `None` for the empty answer.
    Clipboard(Option<ClipboardContents>),
    /// A file read result.
    File(FileAnswer),
    /// A decode result.
    Decode(DecodeAnswer),
}

/// How a `Pending` slot is resolved.
#[derive(Debug)]
pub enum Resolution {
    /// A clipboard body (exempt from the cap) or the empty answer.
    Clipboard(Option<ClipboardContents>),
    /// The slot's own empty answer.
    Empty,
    /// The typed Kitty response, or `None` for a quiet command (no bytes).
    Kitty(Option<KittyResponse>),
}

/// What a slot holds when it is resolved without an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptyAnswer {
    /// `OSC 52 ; <location> ; <terminator>`.
    ClipboardRead {
        /// Target clipboard.
        location: ClipboardLocation,
        /// The request's terminator kind.
        terminator: Terminator,
    },
    /// No bytes, but [`KITTY_REPLY_MAX`] reserved for the typed response.
    KittyPending,
}

impl EmptyAnswer {
    /// The bytes of the empty answer.
    pub fn bytes(self) -> Vec<u8> {
        match self {
            EmptyAnswer::ClipboardRead {
                location,
                terminator,
            } => {
                let mut out = b"\x1b]52;".to_vec();
                out.push(location.letter());
                out.push(b';');
                out.extend_from_slice(terminator.bytes());
                out
            }
            EmptyAnswer::KittyPending => Vec::new(),
        }
    }

    /// Bytes a `Pending` slot reserves.
    pub fn reserved_len(self) -> usize {
        match self {
            EmptyAnswer::ClipboardRead { .. } => self.bytes().len(),
            EmptyAnswer::KittyPending => KITTY_REPLY_MAX,
        }
    }
}
