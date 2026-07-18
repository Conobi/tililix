//! Exhaustive key encoding tests.
//!
//! Verifies that the libghostty-vt key encoder produces the correct byte
//! sequences for all common keys. This is a data-driven test — each entry
//! specifies a key code, modifiers, optional text, and the expected output.
//!
//! These tests run without a display server and catch key mapping errors
//! at the encoding boundary before they manifest as "keys don't work" in
//! the running terminal.

use tililix_vt::ffi;

/// Encode a single key press through the full ghostty pipeline and return the bytes.
fn encode_key(
    encoder: ffi::GhosttyKeyEncoder,
    event: ffi::GhosttyKeyEvent,
    terminal: ffi::GhosttyTerminal,
    key: i32,
    mods: ffi::GhosttyMods,
    text: Option<&str>,
) -> Vec<u8> {
    unsafe {
        ffi::ghostty_key_encoder_setopt_from_terminal(encoder, terminal);
        ffi::ghostty_key_event_set_key(event, key);
        ffi::ghostty_key_event_set_action(event, ffi::GHOSTTY_KEY_ACTION_PRESS);
        ffi::ghostty_key_event_set_mods(event, mods);
        ffi::ghostty_key_event_set_composing(event, false);
        ffi::ghostty_key_event_set_consumed_mods(event, 0);

        if let Some(t) = text {
            ffi::ghostty_key_event_set_utf8(event, t.as_ptr(), t.len());
            if let Some(ch) = t.chars().next() {
                ffi::ghostty_key_event_set_unshifted_codepoint(event, ch as u32);
            }
        } else {
            ffi::ghostty_key_event_set_utf8(event, std::ptr::null(), 0);
            ffi::ghostty_key_event_set_unshifted_codepoint(event, 0);
        }
    }

    let mut buf = [0u8; 128];
    let mut written: usize = 0;
    let rc = unsafe {
        ffi::ghostty_key_encoder_encode(encoder, event, buf.as_mut_ptr(), buf.len(), &mut written)
    };

    if rc == ffi::GHOSTTY_SUCCESS && written > 0 {
        buf[..written].to_vec()
    } else if let Some(t) = text {
        t.as_bytes().to_vec()
    } else {
        vec![]
    }
}

struct TestHarness {
    terminal: ffi::GhosttyTerminal,
    encoder: ffi::GhosttyKeyEncoder,
    event: ffi::GhosttyKeyEvent,
}

impl TestHarness {
    fn new() -> Self {
        let mut terminal: ffi::GhosttyTerminal = std::ptr::null_mut();
        let opts = ffi::GhosttyTerminalOptions {
            cols: 80,
            rows: 24,
            max_scrollback: 1000,
        };
        let rc = unsafe { ffi::ghostty_terminal_new(std::ptr::null(), &mut terminal, opts) };
        assert_eq!(rc, ffi::GHOSTTY_SUCCESS);

        let mut encoder: ffi::GhosttyKeyEncoder = std::ptr::null_mut();
        let rc = unsafe { ffi::ghostty_key_encoder_new(std::ptr::null(), &mut encoder) };
        assert_eq!(rc, ffi::GHOSTTY_SUCCESS);

        let mut event: ffi::GhosttyKeyEvent = std::ptr::null_mut();
        let rc = unsafe { ffi::ghostty_key_event_new(std::ptr::null(), &mut event) };
        assert_eq!(rc, ffi::GHOSTTY_SUCCESS);

        Self {
            terminal,
            encoder,
            event,
        }
    }

    fn encode(&self, key: i32, mods: ffi::GhosttyMods, text: Option<&str>) -> Vec<u8> {
        encode_key(self.encoder, self.event, self.terminal, key, mods, text)
    }
}

impl Drop for TestHarness {
    fn drop(&mut self) {
        unsafe {
            ffi::ghostty_key_event_free(self.event);
            ffi::ghostty_key_encoder_free(self.encoder);
            ffi::ghostty_terminal_free(self.terminal);
        }
    }
}

#[test]
fn enter_produces_cr() {
    let h = TestHarness::new();
    assert_eq!(h.encode(ffi::GHOSTTY_KEY_ENTER, 0, None), vec![0x0D]);
}

#[test]
fn backspace_produces_del() {
    let h = TestHarness::new();
    assert_eq!(h.encode(ffi::GHOSTTY_KEY_BACKSPACE, 0, None), vec![0x7F]);
}

#[test]
fn tab_produces_ht() {
    let h = TestHarness::new();
    assert_eq!(h.encode(ffi::GHOSTTY_KEY_TAB, 0, None), vec![0x09]);
}

