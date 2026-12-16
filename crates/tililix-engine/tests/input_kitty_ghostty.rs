//! The Kitty cases of libghostty's `key_encode.zig` (37 `kitty:` tests, each named
//! `kitty_<name>`; the six `KittySequence` tests are unit tests in `sequence.rs`). Two macOS-only
//! cases are not ported; control text is refused by the type (`control_text_cannot_reach_the_encoder`).

mod input_kitty_support;

use input_kitty_support::*;
use tililix_engine::input::{encode_key, Key, KeyEvent, KeyModes, KeyText, Mods};

fn check(flags: u8, event: &KeyEvent<'_>, want: &[u8]) {
    assert_eq!(run(flags, event), want, "flags {flags:#07b}: {event:?}");
}

#[test]
fn kitty_plain_text() {
    check(D, &case(Key::KeyA, NONE, "abcd", None), b"abcd");
}

#[test]
fn kitty_repeat_with_just_disambiguate() {
    check(D, &repeated(case(Key::KeyA, NONE, "a", None)), b"a");
}

#[test]
fn kitty_enter_backspace_tab() {
    check(D, &press(Key::Enter), b"\r");
    check(D, &press(Key::Tab), b"\t");
    for backarrow in [false, true] {
        // Kitty does not honour DECBKM: both settings send 0x7f.
        let modes = KeyModes {
            backarrow_sends_bs: backarrow,
            ..modes(D)
        };
        let bytes = encode_key(&press(Key::Backspace), &modes).expect("short text");
        assert_eq!(bytes.as_slice(), b"\x7f");
    }
    // No release without report-all.
    for key in [Key::Enter, Key::Backspace, Key::Tab] {
        check(D | EV, &released(press(key)), b"");
    }
    // With report-all every release is reported.
    check(D | EV | ALL, &released(press(Key::Enter)), b"\x1b[13;1:3u");
    check(
        D | EV | ALL,
        &released(press(Key::Backspace)),
        b"\x1b[127;1:3u",
    );
    check(D | EV | ALL, &released(press(Key::Tab)), b"\x1b[9;1:3u");
}

#[test]
fn kitty_shift_backspace_emits_csi_u() {
    check(
        D,
        &case(Key::Backspace, Mods::SHIFT, "", None),
        b"\x1b[127;2u",
    );
}

#[test]
fn kitty_alt_backspace_emits_csi_u() {
    // Consumed modifiers mean nothing without text: Alt stays effective.
    let event = KeyEvent {
        consumed_mods: Mods::ALT,
        ..case(Key::Backspace, Mods::ALT, "", None)
    };
    check(D, &event, b"\x1b[127;3u");
}

#[test]
fn kitty_shift_enter_emits_csi_u() {
    check(D, &case(Key::Enter, Mods::SHIFT, "", None), b"\x1b[13;2u");
}

#[test]
fn kitty_shift_tab_emits_csi_u() {
    check(D, &case(Key::Tab, Mods::SHIFT, "", None), b"\x1b[9;2u");
}

#[test]
fn kitty_enter_with_all_flags() {
    check(EVERYTHING, &press(Key::Enter), b"\x1b[13u");
}

#[test]
fn kitty_ctrl_with_all_flags() {
    check(
        EVERYTHING,
        &case(Key::ControlLeft, Mods::CTRL, "", None),
        b"\x1b[57442;5u",
    );
}

#[test]
fn kitty_ctrl_release_with_ctrl_mod_set() {
    check(
        EVERYTHING,
        &released(case(Key::ControlLeft, Mods::CTRL, "", None)),
        b"\x1b[57442;5:3u",
    );
}

#[test]
fn kitty_delete() {
    check(D, &press(Key::Delete), b"\x1b[3~");
}

#[test]
fn kitty_composing_with_no_modifier() {
    check(D, &composing(case(Key::KeyA, Mods::SHIFT, "", None)), b"");
}

#[test]
fn kitty_composing_with_modifier() {
    check(
        D | ALL,
        &composing(case(Key::ShiftLeft, Mods::SHIFT, "", None)),
        b"\x1b[57441;2u",
    );
}

#[test]
fn kitty_composed_text_with_report_all() {
    check(
        EVERYTHING,
        &case(Key::Unidentified, NONE, "û", None),
        "û".as_bytes(),
    );
}

#[test]
fn kitty_text_fallback_on_release() {
    // A release never inserts the text a second time, with or without report-all.
    for report_all in [0, ALL] {
        let flags = D | EV | ALT | ASC | report_all;
        check(
            flags,
            &released(case(Key::Unidentified, Mods::SHIFT, "!", None)),
            b"",
        );
    }
}

#[test]
fn kitty_text_fallback_on_repeat() {
    check(
        D | EV | ALT | ASC,
        &repeated(case(Key::Unidentified, Mods::SHIFT, "!", None)),
        b"!",
    );
}

#[test]
fn kitty_shift_a_on_us_keyboard() {
    check(
        D | ALT,
        &case(Key::KeyA, Mods::SHIFT, "A", Some('a')),
        b"\x1b[97:65;2u",
    );
}

#[test]
fn kitty_matching_unshifted_codepoint() {
    // Not a valid encoding in practice: a hypothetical one that pins the alternate logic
    // when the unshifted scalar differs from the pressed key's base.
    check(
        D | ALT,
        &case(Key::KeyA, Mods::SHIFT, "A", Some('A')),
        b"\x1b[65::97;2u",
    );
}

