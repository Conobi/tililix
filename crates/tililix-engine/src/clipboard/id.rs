//! The validated OSC 5522 transaction id.

use super::limits::ID_MAX;

/// An OSC 5522 transaction id: 1 to 256 bytes of `[A-Za-z0-9._+-]`, echoed in every reply.
///
/// An id that fails is refused whole, never truncated or rewritten: a program waiting for its
/// own id would otherwise wait for ever.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardId(String);

impl ClipboardId {
    /// `None` when the text is empty, longer than 256 bytes or has another character.
    pub fn new(text: &str) -> Option<ClipboardId> {
        let ok = !text.is_empty() && text.len() <= ID_MAX && text.bytes().all(is_id_byte);
        ok.then(|| ClipboardId(text.to_owned()))
    }

    /// As [`new`](Self::new) over raw metadata bytes.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<ClipboardId> {
        std::str::from_utf8(bytes).ok().and_then(ClipboardId::new)
    }

    /// The id text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

const fn is_id_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'+')
}
