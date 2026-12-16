//! Helpers for the Kitty key tests: flag constants, event builders, an independent
//! modifier-parameter formula and the checker that every output is one known unit.

#![allow(dead_code)]

use tililix_engine::input::{
    encode_key, Key, KeyAction, KeyEvent, KeyModes, KeyText, KittyFlags, Mods,
};

/// Kitty flag bits, as the protocol numbers them.
pub const D: u8 = 1; // disambiguate
pub const EV: u8 = 2; // report event types
pub const ALT: u8 = 4; // report alternate keys
pub const ALL: u8 = 8; // report all keys as escape codes
pub const ASC: u8 = 16; // report associated text
pub const EVERYTHING: u8 = 31;

/// No modifiers.
pub const NONE: Mods = Mods::from_bits_truncate(0);

/// Text without control scalars; a typo in a test panics here.
pub fn kt(text: &str) -> KeyText<'_> {
    KeyText::new(text).expect("test text has no control scalar")
}

/// Everything off except the Kitty flags.
pub fn modes(flags: u8) -> KeyModes {
    KeyModes {
        kitty: KittyFlags::from_bits_truncate(flags),
        ..KeyModes::ALL_OFF
    }
}

/// A press of `key`, no modifiers, no text.
pub fn press(key: Key) -> KeyEvent<'static> {
    KeyEvent::new(key)
}

/// A press of `key` with `mods`, `text` and the unshifted character.
pub fn case<'a>(key: Key, mods: Mods, text: &'a str, unshifted: Option<char>) -> KeyEvent<'a> {
    KeyEvent {
        mods,
        text: kt(text),
        unshifted,
        ..KeyEvent::new(key)
    }
}

/// `event` as a release.
pub fn released(event: KeyEvent<'_>) -> KeyEvent<'_> {
    KeyEvent {
        action: KeyAction::Release,
        ..event
    }
}

/// `event` as an auto-repeat.
pub fn repeated(event: KeyEvent<'_>) -> KeyEvent<'_> {
    KeyEvent {
        action: KeyAction::Repeat,
        ..event
    }
}

/// `event` inside an input-method composition.
pub fn composing(event: KeyEvent<'_>) -> KeyEvent<'_> {
    KeyEvent {
        composing: true,
        ..event
    }
}

/// The bytes `event` encodes to under `flags` (every other mode off); panics on an error.
pub fn run(flags: u8, event: &KeyEvent<'_>) -> Vec<u8> {
    encode_key(event, &modes(flags))
        .expect("within the text limit")
        .as_slice()
        .to_vec()
}

/// The protocol's modifier parameter, written from the named modifiers and not from the
/// engine's code: 1 plus shift 1, alt 2, ctrl 4, super 8, caps lock 64, num lock 128.
pub fn param(m: Mods) -> u16 {
    1 + u16::from(m.contains(Mods::SHIFT))
        + 2 * u16::from(m.contains(Mods::ALT))
        + 4 * u16::from(m.contains(Mods::CTRL))
        + 8 * u16::from(m.contains(Mods::SUPER))
        + 64 * u16::from(m.contains(Mods::CAPS_LOCK))
        + 128 * u16::from(m.contains(Mods::NUM_LOCK))
}

/// How many `;` an output holds.
pub fn semicolons(out: &[u8]) -> usize {
    out.iter().filter(|b| **b == b';').count()
}

/// `None` when `out` is one unit the Kitty path may send, else why not.
///
/// The units are: nothing; one of the three plain bytes (CR, Tab, DEL); text with no control
/// scalar; one CSI sequence whose parameter bytes are digits, `;` and `:` only (at most two
/// `;`) and whose last byte is a letter or `~`. An ESC anywhere else, or any other control
/// byte, is an error.
pub fn kitty_unit_error(out: &[u8]) -> Option<String> {
    match out {
        [] | [b'\r'] | [b'\t'] | [0x7f] => None,
        [0x1b, b'[', body @ ..] => {
            let Some((last, params)) = body.split_last() else {
                return Some("ESC [ with no final byte".to_owned());
            };
            if !(last.is_ascii_alphabetic() || *last == b'~') {
                return Some(format!(
                    "final byte {last:#x} is not a letter or ~: {out:?}"
                ));
            }
            if let Some(bad) = params
                .iter()
                .find(|b| !(b.is_ascii_digit() || **b == b';' || **b == b':'))
            {
                return Some(format!(
                    "parameter byte {bad:#x} is not a digit, ; or :: {out:?}"
                ));
            }
            (semicolons(out) > 2).then(|| format!("more than two fields: {out:?}"))
        }
        other => match std::str::from_utf8(other) {
            Ok(text) if text.chars().all(|c| !c.is_control()) => None,
            _ => Some(format!(
                "neither a unit nor text without controls: {other:?}"
            )),
        },
    }
}
