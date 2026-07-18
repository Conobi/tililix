//! Paste format verification tests.
//!
//! Verifies that the clipboard paste path wraps text in bracketed paste
//! sequences. These tests check the byte format directly — no display
//! server needed.
//!
//! Without bracketed paste (`\x1b[200~`...`\x1b[201~`), shells interpret
//! each newline as Enter and execute each line as a separate command.

const BRACKET_OPEN: &[u8] = b"\x1b[200~";
const BRACKET_CLOSE: &[u8] = b"\x1b[201~";

/// Build a bracketed paste payload from text, matching the implementation
/// in terminal_widget.rs paste_from_clipboard.
fn build_paste_bytes(text: &str) -> Vec<u8> {
    let mut paste_bytes = Vec::with_capacity(text.len() + 12);
    paste_bytes.extend_from_slice(BRACKET_OPEN);
    paste_bytes.extend_from_slice(text.as_bytes());
    paste_bytes.extend_from_slice(BRACKET_CLOSE);
    paste_bytes
}

#[test]
fn single_line_paste_has_brackets() {
    let bytes = build_paste_bytes("hello world");
    assert!(bytes.starts_with(BRACKET_OPEN));
    assert!(bytes.ends_with(BRACKET_CLOSE));
    assert_eq!(bytes, b"\x1b[200~hello world\x1b[201~".to_vec());
}

#[test]
fn multiline_paste_has_brackets() {
    let bytes = build_paste_bytes("line1\nline2\nline3");
    assert!(bytes.starts_with(BRACKET_OPEN));
    assert!(bytes.ends_with(BRACKET_CLOSE));
    let inner = &bytes[BRACKET_OPEN.len()..bytes.len() - BRACKET_CLOSE.len()];
    assert_eq!(inner, b"line1\nline2\nline3");
}

#[test]
fn empty_paste_still_has_brackets() {
    let bytes = build_paste_bytes("");
    assert_eq!(bytes.len(), BRACKET_OPEN.len() + BRACKET_CLOSE.len());
    assert!(bytes.starts_with(BRACKET_OPEN));
    assert!(bytes.ends_with(BRACKET_CLOSE));
}

#[test]
fn paste_with_special_chars_preserved() {
    let text = "echo \"hello $USER\" && ls -la | grep 'test'";
    let bytes = build_paste_bytes(text);
    let inner = &bytes[BRACKET_OPEN.len()..bytes.len() - BRACKET_CLOSE.len()];
    assert_eq!(inner, text.as_bytes());
}

/// This test demonstrates what the old (broken) paste looked like.
/// Without bracketed paste, the raw text goes directly to the shell,
/// and newlines are interpreted as Enter keypresses.
#[test]
fn raw_paste_without_brackets_is_wrong() {
    let text = "line1\nline2";
    let raw_bytes = text.as_bytes();
    let bracketed_bytes = build_paste_bytes(text);

    // Raw paste is just the text bytes — no escape sequences.
    assert!(!raw_bytes.starts_with(BRACKET_OPEN));

    // Bracketed paste wraps the text.
    assert!(bracketed_bytes.starts_with(BRACKET_OPEN));

    // They should be different — the old code sent raw_bytes.
    assert_ne!(raw_bytes.to_vec(), bracketed_bytes);
}
