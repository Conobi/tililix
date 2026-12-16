//! Hostile text, a control `unshifted`, the 544-byte bound, the exhaustive grid and the
//! global-state grep, all on the Kitty path.

mod input_kitty_support;
mod input_support;

use std::path::PathBuf;

use input_kitty_support::*;
use input_support::{cases, hostile_string};
use proptest::prelude::*;
use tililix_engine::input::{
    classify_typed_text, encode_key, Key, KeyAction, KeyError, KeyEvent, KeyText, Mods, TypedText,
    KEY_OUT_MAX, MAX_KEY_TEXT,
};

/// The keys whose rows are modifiers: the only ones a composing event may send.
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
fn the_unit_checker_accepts_what_the_kitty_path_may_send() {
    let good: [&[u8]; 9] = [
        b"",
        b"\r",
        b"\t",
        b"\x7f",
        b"a",
        "é日".as_bytes(),
        b"\x1b[A",
        b"\x1b[97;2:3;65u",
        b"\x1b[1114111:65::97;194:3;26085:26412u",
    ];
    for bytes in good {
        assert_eq!(kitty_unit_error(bytes), None, "{bytes:?}");
    }
}

#[test]
fn the_unit_checker_rejects_what_the_kitty_path_must_never_send() {
    let bad: [&[u8]; 8] = [
        b"\x1b",
        b"\x1b[",
        b"\x1b[97",
        b"\x1b[97;;;1u",
        b"\x1b[9a;1u",
        b"a\x1b[A",
        b"\xff\xfe",
        b"\x1b[97\x07u",
    ];
    for bytes in bad {
        assert!(kitty_unit_error(bytes).is_some(), "{bytes:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn classified_text_never_puts_a_control_byte_in_the_kitty_output(
        raw in hostile_string(),
        key_index in 0..Key::ALL.len(),
        mods_bits in 0u16..1024,
        consumed_bits in 0u16..1024,
        flags in 1u8..32,
        action in 0usize..3,
        is_composing in any::<bool>(),
        unshifted in proptest::option::of(any::<char>()),
    ) {
        let TypedText::Text(clean) = classify_typed_text(&raw) else {
            return Ok(());
        };
        let text = KeyText::new(&clean).expect("classified text is clean");
        let action = [KeyAction::Press, KeyAction::Repeat, KeyAction::Release][action];
        let event = KeyEvent {
            key: Key::ALL[key_index],
            action,
            mods: Mods::from_bits_truncate(mods_bits),
            consumed_mods: Mods::from_bits_truncate(consumed_bits),
            text,
            unshifted,
            composing: is_composing,
        };
        let live = action != KeyAction::Release && !is_composing;
        let result = encode_key(&event, &modes(flags));
        if live && clean.len() > MAX_KEY_TEXT {
            prop_assert_eq!(result, Err(KeyError::TextTooLong));
            return Ok(());
        }
        let bytes = result.expect("only a live over-long text fails");
        let out = bytes.as_slice();
        prop_assert!(out.len() <= KEY_OUT_MAX);
        prop_assert_eq!(kitty_unit_error(out), None);
        // Output that is not a sequence and not one of the three plain bytes is the text, whole.
        if !out.is_empty() && out[0] != 0x1b && !matches!(out, [b'\r'] | [b'\t'] | [0x7f]) {
            prop_assert_eq!(out, clean.as_bytes());
        }
    }
}

#[test]
fn a_control_unshifted_reads_as_none_on_the_kitty_path() {
    let controls: Vec<char> = (0u32..=0x1F)
        .chain(0x7F..=0x9F)
        .filter_map(char::from_u32)
        .collect();
    assert_eq!(controls.len(), 65);
    for key in [Key::KeyA, Key::Unidentified, Key::NumpadComma, Key::Enter] {
        for mods in [NONE, Mods::CTRL, Mods::SHIFT] {
            for flags in 1..=EVERYTHING {
                let unknown = run(flags, &case(key, mods, "", None));
                for c in &controls {
                    let event = case(key, mods, "", Some(*c));
                    assert_eq!(
                        run(flags, &event),
                        unknown,
                        "{key:?} {mods:?} {c:?} {flags:#07b}"
                    );
                }
            }
        }
    }
}

#[test]
fn text_over_128_bytes_is_refused_before_the_kitty_flow() {
    let over = "z".repeat(129);
    let straddle = format!("{}é", "z".repeat(127));
    let huge = "z".repeat(4 << 20);
    assert_eq!(straddle.len(), 129);
    let mut refused = Vec::new();
    for text in [&over, &straddle, &huge] {
        for action in [KeyAction::Press, KeyAction::Repeat] {
            refused.push(KeyEvent {
                action,
                ..case(Key::KeyA, NONE, text, Some('a'))
            });
        }
    }
    let exact = "z".repeat(128);
    let accepted = case(Key::KeyA, NONE, &exact, Some('a'));
    for flags in 1..=EVERYTHING {
        for event in &refused {
            assert_eq!(
                encode_key(event, &modes(flags)),
                Err(KeyError::TextTooLong),
                "flags {flags:#07b}: {} bytes",
                event.text.as_str().len()
            );
        }
        assert!(
            encode_key(&accepted, &modes(flags)).is_ok(),
            "flags {flags:#07b}"
        );
    }
}

#[test]
fn an_over_long_text_on_a_release_or_composing_event_never_fails() {
    let long = "z".repeat(4 << 20);
    for key in [
        Key::Enter,
        Key::KeyA,
        Key::Unidentified,
        Key::ShiftLeft,
        Key::ArrowUp,
    ] {
        let base = case(key, NONE, &long, Some('a'));
        let variants = [released(base), composing(base), composing(released(base))];
        for flags in 1..=EVERYTHING {
            for variant in variants {
                // The text is ignored: same bytes as the same event without it.
                let without = KeyEvent {
                    text: KeyText::EMPTY,
                    ..variant
                };
                let got = encode_key(&variant, &modes(flags)).expect("never fails");
                let want = encode_key(&without, &modes(flags)).expect("never fails");
                assert_eq!(got, want, "{key:?} {flags:#07b} {variant:?}");
            }
        }
    }
}

#[test]
fn kitty_output_fits_544_bytes_worst_case() {
    let ascii = "z".repeat(128);
    let two = "é".repeat(64);
    let three = format!("{}ab", "日".repeat(42));
    let four = "😀".repeat(32);
    let keys = [
        Key::KeyA,
        Key::Unidentified,
        Key::Enter,
        Key::ArrowUp,
        Key::F5,
    ];
    let unshifted = [None, Some('a'), Some('\u{10FFFF}')];
    let mut longest = 0usize;
    for text in [&ascii, &two, &three, &four] {
        assert_eq!(text.len(), 128);
        for flags in 0..=EVERYTHING {
            for bits in 0..64u16 {
                let mods = Mods::from_bits_truncate(bits);
                for key in keys {
                    for u in unshifted {
                        for action in [KeyAction::Press, KeyAction::Repeat, KeyAction::Release] {
                            let event = KeyEvent {
                                action,
                                ..case(key, mods, text, u)
                            };
                            let out = run(flags, &event);
                            assert!(out.len() <= 32 + 4 * 128, "{event:?}");
                            assert!(out.len() <= KEY_OUT_MAX, "{event:?}");
                            longest = longest.max(out.len());
                        }
                    }
                }
            }
        }
    }
    // The worst case is reached, so the bound is exercised and not merely never approached:
    // Shift+A with 128 ASCII bytes of three-digit scalars and every flag is
    // `ESC [ 97 : 122 ; 2` (10 bytes), `; 122` and 127 times `: 122` (512 bytes), `u`.
    let worst = run(EVERYTHING, &case(Key::KeyA, Mods::SHIFT, &ascii, Some('a')));
    assert_eq!(worst.len(), 523);
    assert!(longest >= 523, "longest output {longest}");
}

/// Number of events of the exhaustive grid: 176 keys x 16 binding sets x 4 lock sets x 31
/// flag sets x 3 actions x 2 composing x 3 `unshifted` classes x 6 text classes.
const GRID: usize = 176 * 16 * 4 * 31 * 3 * 2 * 3 * 6;

/// Walks every `stride`-th event of the grid; returns how many it checked.
fn walk_grid(stride: usize) -> u64 {
    let texts = [
        String::new(),
        "a".to_owned(),
        "z".repeat(128),
        "é".to_owned(),
        "日".to_owned(),
        "😀".to_owned(),
    ];
    let unshifted = [None, Some('a'), Some('é')];
    let actions = [KeyAction::Press, KeyAction::Repeat, KeyAction::Release];
    let mut checked = 0u64;
    let mut index = 0usize;
    while index < GRID {
        let mut rest = index;
        let mut digit = |base: usize| {
            let d = rest % base;
            rest /= base;
            d
        };
        let key = Key::ALL[digit(Key::ALL.len())];
        let binding = digit(16) as u16;
        let locks = digit(4) as u16;
        let flags = 1 + digit(31) as u8;
        let action = actions[digit(3)];
        let is_composing = digit(2) == 1;
        let scalar = unshifted[digit(3)];
        let text = &texts[digit(texts.len())];
        let event = KeyEvent {
            action,
            composing: is_composing,
            ..case(
                key,
                Mods::from_bits_truncate(binding | (locks << 4)),
                text,
                scalar,
            )
        };
        check_laws(&event, flags);
        checked += 1;
        index += stride;
    }
    checked
}

/// What must hold of every output, written from the protocol and not from the encoder.
fn check_laws(event: &KeyEvent<'_>, flags: u8) {
    let out = run(flags, event);
    let ctx = format!("flags {flags:#07b}: {event:?} -> {out:?}");
    let text = event.text.as_str();
    let released = event.action == KeyAction::Release;
    assert_eq!(kitty_unit_error(&out), None, "{ctx}");
    assert!(out.len() <= 32 + 4 * text.len(), "{ctx}");
    // A release is answered only with report-events, and Enter, Tab and Backspace also need report-all.
    if released && flags & EV == 0 {
        assert!(out.is_empty(), "{ctx}");
    }
    if released && flags & ALL == 0 && matches!(event.key, Key::Enter | Key::Tab | Key::Backspace) {
        assert!(out.is_empty(), "{ctx}");
    }
    // A composition sends only modifier keys, and only under report-all.
    if event.composing && flags & ALL == 0 {
        assert!(out.is_empty(), "{ctx}");
    }
    if event.composing && !out.is_empty() {
        assert!(MODIFIER_KEYS.contains(&event.key), "{ctx}");
    }
    // Associated text needs its flag, no ctrl, alt or super, and no release.
    let blocked = event.mods.contains(Mods::CTRL)
        || event.mods.contains(Mods::ALT)
        || event.mods.contains(Mods::SUPER);
    if out.first() == Some(&0x1b) && (flags & ASC == 0 || blocked || released) {
        assert!(semicolons(&out) <= 1, "{ctx}");
    }
    // Anything that is not a sequence and not a plain byte is the text, whole.
    if !out.is_empty() && out[0] != 0x1b && !matches!(out.as_slice(), [b'\r'] | [b'\t'] | [0x7f]) {
        assert_eq!(out, text.as_bytes(), "{ctx}");
    }
}

#[test]
fn kitty_grid_every_output_is_one_known_unit_and_bounded_fast_subset() {
    let checked = walk_grid(997);
    assert!(checked > 37_000, "{checked}");
}

#[test]
#[ignore = "37.7 million encodes: run in release"]
fn kitty_grid_every_output_is_one_known_unit_and_bounded() {
    let checked = walk_grid(1);
    assert_eq!(checked, 37_711_872);
}

#[test]
fn engine_has_no_global_mutable_state_in_the_kitty_path() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/input/kitty_keys");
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
    for entry in std::fs::read_dir(&dir).expect("the kitty_keys directory") {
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
    assert_eq!(files, 4, "mod, entries, sequence, encode");
}
