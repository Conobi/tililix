//! Safe wrappers over libghostty-vt's paste sanitization API.

use crate::ffi;
use std::os::raw::c_char;

/// Check if paste data is safe (no newlines, no embedded end marker).
pub fn is_safe(text: &str) -> bool {
    unsafe { ffi::ghostty_paste_is_safe(text.as_ptr() as *const c_char, text.len()) }
}

/// Check if paste data contains the bracketed paste end marker (`ESC[201~`).
pub fn has_end_marker(text: &str) -> bool {
    text.as_bytes()
        .windows(6)
        .any(|w| w == b"\x1b[201~")
}

/// Check if paste data contains a privilege escalation command and a newline.
///
/// Returns true when both conditions are met — matching Tilix's approach
/// where a bare `sudo` without a newline is harmless (no auto-execute).
pub fn is_privileged_paste(text: &str) -> bool {
    const COMMANDS: &[&str] = &["sudo", "doas", "pkexec"];
    text.contains('\n') && COMMANDS.iter().any(|cmd| text.contains(cmd))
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
    let data_len = data.len();

    // First pass: query required output size.
    let mut required: usize = 0;
    let result = unsafe {
        ffi::ghostty_paste_encode(
            data.as_mut_ptr() as *mut c_char,
            data_len,
            bracketed,
            std::ptr::null_mut(),
            0,
            &mut required,
        )
    };

    if result == ffi::GHOSTTY_SUCCESS {
        // Data fit in zero bytes — shouldn't happen with non-empty input,
        // but handle gracefully.
        return Vec::new();
    }

    // result should be GHOSTTY_OUT_OF_SPACE with `required` set.
    // Re-copy data (first pass mutated it) and encode into sized buffer.
    let mut data: Vec<u8> = text.as_bytes().to_vec();
    let mut buf: Vec<u8> = vec![0u8; required];
    let mut written: usize = 0;

    let result = unsafe {
        ffi::ghostty_paste_encode(
            data.as_mut_ptr() as *mut c_char,
            data_len,
            bracketed,
            buf.as_mut_ptr() as *mut c_char,
            buf.len(),
            &mut written,
        )
    };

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

    #[test]
    fn privileged_paste_sudo_with_newline() {
        assert!(is_privileged_paste("sudo apt update\n"));
        assert!(is_privileged_paste("echo hi\nsudo rm -rf /\n"));
    }

    #[test]
    fn privileged_paste_doas_pkexec() {
        assert!(is_privileged_paste("doas pacman -S foo\n"));
        assert!(is_privileged_paste("pkexec visudo\n"));
    }

    #[test]
    fn privileged_paste_no_newline_is_safe() {
        assert!(!is_privileged_paste("sudo apt update"));
        assert!(!is_privileged_paste("doas ls"));
    }

    #[test]
    fn privileged_paste_no_command_is_safe() {
        assert!(!is_privileged_paste("echo hello\nworld\n"));
        assert!(!is_privileged_paste("ls -la\n"));
    }
}
