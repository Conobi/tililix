//! Paste sanitization verification tests.
//!
//! Exercises the engine's `paste` API to verify encoding,
//! sanitization, and safety checks. No display server needed.

#[test]
fn bracketed_encode_wraps_safe_text() {
    let result = tililix_engine::input::paste::encode("hello world", true);
    assert!(
        result.starts_with(b"\x1b[200~"),
        "should start with bracket open"
    );
    assert!(
        result.ends_with(b"\x1b[201~"),
        "should end with bracket close"
    );
    let inner = &result[6..result.len() - 6];
    assert_eq!(inner, b"hello world");
}

#[test]
fn non_bracketed_replaces_newlines() {
    let result = tililix_engine::input::paste::encode("line1\nline2\nline3", false);
    assert!(
        !result.starts_with(b"\x1b[200~"),
        "should not wrap in brackets"
    );
    assert_eq!(result, b"line1\rline2\rline3");
}

#[test]
fn encode_strips_esc_byte() {
    let result = tililix_engine::input::paste::encode("before\x1bafter", true);
    let inner = &result[6..result.len() - 6];
    assert_eq!(inner, b"before after", "ESC should be replaced with space");
}

#[test]
fn encode_strips_nul_byte() {
    let result = tililix_engine::input::paste::encode("a\x00b", true);
    let inner = &result[6..result.len() - 6];
    assert_eq!(inner, b"a b", "NUL should be replaced with space");
}

#[test]
fn encode_strips_ctrl_c() {
    let result = tililix_engine::input::paste::encode("a\x03b", true);
    let inner = &result[6..result.len() - 6];
    assert_eq!(inner, b"a b", "Ctrl+C should be replaced with space");
}

#[test]
fn is_safe_rejects_newline() {
    assert!(!tililix_engine::input::paste::is_safe("hello\nworld"));
}

#[test]
fn is_safe_rejects_end_marker() {
    assert!(!tililix_engine::input::paste::is_safe(
        "hello\x1b[201~world"
    ));
}

#[test]
fn is_safe_accepts_clean_text() {
    assert!(tililix_engine::input::paste::is_safe("hello world"));
}

#[test]
fn has_end_marker_detects_embedded_marker() {
    assert!(tililix_engine::input::paste::has_end_marker(
        "foo\x1b[201~bar"
    ));
}

#[test]
fn has_end_marker_false_for_clean_text() {
    assert!(!tililix_engine::input::paste::has_end_marker("just text"));
}

#[test]
fn has_end_marker_false_for_newlines_only() {
    assert!(!tililix_engine::input::paste::has_end_marker(
        "line1\nline2"
    ));
}

#[test]
fn empty_bracketed_produces_empty_brackets() {
    let result = tililix_engine::input::paste::encode("", true);
    assert_eq!(result, b"\x1b[200~\x1b[201~");
}

#[test]
fn empty_non_bracketed_is_empty() {
    let result = tililix_engine::input::paste::encode("", false);
    assert!(result.is_empty());
}
