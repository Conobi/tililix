//! The function-key table against formulas written independently of the engine's rows.

mod input_key_support;

use input_key_support::*;
use tililix_engine::input::{Key, KeyModes, Mods};

const OFF: KeyModes = KeyModes::ALL_OFF;

fn cursor_app() -> KeyModes {
    KeyModes {
        cursor_keys_application: true,
        ..OFF
    }
}

fn keypad_app() -> KeyModes {
    KeyModes {
        keypad_application: true,
        ..OFF
    }
}

fn expect(key: Key, m: Mods, modes: &KeyModes, want: &[u8]) {
    assert_eq!(out(&press(key, m), modes), want, "{key:?} {m:?} {modes:?}");
}

#[test]
fn cursor_keys_follow_decckm_and_modified_ones_always_use_csi() {
    let keys = [
        (Key::ArrowUp, 'A'),
        (Key::ArrowDown, 'B'),
        (Key::ArrowRight, 'C'),
        (Key::ArrowLeft, 'D'),
        (Key::Home, 'H'),
        (Key::End, 'F'),
        (Key::NumpadUp, 'A'),
        (Key::NumpadDown, 'B'),
        (Key::NumpadRight, 'C'),
        (Key::NumpadLeft, 'D'),
        (Key::NumpadBegin, 'E'),
        (Key::NumpadHome, 'H'),
        (Key::NumpadEnd, 'F'),
    ];
    for (key, last) in keys {
        expect(key, NONE, &OFF, format!("\x1b[{last}").as_bytes());
        expect(key, NONE, &cursor_app(), format!("\x1bO{last}").as_bytes());
        for m in binding_sets().into_iter().skip(1) {
            for modes in [OFF, cursor_app()] {
                let want = format!("\x1b[1;{}{last}", param(m));
                expect(key, m, &modes, want.as_bytes());
            }
        }
    }
}

#[test]
fn edit_keys_send_csi_tilde_with_the_modifier_parameter() {
    let keys = [
        (Key::Insert, 2),
        (Key::Delete, 3),
        (Key::PageUp, 5),
        (Key::PageDown, 6),
        (Key::Help, 28),
        (Key::ContextMenu, 29),
        (Key::NumpadInsert, 2),
        (Key::NumpadDelete, 3),
        (Key::NumpadPageUp, 5),
        (Key::NumpadPageDown, 6),
    ];
    for (key, code) in keys {
        expect(key, NONE, &OFF, format!("\x1b[{code}~").as_bytes());
        for m in binding_sets().into_iter().skip(1) {
            let want = format!("\x1b[{code};{}~", param(m));
            expect(key, m, &OFF, want.as_bytes());
        }
    }
}

