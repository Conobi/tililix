//! Paste encoding: strip control bytes and C1 scalars, then frame or convert newlines.
//!
//! The body is produced only by [`sanitize_byte`] and the C1 replacement, and the frame
//! markers are written by one function, so an embedded end marker cannot survive: nothing
//! is searched, so nothing can be reassembled. The host runs its confirmation policy
//! ([`is_safe`] and the risk checks) before every call to [`encode`].

const START: &[u8] = b"\x1b[200~";
const END: &[u8] = b"\x1b[201~";

/// The 16 bytes xterm replaces by a space in any text insertion: NUL, ENQ, EOT, BS, ESC,
/// DEL, ETX, FS, NAK, SUB, DC1, DC3, ETB, SYN, DC2, SI.
pub const STRIPPED_BYTES: [u8; 16] = [
    0x00, 0x05, 0x04, 0x08, 0x1B, 0x7F, 0x03, 0x1C, 0x15, 0x1A, 0x11, 0x13, 0x17, 0x16, 0x12, 0x0F,
];

/// `b` itself, or a space for a byte of [`STRIPPED_BYTES`]; never ESC.
#[inline(always)]
pub const fn sanitize_byte(b: u8) -> u8 {
    match b {
        0x00 | 0x03..=0x05 | 0x08 | 0x0F | 0x11..=0x13 | 0x15..=0x17 | 0x1A..=0x1C | 0x7F => b' ',
        _ => b,
    }
}

/// True for the two UTF-8 bytes of a C1 scalar (U+0080 to U+009F): `0xC2` is only ever a lead byte.
#[inline(always)]
const fn is_c1_pair(lead: u8, next: u8) -> bool {
    lead == 0xC2 && matches!(next, 0x80..=0x9F)
}

/// Strict check for the host's confirmation policy: false when the text holds CR, LF or
/// the bracketed-paste end marker. Not called by [`encode`].
pub fn is_safe(text: &str) -> bool {
    !text.bytes().any(|b| b == b'\r' || b == b'\n') && !has_end_marker(text)
}

/// True when the text holds `ESC [ 2 0 1 ~`.
pub fn has_end_marker(text: &str) -> bool {
    text.as_bytes().windows(END.len()).any(|w| w == END)
}

/// Appends the sanitised text: one output byte per input byte, one per C1 scalar.
///
/// Runs between `0xC2` bytes go through a branch-free map the compiler vectorises; only
/// a `0xC2` needs the look-ahead for a C1 pair.
fn write_body(text: &str, lf_to_cr: bool, out: &mut Vec<u8>) {
    let map = |b: u8| {
        if lf_to_cr && b == b'\n' {
            b'\r'
        } else {
            sanitize_byte(b)
        }
    };
    let mut rest = text.as_bytes();
    while let Some(at) = rest.iter().position(|&b| b == 0xC2) {
        let (run, tail) = rest.split_at(at);
        out.extend(run.iter().map(|&b| map(b)));
        match tail {
            [lead, next, after @ ..] if is_c1_pair(*lead, *next) => {
                out.push(b' ');
                rest = after;
            }
            [lead, after @ ..] => {
                out.push(*lead);
                rest = after;
            }
            [] => break,
        }
    }
    out.extend(rest.iter().map(|&b| map(b)));
}

/// Bytes to write to the PTY for a paste of `text`.
///
/// Every byte of [`STRIPPED_BYTES`] and every C1 scalar becomes one space in both modes.
/// Bracketed: `ESC [ 200 ~`, the body (LF and CR kept), `ESC [ 201 ~`; the end marker
/// appears once, at the end, and ESC only in the two markers. Unbracketed: every LF becomes
/// CR. One allocation of exactly `text.len() + 12` bytes bracketed, `text.len()` otherwise.
pub fn encode(text: &str, bracketed: bool) -> Vec<u8> {
    let frame = if bracketed {
        START.len().saturating_add(END.len())
    } else {
        0
    };
    let mut out = Vec::with_capacity(text.len().saturating_add(frame));
    if bracketed {
        out.extend_from_slice(START);
    }
    write_body(text, !bracketed, &mut out);
    if bracketed {
        out.extend_from_slice(END);
    }
    out
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// The byte map never produces ESC and changes only the sixteen stripped bytes.
    #[kani::proof]
    fn sanitize_byte_never_emits_esc() {
        let b: u8 = kani::any();
        assert!(sanitize_byte(b) != 0x1B);
        // Not `contains`: for `u8` it lowers to a word-at-a-time `memchr` the solver cannot unroll.
        if STRIPPED_BYTES.iter().any(|&s| s == b) {
            assert!(sanitize_byte(b) == b' ');
        } else {
            assert!(sanitize_byte(b) == b);
        }
    }

    /// A scalar is C1 exactly when its first two UTF-8 bytes are a C1 pair, so the byte
    /// scan in `write_body` replaces every C1 scalar and nothing else.
    #[kani::proof]
    fn c1_scalars_are_exactly_the_c2_pairs() {
        let c: char = kani::any();
        let mut buf = [0_u8; 4];
        let bytes = c.encode_utf8(&mut buf).as_bytes();
        let pair = bytes.len() >= 2 && is_c1_pair(bytes[0], bytes[1]);
        assert!(pair == ('\u{80}'..='\u{9f}').contains(&c));
    }
}