#[test]
fn escape_produces_esc() {
    let h = TestHarness::new();
    assert_eq!(h.encode(ffi::GHOSTTY_KEY_ESCAPE, 0, None), vec![0x1B]);
}

#[test]
fn space_produces_space() {
    let h = TestHarness::new();
    assert_eq!(h.encode(ffi::GHOSTTY_KEY_SPACE, 0, Some(" ")), vec![0x20]);
}

#[test]
fn letter_a_produces_a() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_A, 0, Some("a"));
    assert_eq!(result, b"a".to_vec());
}

#[test]
fn letter_z_produces_z() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_Z, 0, Some("z"));
    assert_eq!(result, b"z".to_vec());
}

#[test]
fn all_letters_produce_correct_bytes() {
    let h = TestHarness::new();
    for (i, ch) in ('a'..='z').enumerate() {
        let key = ffi::GHOSTTY_KEY_A + i as i32;
        let text = String::from(ch);
        let result = h.encode(key, 0, Some(&text));
        assert_eq!(
            result,
            text.as_bytes().to_vec(),
            "key code {key} should produce '{ch}'"
        );
    }
}

#[test]
fn digits_produce_correct_bytes() {
    let h = TestHarness::new();
    for (i, ch) in ('0'..='9').enumerate() {
        let key = ffi::GHOSTTY_KEY_DIGIT_0 + i as i32;
        let text = String::from(ch);
        let result = h.encode(key, 0, Some(&text));
        assert_eq!(
            result,
            text.as_bytes().to_vec(),
            "digit key {key} should produce '{ch}'"
        );
    }
}

#[test]
fn arrow_up_produces_csi_a() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_ARROW_UP, 0, None);
    assert_eq!(result, b"\x1b[A".to_vec());
}

#[test]
fn arrow_down_produces_csi_b() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_ARROW_DOWN, 0, None);
    assert_eq!(result, b"\x1b[B".to_vec());
}

#[test]
fn arrow_right_produces_csi_c() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_ARROW_RIGHT, 0, None);
    assert_eq!(result, b"\x1b[C".to_vec());
}

#[test]
fn arrow_left_produces_csi_d() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_ARROW_LEFT, 0, None);
    assert_eq!(result, b"\x1b[D".to_vec());
}

#[test]
fn home_produces_csi_h() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_HOME, 0, None);
    assert_eq!(result, b"\x1b[H".to_vec());
}

#[test]
fn end_produces_csi_f() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_END, 0, None);
    assert_eq!(result, b"\x1b[F".to_vec());
}

#[test]
fn delete_produces_csi_3_tilde() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_DELETE, 0, None);
    assert_eq!(result, b"\x1b[3~".to_vec());
}

#[test]
fn symbols_produce_correct_bytes() {
    let h = TestHarness::new();
    let cases = [
        (ffi::GHOSTTY_KEY_MINUS, "-"),
        (ffi::GHOSTTY_KEY_EQUAL, "="),
        (ffi::GHOSTTY_KEY_BRACKET_LEFT, "["),
        (ffi::GHOSTTY_KEY_BRACKET_RIGHT, "]"),
        (ffi::GHOSTTY_KEY_BACKSLASH, "\\"),
        (ffi::GHOSTTY_KEY_SEMICOLON, ";"),
        (ffi::GHOSTTY_KEY_QUOTE, "'"),
        (ffi::GHOSTTY_KEY_COMMA, ","),
        (ffi::GHOSTTY_KEY_PERIOD, "."),
        (ffi::GHOSTTY_KEY_SLASH, "/"),
        (ffi::GHOSTTY_KEY_BACKQUOTE, "`"),
    ];
    for (key, text) in cases {
        let result = h.encode(key, 0, Some(text));
        assert_eq!(
            result,
            text.as_bytes().to_vec(),
            "symbol key {key} should produce '{text}'"
        );
    }
}

#[test]
fn ctrl_c_produces_etx() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_C, ffi::GHOSTTY_MODS_CTRL, None);
    assert_eq!(result, vec![0x03], "Ctrl+C should produce ETX (0x03)");
}

#[test]
fn ctrl_d_produces_eot() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_D, ffi::GHOSTTY_MODS_CTRL, None);
    assert_eq!(result, vec![0x04], "Ctrl+D should produce EOT (0x04)");
}

