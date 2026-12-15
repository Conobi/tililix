//! Provisional Kitty and clipboard types. The writer uses only: `ClipboardLocation::letter`, the
//! `KittyResponse` fields, `KittyMessage::text`, the `Osc5522Reply` fields and `Status5522::name`.
//! The Kitty plans replace this file's definitions by `pub use` and keep those members.

use std::num::NonZeroU32;

use super::types::Terminator;
use crate::sync::atomic::AtomicBool;
use crate::sync::Arc;

/// Which clipboard an OSC 52 sequence addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardLocation {
    /// `c`.
    Standard,
    /// `s`.
    Selection,
    /// `p`.
    Primary,
}

impl ClipboardLocation {
    /// The OSC 52 selection letter.
    pub const fn letter(self) -> u8 {
        match self {
            ClipboardLocation::Standard => b'c',
            ClipboardLocation::Selection => b's',
            ClipboardLocation::Primary => b'p',
        }
    }
}

/// A clipboard write; `None` text clears. Untrusted text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardWrite {
    /// Target clipboard.
    pub location: ClipboardLocation,
    /// New contents, or `None` to clear.
    pub text: Option<String>,
}

/// Clipboard bytes the host hands back after the user approved a read.
#[derive(Debug)]
pub struct ClipboardContents(Vec<u8>);

impl ClipboardContents {
    /// Takes ownership of the approved bytes.
    pub fn new(bytes: Vec<u8>) -> ClipboardContents {
        ClipboardContents(bytes)
    }

    /// Length in raw bytes.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no bytes.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The raw bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// A sanitised OSC 5522 transaction id: 1 to 64 bytes of `[A-Za-z0-9._-]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardId(String);

impl ClipboardId {
    /// `None` when the text is empty, longer than 64 bytes or has another character.
    pub fn new(text: &str) -> Option<ClipboardId> {
        let ok = !text.is_empty()
            && text.len() <= 64
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        ok.then(|| ClipboardId(text.to_owned()))
    }

    /// The id text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// OSC 5522 `status=` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status5522 {
    /// `EPERM`.
    Eperm,
    /// `EINVAL`.
    Einval,
    /// `EFBIG`.
    Efbig,
    /// `EBUSY`.
    Ebusy,
}

impl Status5522 {
    /// The wire name.
    pub const fn name(self) -> &'static str {
        match self {
            Status5522::Eperm => "EPERM",
            Status5522::Einval => "EINVAL",
            Status5522::Efbig => "EFBIG",
            Status5522::Ebusy => "EBUSY",
        }
    }
}

/// What an OSC 5522 reply says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Osc5522Kind {
    /// `type=write:status=DONE`.
    WriteDone,
    /// `type=write:status=<status>`.
    WriteStatus(Status5522),
    /// `type=read:status=EPERM`: the engine never answers 5522 reads with contents.
    ReadEperm,
}

/// A typed OSC 5522 status reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Osc5522Reply {
    /// The status.
    pub kind: Osc5522Kind,
    /// Sanitised id of the transaction, if the request had one.
    pub id: Option<ClipboardId>,
    /// `:loc=primary` is appended.
    pub loc_primary: bool,
    /// The request's terminator kind.
    pub terminator: Terminator,
}

/// A closed set of Kitty graphics response messages (stub subset).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KittyMessage {
    /// `OK`.
    Ok,
    /// Image not found.
    NoEnt,
    /// Invalid data.
    Inval,
    /// File could not be read.
    BadFile,
    /// Out of space.
    NoSpace,
    /// Too big.
    TooBig,
    /// Read cancelled.
    Cancelled,
    /// No data.
    NoData,
}

