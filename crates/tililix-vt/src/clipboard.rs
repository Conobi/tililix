//! Clipboard requests from programs (OSC 52, OSC 1337 Copy, OSC 5522) as
//! libghostty reports them: the event payloads, the switches the embedder
//! flips, and the answer a read gets.
//!
//! libghostty wants a read answered before its callback returns, but asking
//! the user takes longer. So the read callback answers nothing; libghostty
//! then writes an empty OSC 52 answer, which the write-pty callback drops
//! and replaces with a [`ClipboardRead`] event. The embedder answers that
//! event later with [`ClipboardRead::answer`].

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use crate::ffi;

/// Reads queued and not yet answered, per terminal. A read past it is left
/// to libghostty's empty answer, in order with the other replies.
pub const MAX_PENDING_READS: usize = 8;

/// Decoded bytes one OSC 5522 write may carry; libghostty's default is the
/// protocol's 64 MiB minimum. OSC 52 writes are bounded by libghostty's
/// sequence limit (8 MiB of base64) instead.
pub const WRITE_MAX_BYTES: usize = 8 * 1024 * 1024;

/// The standard base64 alphabet (RFC 4648, section 4).
const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// MIME names libghostty treats as text (`isTextMime` in
/// `src/terminal/clipboard.zig`), compared exactly.
const TEXT_MIMES: [&[u8]; 5] = [
    b"text/plain",
    b"text/plain;charset=utf-8",
    b"UTF8_STRING",
    b"TEXT",
    b"STRING",
];

/// The trampoline maps it to `GHOSTTY_CLIPBOARD_WRITE_RESULT_*`, which OSC
/// 5522 reports as DONE, EPERM or EINVAL (OSC 52 and 1337 discard it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteResult {
    Success,
    Denied,
    InvalidData,
}

/// The clipboard a request names. Reads keep it whole because their answer
/// echoes its letter; writes only need its [`ClipboardTarget`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardLocation {
    Standard,
    Selection,
    Primary,
}

impl ClipboardLocation {
    /// libghostty's `GhosttyClipboardLocation`. Unknown values read as the
    /// clipboard, as libghostty does for other OSC 52 kinds.
    pub(crate) fn from_ghostty(raw: i32) -> Self {
        match raw {
            ffi::GHOSTTY_CLIPBOARD_LOCATION_SELECTION => Self::Selection,
            ffi::GHOSTTY_CLIPBOARD_LOCATION_PRIMARY => Self::Primary,
            _ => Self::Standard,
        }
    }

    /// The OSC 52 letter: `c`, `s` or `p`.
    pub fn letter(self) -> u8 {
        match self {
            Self::Standard => b'c',
            Self::Selection => b's',
            Self::Primary => b'p',
        }
    }

    /// The desktop clipboard behind it: X11's "selection" is the primary
    /// selection, so `s` and `p` both name it.
    pub fn target(self) -> ClipboardTarget {
        match self {
            Self::Standard => ClipboardTarget::Clipboard,
            Self::Selection | Self::Primary => ClipboardTarget::Primary,
        }
    }
}

/// Where a write lands. Writes need only this; reads keep the whole
/// [`ClipboardLocation`] for their answer's letter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardTarget {
    /// The regular clipboard (Ctrl+Shift+C / Ctrl+Shift+V).
    Clipboard,
    /// The primary selection (middle click).
    Primary,
}

/// How a read request ended; its answer must end the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OscTerminator {
    /// `BEL` (0x07).
    Bel,
    /// `ESC \`.
    St,
}

impl OscTerminator {
    /// Appended to an answer, so it ends the way its request did.
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Bel => b"\x07",
            Self::St => b"\x1b\\",
        }
    }
}

/// A program set (`text: Some`) or cleared (`None`) a clipboard. The text
/// is untrusted; libghostty was already told SUCCESS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardWrite {
    pub target: ClipboardTarget,
    pub text: Option<String>,
}

