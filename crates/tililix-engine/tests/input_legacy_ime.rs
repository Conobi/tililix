//! Input-method rules, the text limit, release, composing, repeat and consumed modifiers.

mod input_key_support;

use input_key_support::*;
use tililix_engine::input::{
    encode_key, Key, KeyAction, KeyError, KeyEvent, KeyModes, KittyFlags, Mods,
};

const OFF: KeyModes = KeyModes::ALL_OFF;
const DEFAULT: KeyModes = KeyModes::TERMINAL_DEFAULT;

fn mok2() -> KeyModes {
    KeyModes {
        modify_other_keys_2: true,
        ..DEFAULT
    }
}

#[test]
fn backspace_with_text_emits_nothing() {
    for m in binding_sets() {
        for bits in [0u8, 4, 16, 32, 63] {
            let event = typed(Key::Backspace, m, "a");
            assert_eq!(out(&event, &modes_from(bits)), b"", "{m:?} {bits}");
        }
    }
}

#[test]
fn enter_with_text_continues_the_flow() {
    assert_eq!(out(&typed(Key::Enter, NONE, "x"), &DEFAULT), b"x");
    assert_eq!(
        out(&typed(Key::Enter, NONE, "日本"), &DEFAULT),
        "日本".as_bytes()
    );
    assert_eq!(out(&typed(Key::Enter, Mods::ALT, "x"), &DEFAULT), b"\x1bx");
    assert_eq!(out(&typed(Key::Enter, Mods::ALT, "x"), &OFF), b"x");
    assert_eq!(out(&typed(Key::Enter, Mods::ALT, "ab"), &DEFAULT), b"ab");
    assert_eq!(
        out(&typed(Key::Enter, Mods::ALT, "a"), &mok2()),
        b"\x1b[27;3;97~"
    );
}

#[test]
fn escape_with_text_continues_the_flow() {
    assert_eq!(out(&typed(Key::Escape, NONE, "x"), &DEFAULT), b"x");
    assert_eq!(out(&typed(Key::Escape, Mods::ALT, "x"), &DEFAULT), b"\x1bx");
    assert_eq!(out(&typed(Key::Escape, Mods::ALT, "x"), &OFF), b"x");
    assert_eq!(
        out(&typed(Key::Escape, Mods::ALT, "a"), &mok2()),
        b"\x1b[27;3;97~"
    );
}

#[test]
fn tab_and_arrow_keys_ignore_committed_text() {
    assert_eq!(out(&typed(Key::Tab, NONE, "x"), &DEFAULT), b"\t");
    assert_eq!(out(&typed(Key::ArrowUp, NONE, "x"), &DEFAULT), b"\x1b[A");
    assert_eq!(out(&typed(Key::F5, NONE, "x"), &DEFAULT), b"\x1b[15~");
}

#[test]
fn a_text_only_event_writes_its_text() {
    assert_eq!(
        out(&typed(Key::Unidentified, NONE, "héllo 日本 😀"), &DEFAULT),
        "héllo 日本 😀".as_bytes()
    );
    assert_eq!(out(&press(Key::Unidentified, NONE), &DEFAULT), b"");
}

#[test]
fn composing_events_send_nothing_whatever_the_key() {
    for key in Key::ALL {
        for bits in [0u8, 63] {
            let event = KeyEvent {
                composing: true,
                mods: Mods::CTRL,
                text: kt("x"),
                ..KeyEvent::new(key)
            };
            assert!(out(&event, &modes_from(bits)).is_empty(), "{key:?} {bits}");
        }
    }
}

#[test]
fn releases_send_nothing_in_the_legacy_path() {
    for key in Key::ALL {
        for m in [NONE, Mods::CTRL, Mods::ALT | Mods::SHIFT] {
            let event = KeyEvent {
                action: KeyAction::Release,
                mods: m,
                text: kt("a"),
                ..KeyEvent::new(key)
            };
            assert!(out(&event, &DEFAULT).is_empty(), "{key:?} {m:?}");
        }
    }
}

