//! modifyOtherKeys state 2, fixterms CSI u, the Alt prefix, Super, Caps/Num lock, the keypad modes.

mod input_key_support;

use input_key_support::*;
use tililix_engine::input::{Key, KeyEvent, KeyModes, Mods};

const OFF: KeyModes = KeyModes::ALL_OFF;
const DEFAULT: KeyModes = KeyModes::TERMINAL_DEFAULT;

fn alt_esc() -> KeyModes {
    KeyModes {
        alt_sends_escape_prefix: true,
        ..OFF
    }
}

fn mok2() -> KeyModes {
    KeyModes {
        modify_other_keys_2: true,
        ..OFF
    }
}

fn check(event: KeyEvent<'_>, modes: KeyModes, want: &[u8]) {
    assert_eq!(out(&event, &modes), want, "{event:?} {modes:?}");
}

#[test]
fn modify_other_keys_modifies_an_upper_ascii_character_even_with_shift_only() {
    check(typed(Key::KeyA, Mods::SHIFT, "a"), mok2(), b"\x1b[27;2;97~");
}

#[test]
fn shifted_punctuation_below_0x40_is_not_modified() {
    check(typed(Key::Digit1, Mods::SHIFT, "!"), mok2(), b"!");
}

#[test]
fn shift_space_is_modified() {
    check(
        typed(Key::Space, Mods::SHIFT, " "),
        mok2(),
        b"\x1b[27;2;32~",
    );
}

#[test]
fn plain_text_is_not_modified() {
    check(typed(Key::KeyA, NONE, "a"), mok2(), b"a");
}

#[test]
fn any_modifier_but_shift_modifies_a_digit() {
    check(
        typed(Key::Digit5, Mods::CTRL, "5"),
        mok2(),
        b"\x1b[27;5;53~",
    );
    check(typed(Key::Digit5, Mods::ALT, "5"), mok2(), b"\x1b[27;3;53~");
    check(
        typed(Key::Digit5, Mods::SUPER, "5"),
        mok2(),
        b"\x1b[27;9;53~",
    );
}

#[test]
fn the_parameter_covers_all_fifteen_sets() {
    for m in binding_sets().into_iter().skip(1) {
        let want = format!("\x1b[27;{};97~", param(m));
        check(typed(Key::KeyA, m, "a"), mok2(), want.as_bytes());
    }
}

#[test]
fn fixterms_sends_csi_u_for_ctrl_with_a_character_outside_the_c0_table() {
    check(typed(Key::Comma, Mods::CTRL, ","), OFF, b"\x1b[44;5u");
}

#[test]
fn the_fixterms_parameter_has_no_super_bit() {
    check(
        typed(Key::Comma, Mods::CTRL | Mods::SUPER, ","),
        OFF,
        b"\x1b[44;5u",
    );
}

#[test]
fn fixterms_carries_alt() {
    check(
        typed(Key::Comma, Mods::CTRL | Mods::ALT, ","),
        OFF,
        b"\x1b[44;7u",
    );
}

#[test]
fn a_shifted_letter_is_lowered_and_keeps_shift_when_the_unshifted_key_agrees() {
    let event = KeyEvent {
        mods: Mods::CTRL | Mods::SHIFT,
        text: kt("C"),
        unshifted: Some('c'),
        ..KeyEvent::new(Key::KeyC)
    };
    check(event, OFF, b"\x1b[99;6u");
}

#[test]
fn alt_prefix_needs_mode_1036() {
    check(typed(Key::KeyA, Mods::ALT, "a"), OFF, b"a");
    check(typed(Key::KeyA, Mods::ALT, "a"), alt_esc(), b"\x1ba");
}

#[test]
fn alt_prefix_needs_a_single_scalar() {
    check(
        typed(Key::Unidentified, Mods::ALT, "é"),
        alt_esc(),
        "\x1bé".as_bytes(),
    );
    check(
        typed(Key::Unidentified, Mods::ALT, "e\u{301}"),
        alt_esc(),
        "e\u{301}".as_bytes(),
    );
    check(typed(Key::Unidentified, Mods::ALT, "ab"), alt_esc(), b"ab");
}

#[test]
fn alt_with_an_unshifted_character_and_no_text_sends_esc_and_the_character() {
    let event = KeyEvent {
        mods: Mods::ALT,
        unshifted: Some('x'),
        ..KeyEvent::new(Key::KeyX)
    };
    check(event, alt_esc(), b"\x1bx");
    check(event, OFF, b"");
}

#[test]
fn ctrl_alt_letter_prefixes_without_mode_1036() {
    check(
        typed(Key::KeyC, Mods::CTRL | Mods::ALT, "c"),
        OFF,
        b"\x1b\x03",
    );
    check(press(Key::KeyC, Mods::CTRL | Mods::ALT), OFF, b"\x1b\x03");
    check(press(Key::KeyC, Mods::CTRL), OFF, b"\x03");
}

#[test]
fn super_key_sends_its_text_on_linux() {
    check(typed(Key::KeyB, Mods::SUPER, "b"), DEFAULT, b"b");
    check(
        typed(Key::KeyB, Mods::SUPER | Mods::SHIFT, "B"),
        DEFAULT,
        b"B",
    );
}

#[test]
fn caps_and_num_lock_leave_text_alone() {
    check(
        typed(Key::KeyA, Mods::CAPS_LOCK | Mods::NUM_LOCK, "A"),
        DEFAULT,
        b"A",
    );
}

#[test]
fn plain_text_passes_through_whole() {
    for text in ["a", "é", "日", "😀", "日本語", " "] {
        check(
            typed(Key::Unidentified, NONE, text),
            DEFAULT,
            text.as_bytes(),
        );
    }
}

#[test]
fn shift_alt_period_keeps_the_shifted_character() {
    let event = KeyEvent {
        mods: Mods::ALT | Mods::SHIFT,
        text: kt(">"),
        unshifted: Some('.'),
        ..KeyEvent::new(Key::Period)
    };
    check(event, alt_esc(), b"\x1b>");
}

#[test]
fn the_terminal_default_keeps_the_keypad_numeric() {
    let modes = KeyModes {
        keypad_application: true,
        ..DEFAULT
    };
    check(typed(Key::Numpad1, NONE, "1"), modes, b"1");
}
