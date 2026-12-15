//! A clipboard write as the engine hands it to the host.

use super::location::ClipboardLocation;

/// A write the host may perform after its own policy check.
///
/// The text is valid UTF-8 and nothing else is promised: bidirectional controls, format
/// characters and C0 controls are kept byte for byte, and the host decides how to show them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardWrite {
    /// Target clipboard.
    pub location: ClipboardLocation,
    /// New contents, or `None` to clear.
    pub text: Option<String>,
}

/// MIME names libghostty treats as text (`isTextMime`), compared exactly.
const TEXT_MIMES: [&[u8]; 5] = [
    b"text/plain",
    b"text/plain;charset=utf-8",
    b"UTF8_STRING",
    b"TEXT",
    b"STRING",
];

/// Whether `mime` names text, compared exactly and case-sensitively.
pub fn is_text_mime(mime: &[u8]) -> bool {
    TEXT_MIMES.contains(&mime)
}