#[test]
fn a_repeat_sends_what_a_press_sends() {
    for key in Key::ALL {
        for m in [NONE, Mods::CTRL, Mods::ALT | Mods::SHIFT] {
            for text in ["", "a"] {
                for bits in [0u8, 63] {
                    let press_event = typed(key, m, text);
                    let repeat = KeyEvent {
                        action: KeyAction::Repeat,
                        ..press_event
                    };
                    let modes = modes_from(bits);
                    assert_eq!(out(&repeat, &modes), out(&press_event, &modes), "{key:?}");
                }
            }
        }
    }
}

#[test]
fn text_too_long_is_a_function_of_action_composing_len() {
    let s128 = "a".repeat(128);
    let s129 = "a".repeat(129);
    let wide_128 = "é".repeat(64);
    let wide_129 = format!("{wide_128}a");
    let kitty = KittyFlags::DISAMBIGUATE | KittyFlags::REPORT_ALL;
    for key in [
        Key::Unidentified,
        Key::ArrowUp,
        Key::Enter,
        Key::KeyA,
        Key::Backspace,
    ] {
        for bits in [0u8, 63] {
            for flags in [KittyFlags::DISABLED, kitty] {
                let modes = KeyModes {
                    kitty: flags,
                    ..modes_from(bits)
                };
                for action in [KeyAction::Press, KeyAction::Repeat] {
                    let base = KeyEvent {
                        action,
                        ..KeyEvent::new(key)
                    };
                    for long in [&s129, &wide_129] {
                        let event = KeyEvent {
                            text: kt(long),
                            ..base
                        };
                        assert_eq!(encode_key(&event, &modes), Err(KeyError::TextTooLong));
                    }
                    for fits in [&s128, &wide_128] {
                        let event = KeyEvent {
                            text: kt(fits),
                            ..base
                        };
                        assert!(encode_key(&event, &modes).is_ok(), "{key:?} {action:?}");
                    }
                }
                for (action, composing) in [
                    (KeyAction::Release, false),
                    (KeyAction::Press, true),
                    (KeyAction::Repeat, true),
                    (KeyAction::Release, true),
                ] {
                    let event = KeyEvent {
                        action,
                        composing,
                        text: kt(&s129),
                        ..KeyEvent::new(key)
                    };
                    assert!(
                        encode_key(&event, &modes).is_ok(),
                        "{key:?} {action:?} composing {composing}"
                    );
                }
            }
        }
    }
}

/// The refusal of an oversized text and the empty release. The API gives one error and
/// no reason, so a linear scan could not be told apart from a length check here; the
/// test does not claim constant time.
#[test]
fn a_four_mebibyte_text_is_refused() {
    let huge = "a".repeat(4 << 20);
    let event = typed(Key::Unidentified, NONE, &huge);
    assert_eq!(encode_key(&event, &DEFAULT), Err(KeyError::TextTooLong));
    let release = KeyEvent {
        action: KeyAction::Release,
        ..event
    };
    assert!(encode_key(&release, &DEFAULT).unwrap().is_empty());
}

#[test]
fn consumed_alt_drops_the_meta_prefix() {
    let event = KeyEvent {
        mods: Mods::ALT,
        consumed_mods: Mods::ALT,
        text: kt("å"),
        ..KeyEvent::new(Key::KeyA)
    };
    assert_eq!(out(&event, &DEFAULT), "å".as_bytes());
    let ctrl = KeyEvent {
        mods: Mods::CTRL | Mods::ALT,
        consumed_mods: Mods::ALT,
        text: kt("c"),
        ..KeyEvent::new(Key::KeyC)
    };
    assert_eq!(out(&ctrl, &DEFAULT), b"\x03");
}

#[test]
fn alt_not_consumed_keeps_the_meta_prefix() {
    let event = KeyEvent {
        mods: Mods::ALT,
        consumed_mods: NONE,
        text: kt("å"),
        ..KeyEvent::new(Key::KeyA)
    };
    assert_eq!(out(&event, &DEFAULT), "\x1bå".as_bytes());
}

#[test]
fn consumed_mods_without_text_are_ignored() {
    let event = KeyEvent {
        mods: Mods::ALT,
        consumed_mods: Mods::ALT,
        unshifted: Some('a'),
        ..KeyEvent::new(Key::KeyA)
    };
    assert_eq!(out(&event, &DEFAULT), b"\x1ba");
}