/// A program waits for a clipboard's contents (OSC 52 `?`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipboardRead {
    pub location: ClipboardLocation,
    pub terminator: OscTerminator,
}

impl ClipboardRead {
    /// The OSC 52 answer carrying `text` (`""` is the empty answer).
    ///
    /// Send it as input, not as a reply: the 64 KiB reply cap would drop a
    /// large one whole. Then call [`ClipboardShared::read_answered`].
    pub fn answer(&self, text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + text.len().div_ceil(3) * 4);
        out.extend_from_slice(b"\x1b]52;");
        out.push(self.location.letter());
        out.push(b';');
        push_base64(text.as_bytes(), &mut out);
        out.extend_from_slice(self.terminator.bytes());
        out
    }
}

/// A terminal's clipboard switches and pending-read count, shared by its
/// callbacks on the feeding thread and the embedder's main thread (fetch
/// once with [`crate::Terminal::clipboard_shared`]).
///
/// Both directions start denied: an embedder opts in.
#[derive(Debug)]
pub struct ClipboardShared {
    writes_denied: AtomicBool,
    reads_denied: AtomicBool,
    pending_reads: AtomicUsize,
}

impl Default for ClipboardShared {
    /// Both directions denied, nothing pending.
    fn default() -> Self {
        Self {
            writes_denied: AtomicBool::new(true),
            reads_denied: AtomicBool::new(true),
            pending_reads: AtomicUsize::new(0),
        }
    }
}

impl ClipboardShared {
    /// Denied writes are told DENIED (OSC 5522: EPERM) and raise no event,
    /// and DA1 stops advertising clipboard support (feature 52).
    pub fn set_writes_denied(&self, denied: bool) {
        self.writes_denied.store(denied, Ordering::Relaxed);
    }

    /// Read by the write and DA1 callbacks at each request.
    pub fn writes_denied(&self) -> bool {
        self.writes_denied.load(Ordering::Relaxed)
    }

    /// Denied reads raise no event and get libghostty's empty answer, in
    /// order with the other replies.
    pub fn set_reads_denied(&self, denied: bool) {
        self.reads_denied.store(denied, Ordering::Relaxed);
    }

    /// Read by the read callback at each request.
    pub fn reads_denied(&self) -> bool {
        self.reads_denied.load(Ordering::Relaxed)
    }

    /// Reads queued as events and not yet answered.
    pub fn pending_reads(&self) -> usize {
        self.pending_reads.load(Ordering::Acquire)
    }

    /// One queued read was answered; the count never goes below zero.
    pub fn read_answered(&self) {
        // A plain compare-exchange loop: `fetch_update` is deprecated on newer toolchains and
        // its replacement is not available at the minimum supported Rust version.
        let mut current = self.pending_reads.load(Ordering::Acquire);
        while let Some(lower) = current.checked_sub(1) {
            match self.pending_reads.compare_exchange_weak(
                current,
                lower,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(seen) => current = seen,
            }
        }
    }

    /// A read was queued as an event; [`Self::read_answered`] lowers it again.
    pub(crate) fn note_read_queued(&self) {
        self.pending_reads.fetch_add(1, Ordering::AcqRel);
    }
}

impl crate::Terminal {
    /// The clipboard switches, shared with the main thread (fetch once,
    /// keep the `Arc`).
    pub fn clipboard_shared(&self) -> Arc<ClipboardShared> {
        Arc::clone(&self.callback_state.clipboard)
    }
}

/// The write a callback's `(mime, data)` entries make: zero entries clear;
/// otherwise the first entry with a text MIME name, whose data must be
/// UTF-8. `None` (INVALID_DATA) when there is no such entry or its data is
/// not UTF-8.
pub(crate) fn write_from_entries(
    location: ClipboardLocation,
    entries: &[(&[u8], &[u8])],
) -> Option<ClipboardWrite> {
    let target = location.target();
    if entries.is_empty() {
        return Some(ClipboardWrite { target, text: None });
    }
    let (_, data) = entries.iter().find(|(mime, _)| TEXT_MIMES.contains(mime))?;
    let text = std::str::from_utf8(data).ok()?.to_owned();
    Some(ClipboardWrite {
        target,
        text: Some(text),
    })
}

