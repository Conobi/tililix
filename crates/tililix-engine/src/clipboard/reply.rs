//! The typed OSC 5522 status reply: integers, enums and a validated id, never request bytes.

use super::id::ClipboardId;
use crate::parser::Terminator;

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

/// A typed OSC 5522 status reply, formatted only by the effects writer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Osc5522Reply {
    /// The status.
    pub kind: Osc5522Kind,
    /// Validated id of the transaction, if the request had one.
    pub id: Option<ClipboardId>,
    /// `:loc=primary` is appended.
    pub loc_primary: bool,
    /// The request's terminator kind.
    pub terminator: Terminator,
}