impl KittyMessage {
    /// The message text, at most 64 bytes.
    pub const fn text(self) -> &'static str {
        match self {
            KittyMessage::Ok => "OK",
            KittyMessage::NoEnt => "ENOENT: image not found",
            KittyMessage::Inval => "EINVAL: invalid data",
            KittyMessage::BadFile => "EBADF:file could not be read",
            KittyMessage::NoSpace => "ENOSPC: out of space",
            KittyMessage::TooBig => "EFBIG: too big",
            KittyMessage::Cancelled => "ECANCELED:read cancelled, retry",
            KittyMessage::NoData => "ENODATA: no data",
        }
    }
}

/// A typed Kitty graphics response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KittyResponse {
    /// `i=`.
    pub id: Option<NonZeroU32>,
    /// `I=`.
    pub number: Option<NonZeroU32>,
    /// `p=`.
    pub placement: Option<NonZeroU32>,
    /// `r=`.
    pub frame: Option<NonZeroU32>,
    /// The closed message.
    pub message: KittyMessage,
}

/// A byte charge against the graphics pool (stub: a number, released by nothing).
#[derive(Debug)]
pub struct Lease(u64);

impl Lease {
    /// A lease for `bytes`.
    pub fn new(bytes: u64) -> Lease {
        Lease(bytes)
    }

    /// Charged bytes.
    pub fn bytes(&self) -> u64 {
        self.0
    }
}

/// Kitty file medium kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileMedium {
    /// `t=f`.
    File,
    /// `t=t`.
    TempFile,
}

/// A host file read: the path is at most 4096 bytes, no NUL.
#[derive(Debug)]
pub struct MediumRead {
    /// Medium kind.
    pub medium: FileMedium,
    /// Path bytes.
    pub path: Box<[u8]>,
    /// `O=`.
    pub offset: u32,
    /// `S=`; 0 reads to the end.
    pub size: u32,
    /// The host must never read more.
    pub max_bytes: u32,
    /// Charged before the request; moves with the bytes.
    pub lease: Lease,
    /// Set by cancel.
    pub cancel: Arc<AtomicBool>,
}

/// The host's answer to a file read.
#[derive(Debug)]
pub enum FileAnswer {
    /// The bytes read and the lease that travelled with the request.
    Bytes {
        /// The bytes.
        buf: Vec<u8>,
        /// Pool charge travelling with the bytes.
        lease: Lease,
    },
    /// One failure value; the host's reason is never forwarded.
    Failed,
}

/// What a decode job does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeKind {
    /// PNG to RGBA8.
    Png,
    /// zlib inflate up to `limit` bytes.
    Zlib {
        /// Largest output, in bytes.
        limit: u64,
    },
    /// Widen RGB to RGBA.
    WidenRgb {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },
}

/// A decode run on a host worker with no lock held.
#[derive(Debug)]
pub struct DecodeJob {
    /// The work.
    pub kind: DecodeKind,
    /// Input bytes, moved.
    pub input: Vec<u8>,
    /// Lease of the input.
    pub input_lease: Lease,
    /// Lease of the output.
    pub output_lease: Lease,
    /// Set by cancel.
    pub cancel: Arc<AtomicBool>,
}

/// Decoded pixels (stub: bytes only).
#[derive(Debug)]
pub struct PixelBuf(pub Vec<u8>);

/// Why a decode failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Invalid PNG.
    BadPng,
    /// Over budget.
    TooLarge,
    /// Unsupported format.
    Unsupported,
    /// Invalid zlib stream.
    Inflate,
    /// Cancelled by the engine.
    Cancelled,
    /// Internal failure.
    Internal,
}

/// The host's answer to a decode job.
#[derive(Debug)]
pub enum DecodeAnswer {
    /// RGBA8 pixels.
    Pixels {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
        /// The bytes.
        buf: PixelBuf,
    },
    /// Inflated or widened bytes with their lease.
    Bytes {
        /// The bytes.
        buf: Vec<u8>,
        /// Pool charge travelling with the bytes.
        lease: Lease,
    },
    /// Failure.
    Failed(DecodeError),
}