#[test]
fn kitty_report_alternates_with_caps() {
    check(
        D | ALL | ALT | ASC,
        &case(Key::KeyJ, Mods::CAPS_LOCK, "J", Some('j')),
        b"\x1b[106;65;74u",
    );
}

#[test]
fn kitty_report_alternates_colon_shift_semicolon() {
    check(
        D | ALL | ALT | ASC,
        &case(Key::Semicolon, Mods::SHIFT, ":", Some(';')),
        b"\x1b[59:58;2;58u",
    );
}

#[test]
fn kitty_report_alternates_with_ru_layout() {
    check(
        D | ALL | ALT | ASC,
        &case(Key::Semicolon, NONE, "ч", Some('ч')),
        b"\x1b[1095::59;;1095u",
    );
}

#[test]
fn kitty_report_alternates_with_ru_layout_shifted() {
    check(
        D | ALL | ALT | ASC,
        &case(Key::Semicolon, Mods::SHIFT, "Ч", Some('ч')),
        b"\x1b[1095:1063:59;2;1063u",
    );
}

#[test]
fn kitty_report_alternates_with_ru_layout_caps_lock() {
    check(
        D | ALL | ALT | ASC,
        &case(Key::Semicolon, Mods::CAPS_LOCK, "Ч", Some('ч')),
        b"\x1b[1095::59;65;1063u",
    );
}

#[test]
fn kitty_report_alternates_with_hu_layout_release() {
    check(
        D | ALL | ALT | ASC | EV,
        &released(case(Key::BracketLeft, Mods::CTRL, "", Some('ő'))),
        b"\x1b[337::91;5:3u",
    );
}

#[test]
fn kitty_up_arrow_with_utf8() {
    // macOS gives arrow keys control text, which `KeyText` refuses; the key alone is the case.
    check(D, &press(Key::ArrowUp), b"\x1b[A");
}

#[test]
fn kitty_shift_tab() {
    check(
        D | ALT,
        &case(Key::Tab, Mods::SHIFT, "", None),
        b"\x1b[9;2u",
    );
}

#[test]
fn kitty_left_shift() {
    check(D | ALT, &press(Key::ShiftLeft), b"");
}

#[test]
fn kitty_left_shift_with_report_all() {
    check(D | ALL, &press(Key::ShiftLeft), b"\x1b[57441u");
}

#[test]
fn kitty_report_associated_with_modifiers() {
    check(
        D | ALL | ALT | ASC,
        &case(Key::KeyJ, Mods::CTRL, "j", Some('j')),
        b"\x1b[106;5u",
    );
}

#[test]
fn kitty_report_associated() {
    check(
        D | ALL | ALT | ASC,
        &case(Key::KeyJ, Mods::SHIFT, "J", Some('j')),
        b"\x1b[106:74;2;74u",
    );
}

#[test]
fn kitty_report_associated_on_release() {
    check(
        D | ALL | ALT | ASC | EV,
        &released(case(Key::KeyJ, Mods::SHIFT, "J", Some('j'))),
        b"\x1b[106:74;2:3u",
    );
}

#[test]
fn kitty_alternates_omit_control_characters() {
    check(D | ALT | ALL, &press(Key::Delete), b"\x1b[3~");
}

#[test]
fn kitty_enter_with_utf8_dead_key_state() {
    // The unshifted `\r` is a control scalar: read as unknown, the text is sent as is.
    check(
        D | ALT | ALL,
        &case(Key::Enter, NONE, "A", Some('\r')),
        b"A",
    );
}

#[test]
fn kitty_keypad_number() {
    check(
        EVERYTHING,
        &case(Key::Numpad1, NONE, "1", None),
        b"\x1b[57400;;49u",
    );
}

#[test]
fn kitty_backspace_with_utf8_dead_key_state() {
    check(
        EVERYTHING,
        &case(Key::Backspace, NONE, "A", Some('\r')),
        b"",
    );
}

#[test]
fn kitty_backspace_decbkm_reset_with_report_all() {
    let modes = KeyModes {
        backarrow_sends_bs: false,
        ..modes(EVERYTHING)
    };
    let bytes = encode_key(&press(Key::Backspace), &modes).expect("short text");
    assert_eq!(bytes.as_slice(), b"\x1b[127u");
}

#[test]
fn kitty_backspace_decbkm_set_with_report_all() {
    // Kitty does not support DECBKM: no difference.
    let modes = KeyModes {
        backarrow_sends_bs: true,
        ..modes(EVERYTHING)
    };
    let bytes = encode_key(&press(Key::Backspace), &modes).expect("short text");
    assert_eq!(bytes.as_slice(), b"\x1b[127u");
}

#[test]
fn control_text_cannot_reach_the_encoder() {
    // Ghostty's `KittySequence: text with control characters`, `kitty: delete`,
    // `up arrow with utf8` and `alternates omit control characters` carry control text.
    for text in ["\n", "A\n", "\x7f", "\x1e", "\u{85}", "\u{1b}"] {
        assert!(KeyText::new(text).is_err(), "{text:?}");
    }
    assert!(KeyText::new("A").is_ok());
}

#[test]
fn all_thirty_seven_kitty_cases_are_present() {
    let source = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/input_kitty_ghostty.rs"
    ))
    .expect("this file");
    assert_eq!(source.matches("\nfn kitty_").count(), 37);
}
