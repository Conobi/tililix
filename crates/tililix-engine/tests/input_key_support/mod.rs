//! Helpers for the legacy key tests: event builders, an independent modifier-parameter
//! formula, mode vectors and the checker that every output is one complete unit.

#![allow(dead_code)]

use tililix_engine::input::{encode_key, Key, KeyEvent, KeyModes, KeyText, KittyFlags, Mods};

/// No modifiers.
pub const NONE: Mods = Mods::from_bits_truncate(0);

/// The union of `list`.
pub fn mods(list: &[Mods]) -> Mods {
    list.iter().fold(NONE, |acc, m| acc | *m)
}

/// The 16 binding modifier sets (shift 1, ctrl 2, alt 4, super 8).
pub fn binding_sets() -> Vec<Mods> {
    (0..16u16).map(Mods::from_bits_truncate).collect()
}

/// xterm's modifier parameter, written from the named modifiers, not from the engine's code.
pub fn param(m: Mods) -> u8 {
    1 + u8::from(m.contains(Mods::SHIFT))
        + 2 * u8::from(m.contains(Mods::ALT))
        + 4 * u8::from(m.contains(Mods::CTRL))
        + 8 * u8::from(m.contains(Mods::SUPER))
}

/// Text without control scalars; a typo in a test panics here.
pub fn kt(text: &str) -> KeyText<'_> {
    KeyText::new(text).expect("test text has no control scalar")
}

/// A press of `key` with `mods` and no text.
pub fn press(key: Key, mods: Mods) -> KeyEvent<'static> {
    KeyEvent {
        mods,
        ..KeyEvent::new(key)
    }
}

/// A press of `key` with `mods` and `text`.
pub fn typed(key: Key, mods: Mods, text: &str) -> KeyEvent<'_> {
    KeyEvent {
        mods,
        text: kt(text),
        ..KeyEvent::new(key)
    }
}

/// The bytes `event` encodes to; panics on an error.
pub fn out(event: &KeyEvent<'_>, modes: &KeyModes) -> Vec<u8> {
    encode_key(event, modes)
        .expect("within the text limit")
        .as_slice()
        .to_vec()
}

/// One of the 64 vectors of the six boolean modes (Kitty off): bit 0 DECCKM, 1 keypad
/// application, 2 DECBKM, 3 mode 1035, 4 mode 1036, 5 modifyOtherKeys state 2.
pub fn modes_from(bits: u8) -> KeyModes {
    KeyModes {
        cursor_keys_application: bits & 1 != 0,
        keypad_application: bits & 2 != 0,
        backarrow_sends_bs: bits & 4 != 0,
        ignore_keypad_with_numlock: bits & 8 != 0,
        alt_sends_escape_prefix: bits & 16 != 0,
        modify_other_keys_2: bits & 32 != 0,
        kitty: KittyFlags::DISABLED,
    }
}

/// `None` when `out` is one complete unit the legacy path may send, else why not.
///
/// The units are: nothing or one byte of any value (table, `ctrl_seq`, a lone ESC); ESC plus
/// exactly one byte or one scalar (the Meta pair, including the seven introducers `[ ] P X ^ _
/// O`, which look like a sequence start but are xterm's own ambiguity); one complete CSI or
/// SS3 sequence; text with no control scalar.
pub fn unit_error(out: &[u8]) -> Option<String> {
    match out {
        [] | [_] => None,
        [0x1b, rest @ ..] => {
            if rest.len() == 1 {
                return None;
            }
            if let Ok(s) = std::str::from_utf8(rest) {
                if s.chars().count() == 1 {
                    return None;
                }
            }
            complete_sequence(rest).err()
        }
        text => match std::str::from_utf8(text) {
            Ok(s) if s.chars().all(|c| !c.is_control()) => None,
            _ => Some(format!("not text without controls: {text:?}")),
        },
    }
}

fn complete_sequence(rest: &[u8]) -> Result<(), String> {
    match rest {
        [b'[', body @ ..] => {
            let params = body
                .iter()
                .take_while(|b| (0x30..=0x3F).contains(*b))
                .count();
            let inter = body[params..]
                .iter()
                .take_while(|b| (0x20..=0x2F).contains(*b))
                .count();
            match &body[params + inter..] {
                [last] if (0x40..=0x7E).contains(last) => Ok(()),
                other => Err(format!("CSI without one final byte: {rest:?} ({other:?})")),
            }
        }
        // SS3, with the optional modifier digits of a modified keypad key (`ESC O 2 p`).
        [b'O', body @ ..] => {
            let params = body
                .iter()
                .take_while(|b| (0x30..=0x3F).contains(*b))
                .count();
            match &body[params..] {
                [last] if (0x40..=0x7E).contains(last) => Ok(()),
                other => Err(format!("SS3 without one final byte: {rest:?} ({other:?})")),
            }
        }
        _ => Err(format!(
            "ESC then neither a complete sequence nor a Meta pair: {rest:?}"
        )),
    }
}
