//! Safe wrappers over libghostty-vt's paste sanitization API.

use crate::ffi;

/// Check if paste data is safe (no newlines, no embedded end marker).
pub fn is_safe(text: &str) -> bool {
    ffi::paste_is_safe(text.as_bytes())
}

/// Check if paste data contains the bracketed paste end marker (`ESC[201~`).
pub fn has_end_marker(text: &str) -> bool {
    text.as_bytes().windows(6).any(|w| w == b"\x1b[201~")
}

/// Encode paste data for PTY output, sanitizing dangerous control bytes.
///
/// Copies the input into a mutable buffer (the C API modifies data in place),
/// then encodes with bracketed paste wrapping if `bracketed` is true, or
/// `\n` → `\r` replacement if false.
pub fn encode(text: &str, bracketed: bool) -> Vec<u8> {
    if text.is_empty() {
        if bracketed {
            return b"\x1b[200~\x1b[201~".to_vec();
        }
        return Vec::new();
    }

    let mut data: Vec<u8> = text.as_bytes().to_vec();

    // First pass: query required output size.
    let (result, required) = ffi::paste_encode(&mut data, bracketed, &mut []);

    if result == ffi::GHOSTTY_SUCCESS {
        // Data fit in zero bytes — shouldn't happen with non-empty input,
        // but handle gracefully.
        return Vec::new();
    }

    // result should be GHOSTTY_OUT_OF_SPACE with `required` set.
    // Re-copy data (first pass mutated it) and encode into sized buffer.
    let mut data: Vec<u8> = text.as_bytes().to_vec();
    let mut buf: Vec<u8> = vec![0u8; required];
    let (result, written) = ffi::paste_encode(&mut data, bracketed, &mut buf);

    if result == ffi::GHOSTTY_SUCCESS {
        buf.truncate(written);
        buf
    } else {
        log::warn!("ghostty_paste_encode failed with code {result}");
        // Fallback: return sanitized data without bracketing.
        data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_text_is_safe() {
        assert!(is_safe("hello world"));
        assert!(is_safe("single line no newlines"));
        assert!(is_safe(""));
    }

    #[test]
    fn newline_is_unsafe() {
        assert!(!is_safe("line1\nline2"));
        assert!(!is_safe("\n"));
    }

    #[test]
    fn embedded_end_marker_is_unsafe() {
        assert!(!is_safe("hello\x1b[201~world"));
    }

    /// libghostty-vt 1.0 counts `\r` (what Enter sends) as a newline, so a
    /// paste holding one asks for confirmation. An accepted change from the
    /// old pin, where only `\n` did.
    #[test]
    fn a_carriage_return_is_unsafe() {
        for text in ["a\rb", "a\r\nb", "a\r", "\r"] {
            assert!(!is_safe(text), "{text:?}");
        }
    }

    /// Hostile payloads through the whole path: the confirmation question
    /// (`is_safe`), then the bytes written bracketed and unbracketed. The
    /// bytes are the old pin's; only the `\r` rows ask a new question.
    #[test]
    fn hostile_payloads_have_pinned_outcomes() {
        const END: &[u8] = b"\x1b[201~";
        // (text, is_safe, bracketed, unbracketed)
        let cases: [(&str, bool, &[u8], &[u8]); 7] = [
            ("a\rb", false, b"\x1b[200~a\rb\x1b[201~", b"a\rb"),
            ("a\r\nb", false, b"\x1b[200~a\r\nb\x1b[201~", b"a\r\rb"),
            (
                "a\x1b[201~b",
                false,
                b"\x1b[200~a [201~b\x1b[201~",
                b"a [201~b",
            ),
            ("a\0b", true, b"\x1b[200~a b\x1b[201~", b"a b"),
            ("a\r", false, b"\x1b[200~a\r\x1b[201~", b"a\r"),
            ("\r", false, b"\x1b[200~\r\x1b[201~", b"\r"),
            ("", true, b"\x1b[200~\x1b[201~", b""),
        ];
        for (text, safe, bracketed, plain) in cases {
            assert_eq!(is_safe(text), safe, "is_safe({text:?})");
            let wrapped = encode(text, true);
            assert_eq!(wrapped, bracketed, "bracketed {text:?}");
            assert_eq!(encode(text, false), plain, "unbracketed {text:?}");
            // Whatever the payload, only the frame's own marker ends the paste.
            let ends = wrapped.windows(END.len()).filter(|w| *w == END).count();
            assert_eq!(ends, 1, "{text:?} must not end the paste early");
        }
    }

    #[test]
    fn has_end_marker_positive() {
        assert!(has_end_marker("hello\x1b[201~world"));
        assert!(has_end_marker("\x1b[201~"));
    }

    #[test]
    fn has_end_marker_negative() {
        assert!(!has_end_marker("hello world"));
        assert!(!has_end_marker("line1\nline2"));
        assert!(!has_end_marker(""));
    }

    #[test]
    fn encode_bracketed_wraps() {
        let result = encode("hello", true);
        assert!(result.starts_with(b"\x1b[200~"));
        assert!(result.ends_with(b"\x1b[201~"));
        // "hello" has no dangerous bytes, so inner text is preserved.
        let inner = &result[6..result.len() - 6];
        assert_eq!(inner, b"hello");
    }

    #[test]
    fn encode_bracketed_strips_esc() {
        let result = encode("hel\x1blo", true);
        assert!(result.starts_with(b"\x1b[200~"));
        // ESC byte (0x1b) should be replaced with space.
        let inner = &result[6..result.len() - 6];
        assert_eq!(inner, b"hel lo");
    }

    #[test]
    fn encode_bracketed_strips_nul() {
        let result = encode("a\x00b", true);
        let inner = &result[6..result.len() - 6];
        assert_eq!(inner, b"a b");
    }

    #[test]
    fn encode_non_bracketed_replaces_newline() {
        let result = encode("line1\nline2", false);
        assert!(!result.starts_with(b"\x1b[200~"));
        assert_eq!(result, b"line1\rline2");
    }

    #[test]
    fn encode_empty_bracketed() {
        let result = encode("", true);
        assert_eq!(result, b"\x1b[200~\x1b[201~");
    }

    #[test]
    fn encode_empty_non_bracketed() {
        let result = encode("", false);
        assert!(result.is_empty());
    }
}
