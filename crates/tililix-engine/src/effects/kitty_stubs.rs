//! Kitty and clipboard types now defined in `clipboard/` and `graphics/`, re-exported here so every
//! `effects::` path keeps working.

pub use crate::clipboard::{
    ClipboardId, ClipboardLocation, ClipboardWrite, Osc5522Kind, Osc5522Reply, Status5522,
};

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

pub use crate::graphics::budget::{Lease, PixelBuf};
pub use crate::graphics::decode::{DecodeAnswer, DecodeError, DecodeJob, DecodeKind};
pub use crate::graphics::request::{FileAnswer, FileMedium, MediumRead};
