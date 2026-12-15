//! The 42 Linux-runnable `legacy` cases of Ghostty's `key_encode.zig`, ported one for one.
//!
//! Zig `.{}` options are `KeyModes::ALL_OFF`. Five macOS-only cases are not ported (they
//! skip on Linux in Ghostty too); the two DEL-text cases cannot build a control `KeyText`,
//! so they run with empty text and check the refusal.

mod input_key_support;

use input_key_support::*;
use tililix_engine::input::{Key, KeyEvent, KeyModes, KeyText, Mods};

const OFF: KeyModes = KeyModes::ALL_OFF;

fn check(event: KeyEvent<'_>, modes: KeyModes, want: &[u8]) {
    assert_eq!(out(&event, &modes), want, "{event:?} {modes:?}");
}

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

fn bs_mode() -> KeyModes {
    KeyModes {
        backarrow_sends_bs: true,
        ..OFF
    }
}

#[test]
fn backspace_with_utf8_dead_key_state() {
    let event = KeyEvent {
        text: kt("A"),
        unshifted: Some('\r'),
        ..KeyEvent::new(Key::Backspace)
    };
    check(event, OFF, b"");
}

#[test]
fn enter_with_utf8_dead_key_state() {
    let event = KeyEvent {
        text: kt("A"),
        unshifted: Some('\r'),
        ..KeyEvent::new(Key::Enter)
    };
    check(event, OFF, b"A");
}

#[test]
fn esc_with_utf8_dead_key_state() {
    let event = KeyEvent {
        text: kt("A"),
        unshifted: Some('\r'),
        ..KeyEvent::new(Key::Escape)
    };
    check(event, OFF, b"A");
}

#[test]
fn alt_escape_with_modify_other_state_2() {
    check(press(Key::Escape, Mods::ALT), OFF, b"\x1b\x1b");
    check(press(Key::Escape, Mods::ALT), mok2(), b"\x1b[27;3;27~");
}

#[test]
fn ctrl_shift_minus_underscore_on_us() {
    check(
        typed(Key::Minus, Mods::CTRL | Mods::SHIFT, "_"),
        OFF,
        b"\x1f",
    );
}

#[test]
fn ctrl_alt_c() {
    check(
        typed(Key::KeyC, Mods::CTRL | Mods::ALT, "c"),
        OFF,
        b"\x1b\x03",
    );
}

#[test]
fn alt_c() {
    check(typed(Key::KeyC, Mods::ALT, "c"), alt_esc(), b"\x1bc");
}

#[test]
fn alt_e_only_unshifted() {
    let event = KeyEvent {
        mods: Mods::ALT,
        unshifted: Some('e'),
        ..KeyEvent::new(Key::KeyE)
    };
    check(event, alt_esc(), b"\x1be");
}

#[test]
fn alt_unicode() {
    for (text, cp) in [("é", 'é'), ("ő", 'ő'), ("界", '界'), ("😀", '😀')] {
        let event = KeyEvent {
            mods: Mods::ALT,
            text: kt(text),
            unshifted: Some(cp),
            ..KeyEvent::new(Key::Unidentified)
        };
        check(event, alt_esc(), format!("\x1b{text}").as_bytes());
    }
}

#[test]
fn alt_unicode_only_unshifted() {
    let event = KeyEvent {
        mods: Mods::ALT,
        unshifted: Some('界'),
        ..KeyEvent::new(Key::Unidentified)
    };
    check(event, alt_esc(), "\x1b界".as_bytes());
}

#[test]
fn alt_unicode_without_unshifted() {
    check(
        typed(Key::Unidentified, Mods::ALT, "😀"),
        alt_esc(),
        "\x1b😀".as_bytes(),
    );
}

#[test]
fn alt_cyrillic_ef() {
    check(
        typed(Key::KeyF, Mods::ALT, "ф"),
        alt_esc(),
        "\x1bф".as_bytes(),
    );
}

