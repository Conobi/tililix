//! Hostile text, control `unshifted`, the Meta pair, bounds, side and lock bits, the
//! exhaustive grid and the global-state grep.

mod input_key_support;
mod input_support;

use std::path::PathBuf;

use input_key_support::*;
use proptest::prelude::*;
use tililix_engine::input::{
    classify_typed_text, encode_key, Key, KeyError, KeyEvent, KeyModes, KeyText, Mods, TypedText,
    KEY_OUT_MAX, MAX_KEY_TEXT,
};

const OFF: KeyModes = KeyModes::ALL_OFF;
const DEFAULT: KeyModes = KeyModes::TERMINAL_DEFAULT;

#[test]
fn the_unit_checker_accepts_what_the_encoder_may_send() {
    let good: [&[u8]; 9] = [
        b"",
        b"\x7f",
        b"\x1b",
        b"\x1b[1;5A",
        b"\x1bOP",
        b"\x1b\x03",
        "\u{1b}é".as_bytes(),
        "é日".as_bytes(),
        b"\x1b[27;3;97~",
    ];
    for bytes in good {
        assert_eq!(unit_error(bytes), None, "{bytes:?}");
    }
}

#[test]
fn the_unit_checker_rejects_what_the_encoder_must_never_send() {
    let bad: [&[u8]; 5] = [b"\x1b[1;5", b"a\x1b", b"ab\x07", b"\x1b\x1b[A", b"\xff\xfe"];
    for bytes in bad {
        assert!(unit_error(bytes).is_some(), "{bytes:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(input_support::cases()))]

    #[test]
    fn classified_text_never_puts_a_control_byte_in_the_output(
        raw in input_support::hostile_string(),
        key_index in 0..Key::ALL.len(),
        mods_bits in 0u16..1024,
        consumed_bits in 0u16..1024,
        mode_bits in 0u8..64,
        unshifted in proptest::option::of(any::<char>()),
    ) {
        let TypedText::Text(clean) = classify_typed_text(&raw) else {
            return Ok(());
        };
        let text = KeyText::new(&clean).expect("classified text is clean");
        let event = KeyEvent {
            key: Key::ALL[key_index],
            mods: Mods::from_bits_truncate(mods_bits),
            consumed_mods: Mods::from_bits_truncate(consumed_bits),
            text,
            unshifted,
            ..KeyEvent::new(Key::Unidentified)
        };
        let result = encode_key(&event, &modes_from(mode_bits));
        if clean.len() > MAX_KEY_TEXT {
            prop_assert_eq!(result, Err(KeyError::TextTooLong));
            return Ok(());
        }
        let bytes = result.expect("within the limit");
        prop_assert!(bytes.len() <= KEY_OUT_MAX);
        prop_assert_eq!(unit_error(bytes.as_slice()), None);
    }
}

/// A control scalar as `unshifted` never puts ESC plus a control byte (or anything it
/// names) in the output. Two layers enforce it, the filter in `encode_key` and the
/// refusal in `push_meta_char`; this checks the outcome, each layer has its own test.
#[test]
fn a_control_unshifted_never_reaches_the_output() {
    let controls: Vec<char> = (0u32..=0x1F)
        .chain(0x7F..=0x9F)
        .filter_map(char::from_u32)
        .collect();
    assert_eq!(controls.len(), 65);
    for c in controls {
        // The Alt prefix of an unshifted character: nothing, not `ESC ESC`.
        let alt = KeyEvent {
            mods: Mods::ALT,
            unshifted: Some(c),
            ..KeyEvent::new(Key::KeyA)
        };
        assert_eq!(out(&alt, &DEFAULT), b"", "alt prefix {c:?}");
        // ctrl_seq's lower-casing never reads it.
        let caps = KeyEvent {
            mods: Mods::CTRL | Mods::CAPS_LOCK,
            text: kt("C"),
            unshifted: Some(c),
            ..KeyEvent::new(Key::Unidentified)
        };
        assert_eq!(out(&caps, &OFF), b"\x1b[67;5u", "ctrl_seq {c:?}");
        // fixterms: a control never equals the character, so shift is not sent.
        let shifted = KeyEvent {
            mods: Mods::CTRL | Mods::SHIFT,
            text: kt("A"),
            unshifted: Some(c),
            ..KeyEvent::new(Key::Unidentified)
        };
        assert_eq!(out(&shifted, &OFF), b"\x1b[97;5u", "fixterms {c:?}");
    }
}

#[test]
fn meta_pair_is_one_unit_for_all_seven_introducers() {
    for c in ['[', ']', 'P', 'X', '^', '_', 'O'] {
        let text = c.to_string();
        let event = typed(Key::Unidentified, Mods::ALT, &text);
        let bytes = out(&event, &DEFAULT);
        assert_eq!(bytes, [0x1B, c as u8], "{c}");
        assert_eq!(unit_error(&bytes), None, "{c}");
    }
}

#[test]
fn all_ten_mod_bits_set_every_key_is_bounded() {
    let all = Mods::from_bits_truncate(0xFFFF);
    assert_eq!(all.bits(), 0x03FF);
    for key in Key::ALL {
        for text in ["", "a", "é"] {
            for bits in [0u8, 63] {
                let event = KeyEvent {
                    mods: all,
                    consumed_mods: all,
                    text: kt(text),
                    unshifted: Some('a'),
                    ..KeyEvent::new(key)
                };
                let bytes = encode_key(&event, &modes_from(bits)).expect("short text");
                assert!(bytes.len() <= 128, "{key:?}");
                assert_eq!(unit_error(bytes.as_slice()), None, "{key:?} {text:?}");
            }
        }
    }
}

#[test]
fn side_bits_never_change_the_output() {
    let sides = [
        Mods::SHIFT_SIDE,
        Mods::CTRL_SIDE,
        Mods::ALT_SIDE,
        Mods::SUPER_SIDE,
    ];
    let modes = [OFF, DEFAULT, modes_from(63), modes_from(3)];
    for key in Key::ALL {
        for m in binding_sets() {
            for text in ["", "a"] {
                for mode in &modes {
                    let base = typed(key, m, text);
                    let want = out(&base, mode);
                    for mask in 1..16usize {
                        let extra = (0..4)
                            .filter(|i| mask & (1 << i) != 0)
                            .fold(NONE, |acc, i| acc | sides[i]);
                        let event = KeyEvent {
                            mods: m | extra,
                            ..base
                        };
                        assert_eq!(out(&event, mode), want, "{key:?} {m:?} {extra:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn lock_bits_never_change_the_legacy_output() {
    let modes = [OFF, DEFAULT, modes_from(63), modes_from(3)];
    for key in Key::ALL {
        for m in binding_sets() {
            for text in ["", "a"] {
                for mode in &modes {
                    let base = typed(key, m, text);
                    let want = out(&base, mode);
                    for locks in [
                        Mods::CAPS_LOCK,
                        Mods::NUM_LOCK,
                        Mods::CAPS_LOCK | Mods::NUM_LOCK,
                    ] {
                        let event = KeyEvent {
                            mods: m | locks,
                            ..base
                        };
                        assert_eq!(out(&event, mode), want, "{key:?} {m:?} {locks:?}");
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "4.9 million encodes: run in release (Task 14)"]
fn legacy_grid_every_output_is_one_complete_unit_and_bounded() {
    let texts = ["", "a", "A", "[", "é", "日", "😀", " ", "abc"];
    let unshifted = [None, Some('a'), Some('é')];
    let mut count = 0u64;
    for key in Key::ALL {
        for m in binding_sets() {
            for bits in 0..64u8 {
                let modes = modes_from(bits);
                for text in texts {
                    for u in unshifted {
                        let event = KeyEvent {
                            mods: m,
                            text: kt(text),
                            unshifted: u,
                            ..KeyEvent::new(key)
                        };
                        let bytes = encode_key(&event, &modes).expect("short text");
                        assert!(bytes.len() <= 128);
                        if let Some(why) = unit_error(bytes.as_slice()) {
                            panic!("{key:?} {m:?} modes {bits} {text:?} {u:?}: {why}");
                        }
                        count += 1;
                    }
                }
            }
        }
    }
    assert_eq!(count, 176 * 16 * 64 * 9 * 3);
}

#[test]
fn engine_has_no_global_mutable_state() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/input/legacy");
    let banned = [
        "static mut",
        "thread_local",
        "Atomic",
        "Mutex",
        "RwLock",
        "RefCell",
        "Cell<",
        "OnceLock",
        "OnceCell",
        "lazy_static",
        "unsafe",
    ];
    let mut files = 0;
    for entry in std::fs::read_dir(&dir).expect("the legacy directory") {
        let path = entry.expect("a directory entry").path();
        if path.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("a readable source file");
        files += 1;
        for word in banned {
            assert!(
                !source.contains(word),
                "{} contains `{word}`",
                path.display()
            );
        }
    }
    assert!(files >= 8, "only {files} files scanned");
}
