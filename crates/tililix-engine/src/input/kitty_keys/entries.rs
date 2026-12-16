//! The Kitty keyboard protocol's functional-key table, transcribed from libghostty's
//! `kitty.zig` (itself from foot's `kitty-keymap.h`).
//!
//! A row maps a key to the number and final byte the protocol sends for it. Keys without a
//! row (letters, digits, punctuation) use their unshifted scalar as the number, with final
//! byte `u`.

use crate::input::Key;

/// One functional key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct KittyEntry {
    pub(crate) key: Key,
    /// The first parameter: the key's number, or `1` for the keys whose final byte names them.
    pub(crate) code: u32,
    /// `u` and `~` write the full form; any other byte writes the short `CSI 1 ; mods final`.
    pub(crate) final_byte: u8,
    /// Shift, control, alt, meta, Caps Lock and Num Lock: sent only under report-all.
    pub(crate) modifier: bool,
}

impl KittyEntry {
    /// The row of a key that has none: its unshifted scalar as a `u` sequence.
    pub(crate) const fn from_scalar(key: Key, scalar: char) -> KittyEntry {
        KittyEntry {
            key,
            code: scalar as u32,
            final_byte: b'u',
            modifier: false,
        }
    }
}

/// A non-modifier row.
const fn e(key: Key, code: u32, final_byte: u8) -> KittyEntry {
    KittyEntry {
        key,
        code,
        final_byte,
        modifier: false,
    }
}

/// A modifier row.
const fn m(key: Key, code: u32, final_byte: u8) -> KittyEntry {
    KittyEntry {
        key,
        code,
        final_byte,
        modifier: true,
    }
}

const ROWS: [KittyEntry; 81] = [
    e(Key::Escape, 27, b'u'),
    e(Key::Enter, 13, b'u'),
    e(Key::Tab, 9, b'u'),
    e(Key::Backspace, 127, b'u'),
    e(Key::Insert, 2, b'~'),
    e(Key::Delete, 3, b'~'),
    e(Key::ArrowLeft, 1, b'D'),
    e(Key::ArrowRight, 1, b'C'),
    e(Key::ArrowUp, 1, b'A'),
    e(Key::ArrowDown, 1, b'B'),
    e(Key::PageUp, 5, b'~'),
    e(Key::PageDown, 6, b'~'),
    e(Key::Home, 1, b'H'),
    e(Key::End, 1, b'F'),
    m(Key::CapsLock, 57358, b'u'),
    e(Key::ScrollLock, 57359, b'u'),
    m(Key::NumLock, 57360, b'u'),
    e(Key::PrintScreen, 57361, b'u'),
    e(Key::Pause, 57362, b'u'),
    e(Key::F1, 1, b'P'),
    e(Key::F2, 1, b'Q'),
    e(Key::F3, 13, b'~'),
    e(Key::F4, 1, b'S'),
    e(Key::F5, 15, b'~'),
    e(Key::F6, 17, b'~'),
    e(Key::F7, 18, b'~'),
    e(Key::F8, 19, b'~'),
    e(Key::F9, 20, b'~'),
    e(Key::F10, 21, b'~'),
    e(Key::F11, 23, b'~'),
    e(Key::F12, 24, b'~'),
    e(Key::F13, 57376, b'u'),
    e(Key::F14, 57377, b'u'),
    e(Key::F15, 57378, b'u'),
    e(Key::F16, 57379, b'u'),
    e(Key::F17, 57380, b'u'),
    e(Key::F18, 57381, b'u'),
    e(Key::F19, 57382, b'u'),
    e(Key::F20, 57383, b'u'),
    e(Key::F21, 57384, b'u'),
    e(Key::F22, 57385, b'u'),
    e(Key::F23, 57386, b'u'),
    e(Key::F24, 57387, b'u'),
    e(Key::F25, 57388, b'u'),
    e(Key::Numpad0, 57399, b'u'),
    e(Key::Numpad1, 57400, b'u'),
    e(Key::Numpad2, 57401, b'u'),
    e(Key::Numpad3, 57402, b'u'),
    e(Key::Numpad4, 57403, b'u'),
    e(Key::Numpad5, 57404, b'u'),
    e(Key::Numpad6, 57405, b'u'),
    e(Key::Numpad7, 57406, b'u'),
    e(Key::Numpad8, 57407, b'u'),
    e(Key::Numpad9, 57408, b'u'),
    e(Key::NumpadDecimal, 57409, b'u'),
    e(Key::NumpadDivide, 57410, b'u'),
    e(Key::NumpadMultiply, 57411, b'u'),
    e(Key::NumpadSubtract, 57412, b'u'),
    e(Key::NumpadAdd, 57413, b'u'),
    e(Key::NumpadEnter, 57414, b'u'),
    e(Key::NumpadEqual, 57415, b'u'),
    e(Key::NumpadSeparator, 57416, b'u'),
    e(Key::NumpadLeft, 57417, b'u'),
    e(Key::NumpadRight, 57418, b'u'),
    e(Key::NumpadUp, 57419, b'u'),
    e(Key::NumpadDown, 57420, b'u'),
    e(Key::NumpadPageUp, 57421, b'u'),
    e(Key::NumpadPageDown, 57422, b'u'),
    e(Key::NumpadHome, 57423, b'u'),
    e(Key::NumpadEnd, 57424, b'u'),
    e(Key::NumpadInsert, 57425, b'u'),
    e(Key::NumpadDelete, 57426, b'u'),
    e(Key::NumpadBegin, 57427, b'u'),
    m(Key::ShiftLeft, 57441, b'u'),
    m(Key::ShiftRight, 57447, b'u'),
    m(Key::ControlLeft, 57442, b'u'),
    m(Key::ControlRight, 57448, b'u'),
    m(Key::MetaLeft, 57444, b'u'),
    m(Key::MetaRight, 57450, b'u'),
    m(Key::AltLeft, 57443, b'u'),
    m(Key::AltRight, 57449, b'u'),
];