#[test]
fn ctrl_c() {
    check(typed(Key::KeyC, Mods::CTRL, "c"), OFF, b"\x03");
}

#[test]
fn ctrl_space() {
    check(typed(Key::Space, Mods::CTRL, " "), OFF, b"\x00");
}

#[test]
fn ctrl_shift_backspace() {
    check(
        press(Key::Backspace, Mods::CTRL | Mods::SHIFT),
        OFF,
        b"\x08",
    );
}

#[test]
fn ctrl_alt_shift_backspace() {
    let event = press(Key::Backspace, Mods::CTRL | Mods::ALT | Mods::SHIFT);
    check(event, OFF, b"\x1b\x08");
    check(event, mok2(), b"\x1b[27;8;127~");
}

#[test]
fn backspace_decbkm_reset() {
    check(press(Key::Backspace, NONE), OFF, b"\x7f");
}

#[test]
fn backspace_decbkm_reset_with_ctrl() {
    check(press(Key::Backspace, Mods::CTRL), OFF, b"\x08");
}

#[test]
fn backspace_decbkm_set() {
    check(press(Key::Backspace, NONE), bs_mode(), b"\x08");
}

#[test]
fn backspace_decbkm_set_with_ctrl() {
    check(press(Key::Backspace, Mods::CTRL), bs_mode(), b"\x7f");
}

#[test]
fn ctrl_shift_char_with_modify_other_state_2() {
    check(
        typed(Key::KeyH, Mods::CTRL | Mods::SHIFT, "H"),
        mok2(),
        b"\x1b[27;6;72~",
    );
}

#[test]
fn ctrl_char_with_modify_other_state_2() {
    check(typed(Key::KeyP, Mods::CTRL, "p"), mok2(), b"\x1b[27;5;112~");
}

#[test]
fn ctrl_char_without_modify_other_state_2() {
    check(typed(Key::KeyP, Mods::CTRL, "p"), OFF, b"\x10");
}

#[test]
fn ctrl_shift_char_with_modify_other_state_2_and_consumed_mods() {
    let event = KeyEvent {
        mods: Mods::CTRL | Mods::SHIFT,
        consumed_mods: Mods::SHIFT,
        text: kt("H"),
        ..KeyEvent::new(Key::KeyH)
    };
    check(event, mok2(), b"\x1b[27;6;72~");
}

#[test]
fn alt_digit_with_modify_other_state_2() {
    check(typed(Key::Digit8, Mods::ALT, "8"), mok2(), b"\x1b[27;3;56~");
}

#[test]
fn fixterm_awkward_letters() {
    check(typed(Key::KeyI, Mods::CTRL, "i"), OFF, b"\x1b[105;5u");
    check(typed(Key::KeyM, Mods::CTRL, "m"), OFF, b"\x1b[109;5u");
    check(typed(Key::BracketLeft, Mods::CTRL, "["), OFF, b"\x1b[91;5u");
    let at = KeyEvent {
        mods: Mods::CTRL | Mods::SHIFT,
        text: kt("@"),
        unshifted: Some('2'),
        ..KeyEvent::new(Key::Digit2)
    };
    check(at, OFF, b"\x1b[64;5u");
}

#[test]
fn ctrl_shift_letter_ascii() {
    let event = KeyEvent {
        mods: Mods::CTRL | Mods::SHIFT,
        text: kt("M"),
        unshifted: Some('m'),
        ..KeyEvent::new(Key::KeyM)
    };
    check(event, OFF, b"\x1b[109;6u");
}

#[test]
fn shift_function_key_uses_all_mods() {
    let event = KeyEvent {
        mods: Mods::SHIFT,
        consumed_mods: Mods::SHIFT,
        ..KeyEvent::new(Key::ArrowUp)
    };
    check(event, OFF, b"\x1b[1;2A");
}

#[test]
fn keypad_enter() {
    check(press(Key::NumpadEnter, NONE), OFF, b"\r");
}

#[test]
fn keypad_1() {
    check(typed(Key::Numpad1, NONE, "1"), OFF, b"1");
}