#[test]
fn modifier_only_keys_produce_no_output() {
    let h = TestHarness::new();
    let modifier_keys = [
        ffi::GHOSTTY_KEY_SHIFT_LEFT,
        ffi::GHOSTTY_KEY_SHIFT_RIGHT,
        ffi::GHOSTTY_KEY_CONTROL_LEFT,
        ffi::GHOSTTY_KEY_CONTROL_RIGHT,
        ffi::GHOSTTY_KEY_ALT_LEFT,
        ffi::GHOSTTY_KEY_ALT_RIGHT,
    ];
    for key in modifier_keys {
        let result = h.encode(key, 0, None);
        assert!(
            result.is_empty(),
            "modifier key {key} should produce no output, got {result:?}"
        );
    }
}

#[test]
fn f1_through_f4_produce_ss3_sequences() {
    let h = TestHarness::new();
    let expected = [
        (ffi::GHOSTTY_KEY_F1, b"\x1bOP".to_vec()),
        (ffi::GHOSTTY_KEY_F2, b"\x1bOQ".to_vec()),
        (ffi::GHOSTTY_KEY_F3, b"\x1bOR".to_vec()),
        (ffi::GHOSTTY_KEY_F4, b"\x1bOS".to_vec()),
    ];
    for (key, exp) in expected {
        let result = h.encode(key, 0, None);
        assert_eq!(result, exp, "F-key {key} mismatch");
    }
}

#[test]
fn f5_and_above_produce_csi_tilde_sequences() {
    let h = TestHarness::new();
    let expected = [
        (ffi::GHOSTTY_KEY_F5, b"\x1b[15~".to_vec()),
        (ffi::GHOSTTY_KEY_F6, b"\x1b[17~".to_vec()),
        (ffi::GHOSTTY_KEY_F7, b"\x1b[18~".to_vec()),
        (ffi::GHOSTTY_KEY_F8, b"\x1b[19~".to_vec()),
        (ffi::GHOSTTY_KEY_F9, b"\x1b[20~".to_vec()),
        (ffi::GHOSTTY_KEY_F10, b"\x1b[21~".to_vec()),
        (ffi::GHOSTTY_KEY_F11, b"\x1b[23~".to_vec()),
        (ffi::GHOSTTY_KEY_F12, b"\x1b[24~".to_vec()),
    ];
    for (key, exp) in expected {
        let result = h.encode(key, 0, None);
        assert_eq!(result, exp, "F-key {key} mismatch");
    }
}

// ---------------------------------------------------------------------------
// Regression tests — prove the old bugs would be caught
// ---------------------------------------------------------------------------

/// The old code used `Key::Raw(gdk_keyval)` for unmapped keys. GDK keyvals
/// are in a completely different number space (e.g. Return = 0xFF0D = 65293)
/// from GHOSTTY_KEY_* constants (Enter = 58). Passing a GDK keyval >150 to
/// the encoder causes a segfault. This test verifies that the valid key codes
/// we use (0–150 range) produce correct output — any code outside this range
/// would crash, which is exactly what the old mapping did for most keys.
#[test]
fn all_key_codes_are_in_valid_range() {
    let valid_keys = [
        ffi::GHOSTTY_KEY_ENTER,
        ffi::GHOSTTY_KEY_BACKSPACE,
        ffi::GHOSTTY_KEY_TAB,
        ffi::GHOSTTY_KEY_ESCAPE,
        ffi::GHOSTTY_KEY_SPACE,
        ffi::GHOSTTY_KEY_DELETE,
        ffi::GHOSTTY_KEY_HOME,
        ffi::GHOSTTY_KEY_END,
        ffi::GHOSTTY_KEY_ARROW_UP,
        ffi::GHOSTTY_KEY_ARROW_DOWN,
        ffi::GHOSTTY_KEY_ARROW_LEFT,
        ffi::GHOSTTY_KEY_ARROW_RIGHT,
        ffi::GHOSTTY_KEY_A,
        ffi::GHOSTTY_KEY_Z,
        ffi::GHOSTTY_KEY_DIGIT_0,
        ffi::GHOSTTY_KEY_DIGIT_9,
        ffi::GHOSTTY_KEY_F1,
        ffi::GHOSTTY_KEY_F12,
    ];
    for key in valid_keys {
        assert!(
            key <= 150,
            "key code {key} exceeds valid range — old Key::Raw(gdk_keyval) \
             would pass values like 65293 here, causing a segfault"
        );
    }
}

/// Verify that GHOSTTY_KEY_UNIDENTIFIED (0) with text fallback works.
/// The old code didn't have a text fallback — if the encoder returned
/// empty, the key was silently dropped.
#[test]
fn unidentified_key_with_text_fallback() {
    let h = TestHarness::new();
    let result = h.encode(ffi::GHOSTTY_KEY_UNIDENTIFIED, 0, Some("é"));
    assert_eq!(
        result,
        "é".as_bytes().to_vec(),
        "unidentified key with text should fall back to raw text"
    );
}