/// Every functional key, in libghostty's order.
pub(crate) static KITTY_ENTRIES: &[KittyEntry] = &ROWS;

/// `INDEX[key as usize]` is 0 for a key without a row, else its row's position plus one.
static INDEX: [u8; Key::ALL.len()] = build_index();

/// Builds [`INDEX`] while compiling: a duplicate key or a position that does not fit is a
/// build error, so the lookup needs no check at run time.
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "const evaluation: an out-of-range index or an overflow here is a build error"
)]
const fn build_index() -> [u8; Key::ALL.len()] {
    let mut index = [0u8; Key::ALL.len()];
    let mut row = 0;
    while row < ROWS.len() {
        let slot = ROWS[row].key as usize;
        assert!(index[slot] == 0, "two Kitty rows for one key");
        index[slot] = (row + 1) as u8;
        row += 1;
    }
    index
}

/// The row of `key`, if the protocol names it.
pub(crate) fn entry_for(key: Key) -> Option<KittyEntry> {
    let slot = *INDEX.get(key as usize)?;
    let row = usize::from(slot).checked_sub(1)?;
    KITTY_ENTRIES.get(row).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const MODIFIER_KEYS: [Key; 10] = [
        Key::CapsLock,
        Key::NumLock,
        Key::ShiftLeft,
        Key::ShiftRight,
        Key::ControlLeft,
        Key::ControlRight,
        Key::AltLeft,
        Key::AltRight,
        Key::MetaLeft,
        Key::MetaRight,
    ];

    #[test]
    fn the_table_has_81_rows_and_each_key_appears_once() {
        assert_eq!(KITTY_ENTRIES.len(), 81);
        let mut seen = BTreeSet::new();
        for row in KITTY_ENTRIES {
            assert!(seen.insert(row.key as u16), "{:?} appears twice", row.key);
        }
    }

    #[test]
    fn a_key_has_an_entry_exactly_when_it_has_a_row() {
        for key in Key::ALL {
            let by_scan = KITTY_ENTRIES.iter().find(|row| row.key == key).copied();
            assert_eq!(entry_for(key), by_scan, "{key:?}");
        }
        assert_eq!(entry_for(Key::KeyA), None);
        assert_eq!(entry_for(Key::Unidentified), None);
        assert_eq!(entry_for(Key::Paste), None);
    }

    #[test]
    fn rows_follow_the_protocol_shape() {
        for row in KITTY_ENTRIES {
            match row.final_byte {
                b'u' => assert!(
                    matches!(row.code, 9 | 13 | 27 | 127) || (57344..=63743).contains(&row.code),
                    "{row:?}"
                ),
                b'~' => assert!(
                    matches!(
                        row.code,
                        2 | 3 | 5 | 6 | 13 | 15 | 17 | 18 | 19 | 20 | 21 | 23 | 24
                    ),
                    "{row:?}"
                ),
                b'A' | b'B' | b'C' | b'D' | b'F' | b'H' | b'P' | b'Q' | b'S' => {
                    assert_eq!(row.code, 1, "{row:?}");
                }
                other => panic!("final byte {other:#x} is not in the protocol: {row:?}"),
            }
        }
    }

    #[test]
    fn exactly_the_ten_modifier_rows_are_flagged() {
        let mut got: Vec<Key> = KITTY_ENTRIES
            .iter()
            .filter(|row| row.modifier)
            .map(|row| row.key)
            .collect();
        got.sort_by_key(|key| *key as u16);
        let mut want = MODIFIER_KEYS.to_vec();
        want.sort_by_key(|key| *key as u16);
        assert_eq!(got, want);
        // The row flag and `Key::is_modifier` differ on purpose: Caps Lock and Num Lock are
        // modifier rows (report-all only) but not modifier keys of the binding set.
        assert!(!Key::CapsLock.is_modifier());
        assert!(!Key::NumLock.is_modifier());
        assert!(Key::ShiftLeft.is_modifier());
    }

    #[test]
    fn the_modifier_codes_are_the_protocol_values() {
        let want = [
            (Key::ShiftLeft, 57441),
            (Key::ControlLeft, 57442),
            (Key::AltLeft, 57443),
            (Key::MetaLeft, 57444),
            (Key::ShiftRight, 57447),
            (Key::ControlRight, 57448),
            (Key::AltRight, 57449),
            (Key::MetaRight, 57450),
            (Key::CapsLock, 57358),
            (Key::NumLock, 57360),
        ];
        for (key, code) in want {
            let row = entry_for(key).expect("a modifier row");
            assert_eq!((row.code, row.final_byte), (code, b'u'), "{key:?}");
        }
    }

    #[test]
    fn a_scalar_row_is_a_u_sequence_for_the_scalar() {
        let row = KittyEntry::from_scalar(Key::KeyA, 'é');
        assert_eq!(
            (row.key, row.code, row.final_byte, row.modifier),
            (Key::KeyA, 233, b'u', false)
        );
        assert_eq!(
            KittyEntry::from_scalar(Key::Unidentified, '\u{10FFFF}').code,
            0x10FFFF
        );
    }

    /// `numpad_page_up` becomes `NumpadPageUp`, the variant's `Debug` name.
    fn camel(snake: &str) -> String {
        snake
            .split('_')
            .map(|part| {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                    None => String::new(),
                }
            })
            .collect()
    }

    #[test]
    fn the_table_equals_ghosttys_kitty_zig_row_for_row() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tililix-vt/ghostty/src/input/kitty.zig"
        );
        let source = std::fs::read_to_string(path).unwrap_or_else(|e| {
            panic!("{path}: {e} (run: git submodule update --init crates/tililix-vt/ghostty)")
        });
        let mut zig: Vec<(String, u32, u8, bool)> = Vec::new();
        for line in source.lines() {
            let Some(body) = line
                .trim()
                .strip_prefix(".{ .")
                .and_then(|rest| rest.strip_suffix(" },"))
            else {
                continue;
            };
            let fields: Vec<&str> = body.split(", ").collect();
            let &[name, code, final_byte, modifier] = fields.as_slice() else {
                continue;
            };
            let final_byte = final_byte.trim_matches('\'');
            assert_eq!(final_byte.len(), 1, "{line}");
            zig.push((
                camel(name),
                code.parse().expect("a number"),
                final_byte.as_bytes()[0],
                modifier == "true",
            ));
        }
        assert_eq!(zig.len(), KITTY_ENTRIES.len(), "rows found in kitty.zig");
        for (row, (name, code, final_byte, modifier)) in KITTY_ENTRIES.iter().zip(&zig) {
            assert_eq!(
                (
                    format!("{:?}", row.key),
                    row.code,
                    row.final_byte,
                    row.modifier
                ),
                (name.clone(), *code, *final_byte, *modifier)
            );
        }
    }
}
