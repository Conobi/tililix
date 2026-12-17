//! `paste::*`: the tests of `tililix-vt`'s paste wrapper (same expected bytes), the catalogue
//! rows of the spec, the C1 replacement and the pinned hostile outcomes.

use tililix_engine::input::paste::{
    encode, has_end_marker, is_safe, sanitize_byte, STRIPPED_BYTES,
};

const START: &[u8] = b"\x1b[200~";
const END: &[u8] = b"\x1b[201~";

fn framed(body: &[u8]) -> Vec<u8> {
    [START, body, END].concat()
}

// ---- moved from `tililix-vt/src/paste.rs` -------------------------------------------------

#[test]
fn safe_text_is_safe() {
    assert!(is_safe("hello world"));
    assert!(is_safe("single line no newlines"));
    assert!(is_safe(""));
    assert!(is_safe("tab\tseparated"));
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

/// libghostty 1.0 counts `\r` (what Enter sends) as a newline.
#[test]
fn a_carriage_return_is_unsafe() {
    for text in ["a\rb", "a\r\nb", "a\r", "\r"] {
        assert!(!is_safe(text), "{text:?}");
    }
}

#[test]
fn hostile_payloads_have_pinned_outcomes() {
    // (text, is_safe, bracketed, unbracketed)
    let cases: [(&str, bool, &[u8], &[u8]); 9] = [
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
        (
            "a\u{9b}201~b",
            true,
            b"\x1b[200~a 201~b\x1b[201~",
            b"a 201~b",
        ),
        ("a\nb", false, b"\x1b[200~a\nb\x1b[201~", b"a\rb"),
    ];
    for (text, safe, bracketed, plain) in cases {
        assert_eq!(is_safe(text), safe, "is_safe({text:?})");
        let wrapped = encode(text, true);
        assert_eq!(wrapped, bracketed, "bracketed {text:?}");
        assert_eq!(encode(text, false), plain, "unbracketed {text:?}");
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
    assert!(!has_end_marker("\x1b[200~"));
    assert!(!has_end_marker("\x1b[201"));
}

#[test]
fn encode_bracketed_wraps() {
    assert_eq!(encode("hello", true), framed(b"hello"));
}

#[test]
fn encode_bracketed_strips_esc_and_nul() {
    assert_eq!(encode("hel\x1blo", true), framed(b"hel lo"));
    assert_eq!(encode("a\x00b", true), framed(b"a b"));
}

#[test]
fn encode_non_bracketed_replaces_newline() {
    assert_eq!(encode("line1\nline2", false), b"line1\rline2");
}

#[test]
fn encode_empty_is_a_bare_frame_or_nothing() {
    assert_eq!(encode("", true), b"\x1b[200~\x1b[201~");
    assert_eq!(encode("", true).len(), 12);
    assert!(encode("", false).is_empty());
}

// ---- Ghostty's `input/paste.zig` encode tests ---------------------------------------------

#[test]
fn ghostty_windows_style_newline_becomes_two_carriage_returns() {
    assert_eq!(encode("hello\r\nworld", false), b"hello\r\rworld");
}

#[test]
fn ghostty_strip_unsafe_bytes_in_both_modes() {
    assert_eq!(encode("he\x03llo\x1cw", false), b"he llo w");
    assert_eq!(encode("he\x03llo\x1cw", true), framed(b"he llo w"));
}

// ---- catalogue rows (spec 4.4) ------------------------------------------------------------

#[test]
fn the_end_marker_cannot_survive_in_either_mode() {
    assert_eq!(encode("a\x1b[201~b", true), framed(b"a [201~b"));
    assert_eq!(encode("a\x1b[201~b", false), b"a [201~b");
}

#[test]
fn nested_markers_leave_no_escape_in_the_body() {
    let out = encode("\x1b[2\x1b[201~01~", true);
    assert_eq!(out, framed(b" [2 [201~01~"));
    assert_eq!(out.iter().filter(|b| **b == 0x1b).count(), 2);
}

#[test]
fn two_escapes_before_a_marker_become_two_spaces() {
    assert_eq!(encode("\x1b\x1b[201~", true), framed(b"  [201~"));
    assert_eq!(encode("\x1b\x1b[201~", false), b"  [201~");
}

#[test]
fn paste_replaces_every_c1_scalar() {
    for code in 0x80..=0x9F_u32 {
        let c = char::from_u32(code).expect("scalar");
        let text = format!("a{c}b");
        assert_eq!(encode(&text, true), framed(b"a b"), "{code:#x}");
        assert_eq!(encode(&text, false), b"a b", "{code:#x}");
    }
}

#[test]
fn the_c1_csi_cannot_start_a_sequence() {
    assert_eq!(encode("\u{9b}201~", true), framed(b" 201~"));
    assert_eq!(encode("\u{9b}31m", false), b" 31m");
}

#[test]
fn scalars_next_to_the_c1_range_are_kept() {
    // U+007F is stripped as DEL; U+00A0, U+0100 and `Â` (C3 82) are not C1.
    assert_eq!(encode("\u{7f}", false), b" ");
    assert_eq!(encode("\u{a0}", false), "\u{a0}".as_bytes());
    assert_eq!(encode("\u{100}", false), "\u{100}".as_bytes());
    assert_eq!(encode("Â\u{80}\u{a0}", false), "Â \u{a0}".as_bytes());
}

/// The nine bidi reorder controls: U+202A to U+202E and U+2066 to U+2069.
const BIDI: [char; 9] = [
    '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}',
    '\u{2069}',
];

#[test]
fn each_bidi_reorder_control_becomes_one_space_in_both_modes() {
    for c in BIDI {
        let text = format!("a{c}b");
        assert_eq!(encode(&text, true), framed(b"a b"), "{:#x}", c as u32);
        assert_eq!(encode(&text, false), b"a b", "{:#x}", c as u32);
    }
    assert_eq!(encode("\u{202e}\u{2066}", false), b"  ");
}

#[test]
fn scalars_next_to_the_bidi_controls_are_kept() {
    // U+2029, U+202F, U+2065 and U+206A share their lead bytes; U+200E/U+200F are marks, not reorders.
    for c in [
        '\u{2029}', '\u{202f}', '\u{2065}', '\u{206a}', '\u{200e}', '\u{200f}', '\u{e2}',
    ] {
        let text = format!("a{c}b");
        assert_eq!(encode(&text, false), text.as_bytes(), "{:#x}", c as u32);
        assert_eq!(
            encode(&text, true),
            framed(text.as_bytes()),
            "{:#x}",
            c as u32
        );
    }
}

#[test]
fn a_bidi_control_cannot_hide_an_end_marker_it_only_separates() {
    // Replacing the control by a space never joins the halves of a marker.
    assert_eq!(encode("\x1b[20\u{202e}1~", true), framed(b" [20 1~"));
    assert_eq!(encode("[201~\u{2067}", true), framed(b"[201~ "));
}

#[test]
fn the_sixteen_stripped_bytes_each_become_a_space_in_both_modes() {
    for byte in STRIPPED_BYTES {
        let text = format!("a{}b", char::from(byte));
        assert_eq!(encode(&text, true), framed(b"a b"), "{byte:#04x}");
        assert_eq!(encode(&text, false), b"a b", "{byte:#04x}");
    }
}

#[test]
fn tab_bel_vt_and_ff_are_kept() {
    assert_eq!(encode("\t\x07\x0b\x0c", false), b"\t\x07\x0b\x0c");
    assert_eq!(encode("\t\x07\x0b\x0c", true), framed(b"\t\x07\x0b\x0c"));
}

#[test]
fn bracketed_keeps_lf_and_cr_and_unbracketed_turns_lf_into_cr() {
    assert_eq!(encode("a\r\nb\nc\rd", true), framed(b"a\r\nb\nc\rd"));
    assert_eq!(encode("a\r\nb\nc\rd", false), b"a\r\rb\rc\rd");
}

#[test]
fn utf8_text_passes_through_unchanged() {
    for text in ["héllo wörld", "日本語", "👩‍👩‍👧‍👦 e\u{301}", "\u{2028}"] {
        assert_eq!(encode(text, false), text.as_bytes());
        assert_eq!(encode(text, true), framed(text.as_bytes()));
    }
}

// ---- the byte map -------------------------------------------------------------------------

#[test]
fn the_strip_set_is_the_sixteen_xterm_bytes() {
    // NUL ENQ EOT BS ESC DEL ETX FS NAK SUB DC1 DC3 ETB SYN DC2 SI
    let mut want = [
        0x00_u8, 0x05, 0x04, 0x08, 0x1B, 0x7F, 0x03, 0x1C, 0x15, 0x1A, 0x11, 0x13, 0x17, 0x16,
        0x12, 0x0F,
    ];
    want.sort_unstable();
    let mut got = STRIPPED_BYTES;
    got.sort_unstable();
    assert_eq!(got, want);
    assert!(
        got.windows(2).all(|w| w[0] != w[1]),
        "sixteen distinct bytes"
    );
}

#[test]
fn sanitize_byte_never_emits_esc() {
    for b in 0..=u8::MAX {
        let out = sanitize_byte(b);
        assert_ne!(out, 0x1B, "{b:#04x}");
        if STRIPPED_BYTES.contains(&b) {
            assert_eq!(out, b' ', "{b:#04x}");
        } else {
            assert_eq!(out, b, "{b:#04x}");
        }
    }
}

#[test]
fn sanitizing_a_stripped_byte_is_a_fixed_point() {
    for b in 0..=u8::MAX {
        assert_eq!(sanitize_byte(sanitize_byte(b)), sanitize_byte(b));
    }
}