#[test]
fn function_keys_f1_to_f25() {
    for m in binding_sets() {
        let p = param(m);
        let ss3 = [(Key::F1, 'P'), (Key::F2, 'Q'), (Key::F4, 'S')];
        for (key, last) in ss3 {
            let want = if m == NONE {
                format!("\x1bO{last}")
            } else {
                format!("\x1b[1;{p}{last}")
            };
            expect(key, m, &OFF, want.as_bytes());
        }
        let want = if m == NONE {
            "\x1bOR".to_owned()
        } else {
            format!("\x1b[13;{p}~")
        };
        expect(Key::F3, m, &OFF, want.as_bytes());
    }
    let tilde = [
        (Key::F5, 15),
        (Key::F6, 17),
        (Key::F7, 18),
        (Key::F8, 19),
        (Key::F9, 20),
        (Key::F10, 21),
        (Key::F11, 23),
        (Key::F12, 24),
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
    for (key, code) in tilde {
        for m in binding_sets() {
            let want = if m == NONE {
                format!("\x1b[{code}~")
            } else {
                format!("\x1b[{code};{}~", param(m))
            };
            expect(key, m, &OFF, want.as_bytes());
        }
    }
}

const KEYPAD: [(Key, char, &str); 16] = [
    (Key::Numpad0, 'p', "0"),
    (Key::Numpad1, 'q', "1"),
    (Key::Numpad2, 'r', "2"),
    (Key::Numpad3, 's', "3"),
    (Key::Numpad4, 't', "4"),
    (Key::Numpad5, 'u', "5"),
    (Key::Numpad6, 'v', "6"),
    (Key::Numpad7, 'w', "7"),
    (Key::Numpad8, 'x', "8"),
    (Key::Numpad9, 'y', "9"),
    (Key::NumpadDecimal, 'n', "."),
    (Key::NumpadDivide, 'o', "/"),
    (Key::NumpadMultiply, 'j', "*"),
    (Key::NumpadSubtract, 'm', "-"),
    (Key::NumpadAdd, 'k', "+"),
    (Key::NumpadEnter, 'M', "\r"),
];

#[test]
fn keypad_keys_in_numeric_mode_send_their_character_whatever_the_modifiers() {
    for (key, _, normal) in KEYPAD {
        for m in binding_sets() {
            expect(key, m, &OFF, normal.as_bytes());
        }
    }
}

#[test]
fn keypad_keys_in_application_mode_send_ss3() {
    for (key, last, _) in KEYPAD {
        expect(key, NONE, &keypad_app(), format!("\x1bO{last}").as_bytes());
        for m in binding_sets().into_iter().skip(1) {
            let want = format!("\x1bO{}{last}", param(m));
            expect(key, m, &keypad_app(), want.as_bytes());
        }
    }
}

#[test]
fn mode_1035_pins_the_keypad_to_numeric_mode() {
    let modes = KeyModes {
        keypad_application: true,
        ignore_keypad_with_numlock: true,
        ..OFF
    };
    for (key, _, normal) in KEYPAD {
        expect(key, NONE, &modes, normal.as_bytes());
        expect(key, Mods::CTRL, &modes, normal.as_bytes());
    }
}

#[test]
fn numpad_navigation_keys_equal_their_plain_twins() {
    let pairs = [
        (Key::NumpadUp, Key::ArrowUp),
        (Key::NumpadDown, Key::ArrowDown),
        (Key::NumpadRight, Key::ArrowRight),
        (Key::NumpadLeft, Key::ArrowLeft),
        (Key::NumpadHome, Key::Home),
        (Key::NumpadEnd, Key::End),
        (Key::NumpadInsert, Key::Insert),
        (Key::NumpadDelete, Key::Delete),
        (Key::NumpadPageUp, Key::PageUp),
        (Key::NumpadPageDown, Key::PageDown),
    ];
    for (numpad, plain) in pairs {
        for m in binding_sets() {
            for bits in 0..64u8 {
                let modes = modes_from(bits);
                assert_eq!(
                    out(&press(numpad, m), &modes),
                    out(&press(plain, m), &modes),
                    "{numpad:?} {m:?} {bits}"
                );
            }
        }
    }
}

fn backspace(m: Mods, bs_mode: bool, mok: bool) -> Vec<u8> {
    if m == NONE {
        return vec![if bs_mode { 0x08 } else { 0x7F }];
    }
    if m == Mods::CTRL {
        return vec![if bs_mode { 0x7F } else { 0x08 }];
    }
    if mok {
        return format!("\x1b[27;{};127~", param(m)).into_bytes();
    }
    let mut bytes = Vec::new();
    if m.contains(Mods::ALT) {
        bytes.push(0x1B);
    }
    bytes.push(if m.contains(Mods::CTRL) { 0x08 } else { 0x7F });
    bytes
}

#[test]
fn backspace_matrix() {
    for m in binding_sets() {
        for bs_mode in [false, true] {
            for mok in [false, true] {
                let modes = KeyModes {
                    backarrow_sends_bs: bs_mode,
                    modify_other_keys_2: mok,
                    ..OFF
                };
                expect(Key::Backspace, m, &modes, &backspace(m, bs_mode, mok));
            }
        }
    }
}

fn csi27(m: Mods, code: u8) -> Vec<u8> {
    format!("\x1b[27;{};{code}~", param(m)).into_bytes()
}

#[test]
fn tab_enter_escape_matrices() {
    for m in binding_sets() {
        for mok in [false, true] {
            let modes = KeyModes {
                modify_other_keys_2: mok,
                ..OFF
            };
            let tab = if m == NONE {
                b"\t".to_vec()
            } else if !mok && m == Mods::SHIFT {
                b"\x1b[Z".to_vec()
            } else if !mok && m == Mods::ALT {
                b"\x1b\t".to_vec()
            } else {
                csi27(m, 9)
            };
            expect(Key::Tab, m, &modes, &tab);
            let enter = if m == NONE {
                b"\r".to_vec()
            } else if !mok && m == Mods::ALT {
                b"\x1b\r".to_vec()
            } else {
                csi27(m, 13)
            };
            expect(Key::Enter, m, &modes, &enter);
            let escape = if m == NONE {
                b"\x1b".to_vec()
            } else if !mok && m == Mods::ALT {
                b"\x1b\x1b".to_vec()
            } else {
                csi27(m, 27)
            };
            expect(Key::Escape, m, &modes, &escape);
        }
    }
}

#[test]
fn modifier_and_media_keys_send_nothing_on_their_own() {
    let keys = [
        Key::Unidentified,
        Key::ShiftLeft,
        Key::ControlLeft,
        Key::AltRight,
        Key::MetaLeft,
        Key::CapsLock,
        Key::NumLock,
        Key::Fn,
        Key::AudioVolumeUp,
        Key::Eject,
        Key::Power,
        Key::Copy,
        Key::Paste,
        Key::PrintScreen,
        Key::Pause,
    ];
    for key in keys {
        for m in binding_sets() {
            for bits in 0..64u8 {
                expect(key, m, &modes_from(bits), b"");
            }
        }
    }
}