/// The terminator of libghostty's empty answer to the read of `location`
/// (`ESC ] 52 ; <its letter> ;` then `BEL` or `ESC \`, nothing else), or
/// `None` for any other bytes.
pub(crate) fn empty_read_answer(
    bytes: &[u8],
    location: ClipboardLocation,
) -> Option<OscTerminator> {
    let rest = bytes.strip_prefix(b"\x1b]52;")?;
    match rest.strip_prefix(&[location.letter(), b';'])? {
        b"\x07" => Some(OscTerminator::Bel),
        b"\x1b\\" => Some(OscTerminator::St),
        _ => None,
    }
}

/// Appends `data` as padded standard base64 (RFC 4648, section 4).
fn push_base64(data: &[u8], out: &mut Vec<u8>) {
    out.reserve(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let mut bytes = [0u8; 3];
        bytes[..chunk.len()].copy_from_slice(chunk);
        let n = (u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]);
        let sextet = |shift: u32| BASE64_ALPHABET[((n >> shift) & 0x3f) as usize];
        out.push(sextet(18));
        out.push(sextet(12));
        out.push(if chunk.len() > 1 { sextet(6) } else { b'=' });
        out.push(if chunk.len() > 2 { sextet(0) } else { b'=' });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(location: ClipboardLocation, terminator: OscTerminator) -> ClipboardRead {
        ClipboardRead {
            location,
            terminator,
        }
    }

    #[test]
    fn base64_matches_the_rfc_4648_vectors() {
        for (data, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            let mut out = Vec::new();
            push_base64(data.as_bytes(), &mut out);
            assert_eq!(out, encoded.as_bytes(), "{data:?}");
        }
    }

    #[test]
    fn an_answer_echoes_the_requests_letter_and_terminator() {
        assert_eq!(
            read(ClipboardLocation::Standard, OscTerminator::Bel).answer("hello"),
            b"\x1b]52;c;aGVsbG8=\x07"
        );
        assert_eq!(
            read(ClipboardLocation::Selection, OscTerminator::St).answer("café"),
            b"\x1b]52;s;Y2Fmw6k=\x1b\\"
        );
        assert_eq!(
            read(ClipboardLocation::Primary, OscTerminator::Bel).answer(""),
            b"\x1b]52;p;\x07",
            "the empty answer"
        );
    }

    #[test]
    fn selection_and_primary_both_target_the_primary_selection() {
        assert_eq!(
            ClipboardLocation::Standard.target(),
            ClipboardTarget::Clipboard
        );
        assert_eq!(
            ClipboardLocation::Selection.target(),
            ClipboardTarget::Primary
        );
        assert_eq!(
            ClipboardLocation::Primary.target(),
            ClipboardTarget::Primary
        );
    }

    #[test]
    fn clipboard_access_starts_denied_and_the_counter_never_underflows() {
        let shared = ClipboardShared::default();
        assert!(shared.writes_denied() && shared.reads_denied());
        shared.set_writes_denied(false);
        assert!(!shared.writes_denied() && shared.reads_denied());
        shared.set_reads_denied(false);
        assert!(!shared.reads_denied());
        assert_eq!(shared.pending_reads(), 0);
        shared.read_answered();
        assert_eq!(shared.pending_reads(), 0, "no underflow");
    }

    #[test]
    fn the_switches_are_shared_not_copied() {
        let term = crate::Terminal::new(24, 80, 0).expect("terminal creation");
        let shared = term.clipboard_shared();
        shared.set_reads_denied(false);
        assert!(Arc::ptr_eq(&shared, &term.clipboard_shared()));
        assert!(!term.clipboard_shared().reads_denied());
    }

    #[test]
    fn unknown_locations_read_as_the_clipboard() {
        assert_eq!(
            ClipboardLocation::from_ghostty(0),
            ClipboardLocation::Standard
        );
        assert_eq!(
            ClipboardLocation::from_ghostty(1),
            ClipboardLocation::Selection
        );
        assert_eq!(
            ClipboardLocation::from_ghostty(2),
            ClipboardLocation::Primary
        );
        assert_eq!(
            ClipboardLocation::from_ghostty(7),
            ClipboardLocation::Standard
        );
    }

    #[test]
    fn a_write_takes_the_first_text_entry() {
        let entries: [(&[u8], &[u8]); 3] = [
            (b"text/html", b"<b>x</b>"),
            (b"UTF8_STRING", b"first"),
            (b"text/plain", b"second"),
        ];
        assert_eq!(
            write_from_entries(ClipboardLocation::Selection, &entries),
            Some(ClipboardWrite {
                target: ClipboardTarget::Primary,
                text: Some("first".into())
            })
        );
        assert_eq!(
            write_from_entries(ClipboardLocation::Standard, &[]),
            Some(ClipboardWrite {
                target: ClipboardTarget::Clipboard,
                text: None
            }),
            "zero entries clear"
        );
        assert_eq!(
            write_from_entries(ClipboardLocation::Standard, &[(b"text/plain", b"")]),
            Some(ClipboardWrite {
                target: ClipboardTarget::Clipboard,
                text: Some(String::new())
            }),
            "an empty text entry is text, not a clear"
        );
    }

    #[test]
    fn a_write_without_utf8_text_is_invalid_data() {
        assert_eq!(
            write_from_entries(ClipboardLocation::Standard, &[(b"image/png", b"\x89PNG")]),
            None
        );
        assert_eq!(
            write_from_entries(ClipboardLocation::Standard, &[(b"text/plain", b"\xff\xfe")]),
            None
        );
        assert_eq!(
            write_from_entries(ClipboardLocation::Standard, &[(b"Text/Plain", b"x")]),
            None,
            "MIME names match exactly, as in libghostty"
        );
    }

    #[test]
    fn osc5522_writes_are_capped_at_8_mib() {
        let term = crate::Terminal::new(24, 80, 0).expect("terminal creation");
        assert_eq!(
            crate::ffi::terminal_clipboard_write_max_bytes(term.raw_handle()),
            WRITE_MAX_BYTES
        );
    }

    #[test]
    fn only_libghosttys_exact_empty_answer_for_the_noted_location_matches() {
        use ClipboardLocation::{Primary, Selection, Standard};
        let bel = Some(OscTerminator::Bel);
        assert_eq!(empty_read_answer(b"\x1b]52;c;\x07", Standard), bel);
        assert_eq!(
            empty_read_answer(b"\x1b]52;s;\x1b\\", Selection),
            Some(OscTerminator::St)
        );
        assert_eq!(empty_read_answer(b"\x1b]52;p;\x07", Primary), bel);
        assert_eq!(
            empty_read_answer(b"\x1b]52;c;\x07", Selection),
            None,
            "another letter"
        );
        assert_eq!(
            empty_read_answer(b"\x1b]52;p;\x07", Standard),
            None,
            "another letter"
        );
        for other in [
            &b"\x1b]52;c;aGk=\x07"[..],
            b"\x1b]52;0;\x07",
            b"\x1b]52;c;",
            b"\x1b]52;c;\x07\x07",
            b"\x1b]52;c\x07",
            b"\x1b]5522;type=read:status=EPERM\x1b\\",
            b"\x1b[?62;22c",
            b"",
        ] {
            assert_eq!(empty_read_answer(other, Standard), None, "{other:?}");
        }
    }
}