#[test]
fn keypad_1_with_modify_other_state_2() {
    let event = typed(Key::Numpad1, Mods::CTRL, "1");
    check(event, mok2(), b"1");
    let application = KeyModes {
        keypad_application: true,
        modify_other_keys_2: true,
        ..OFF
    };
    check(event, application, b"\x1bO5q");
}

#[test]
fn keypad_1_with_application_keypad() {
    let modes = KeyModes {
        keypad_application: true,
        ..OFF
    };
    check(typed(Key::Numpad1, NONE, "1"), modes, b"\x1bOq");
}

#[test]
fn keypad_1_with_application_keypad_and_numlock() {
    let modes = KeyModes {
        keypad_application: true,
        ..OFF
    };
    check(typed(Key::Numpad1, Mods::NUM_LOCK, "1"), modes, b"\x1bOq");
}

#[test]
fn keypad_1_with_application_keypad_and_numlock_ignore() {
    let modes = KeyModes {
        keypad_application: true,
        ignore_keypad_with_numlock: true,
        ..OFF
    };
    check(typed(Key::Numpad1, NONE, "1"), modes, b"1");
}

#[test]
fn f1() {
    let cases = [
        (Key::F1, &b"\x1b[1;5P"[..]),
        (Key::F2, b"\x1b[1;5Q"),
        (Key::F3, b"\x1b[13;5~"),
        (Key::F4, b"\x1b[1;5S"),
        (Key::F5, b"\x1b[15;5~"),
    ];
    for (key, want) in cases {
        check(press(key, Mods::CTRL), OFF, want);
    }
}

#[test]
fn f13_through_f25() {
    let cases = [
        (Key::F13, 25),
        (Key::F14, 26),
        (Key::F15, 28),
        (Key::F16, 29),
        (Key::F17, 31),
        (Key::F18, 32),
        (Key::F19, 33),
        (Key::F20, 34),
        (Key::F21, 42),
        (Key::F22, 43),
        (Key::F23, 44),
        (Key::F24, 45),
        (Key::F25, 46),
    ];
    for (key, code) in cases {
        check(press(key, NONE), OFF, format!("\x1b[{code}~").as_bytes());
        check(
            press(key, Mods::CTRL),
            mok2(),
            format!("\x1b[{code};5~").as_bytes(),
        );
    }
}

#[test]
fn help_and_context_menu() {
    for (key, code) in [(Key::Help, 28), (Key::ContextMenu, 29)] {
        check(press(key, NONE), OFF, format!("\x1b[{code}~").as_bytes());
        check(
            press(key, Mods::CTRL),
            mok2(),
            format!("\x1b[{code};5~").as_bytes(),
        );
    }
}

#[test]
fn left_shift_tab() {
    check(press(Key::Tab, Mods::SHIFT), OFF, b"\x1b[Z");
}

#[test]
fn right_shift_tab() {
    check(
        press(Key::Tab, Mods::SHIFT | Mods::SHIFT_SIDE),
        OFF,
        b"\x1b[Z",
    );
}

#[test]
fn hu_layout_ctrl_o_double_acute_sends_the_proper_codepoint() {
    let event = KeyEvent {
        mods: Mods::CTRL,
        text: kt("ő"),
        unshifted: Some('ő'),
        ..KeyEvent::new(Key::BracketLeft)
    };
    check(event, OFF, b"\x1b[337;5u");
}

#[test]
fn backspace_with_del_text_decbkm_reset() {
    assert!(KeyText::new("\x7f").is_err());
    let event = KeyEvent {
        unshifted: Some('\u{8}'),
        ..KeyEvent::new(Key::Backspace)
    };
    check(event, OFF, b"\x7f");
}

#[test]
fn backspace_with_del_text_decbkm_set() {
    let event = KeyEvent {
        unshifted: Some('\u{8}'),
        ..KeyEvent::new(Key::Backspace)
    };
    check(event, bs_mode(), b"\x08");
}
