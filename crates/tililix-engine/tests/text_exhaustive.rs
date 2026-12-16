//! Typed-text classification and key encoding: every scalar alone, and every string up to three
//! scalars over an alphabet with one member per class.

use tililix_engine::input::{
    classify_typed_text, encode_key, Key, KeyAction, KeyEvent, KeyModes, KeyText, KittyFlags, Mods,
    TypedText,
};

const ALPHABET: [char; 12] = [
    '\0', '\t', '\n', '\r', '\u{1b}', '\u{7f}', '\u{80}', '\u{9f}', '\u{a0}', 'a', 'é', '😀',
];

fn check(raw: &str) {
    let has_newline = raw.chars().any(|c| matches!(c, '\n' | '\r' | '\t'));
    let has_control = raw.chars().any(|c| c.is_control());
    match classify_typed_text(raw) {
        TypedText::Paste => assert!(has_newline, "{raw:?}"),
        TypedText::Text(text) => {
            assert!(!has_newline, "{raw:?}");
            assert!(!text.chars().any(|c| c.is_control()), "{raw:?}");
            if !has_control {
                assert_eq!(&*text, raw);
            }
            let kept: String = raw.chars().filter(|c| !c.is_control()).collect();
            assert_eq!(&*text, kept, "{raw:?}: kept in order");
            assert!(
                matches!(classify_typed_text(&text), TypedText::Text(again) if *again == *text)
            );
        }
    }
    match KeyText::new(raw) {
        Ok(text) => {
            assert_eq!(text.as_str(), raw);
            assert!(!has_control, "{raw:?}");
        }
        Err(_) => assert!(has_control, "{raw:?}"),
    }
}

#[test]
fn every_scalar_alone_is_classified_totally() {
    for c in (0..=char::MAX as u32).filter_map(char::from_u32) {
        check(c.encode_utf8(&mut [0; 4]));
    }
}

#[test]
fn short_strings_over_the_class_alphabet_are_classified_totally() {
    check("");
    for &a in &ALPHABET {
        for &b in &ALPHABET {
            for &c in &ALPHABET {
                check(&[a, b, c].iter().collect::<String>());
                check(&[a, b].iter().collect::<String>());
            }
        }
    }
}

#[test]
fn encoding_text_events_never_fails_or_sends_a_c1_scalar() {
    let texts = ["", "a", "é", "€", "😀"];
    let keys = [Key::KeyA, Key::Enter, Key::ArrowUp, Key::F5];
    for key in keys {
        for text in texts {
            for unshifted in [None, Some('a'), Some('é')] {
                for mods in 0..=0x3F_u16 {
                    for flags in 0..64_u8 {
                        let modes = KeyModes {
                            cursor_keys_application: flags & 1 != 0,
                            keypad_application: flags & 2 != 0,
                            backarrow_sends_bs: flags & 4 != 0,
                            ignore_keypad_with_numlock: flags & 8 != 0,
                            alt_sends_escape_prefix: flags & 16 != 0,
                            modify_other_keys_2: flags & 32 != 0,
                            kitty: KittyFlags::DISABLED,
                        };
                        let event = KeyEvent {
                            mods: Mods::from_bits_truncate(mods),
                            text: KeyText::new(text).expect("clean text"),
                            unshifted,
                            action: KeyAction::Press,
                            ..KeyEvent::new(key)
                        };
                        let out = encode_key(&event, &modes).expect("never fails");
                        assert!(out.len() <= 128);
                        let bytes = out.as_slice();
                        assert!(!bytes
                            .windows(2)
                            .any(|w| w[0] == 0xC2 && (0x80..=0x9F).contains(&w[1])));
                    }
                }
            }
        }
    }
}

#[test]
fn a_paste_is_framed_and_never_carries_an_escape_for_every_scalar() {
    use tililix_engine::input::paste::encode;
    let mut texts: Vec<String> = (0..=char::MAX as u32)
        .filter_map(char::from_u32)
        .map(String::from)
        .collect();
    texts.push(String::new());
    for text in &texts {
        let out = encode(text, true);
        assert!(out.len() >= 12 && out.len() <= text.len() + 12, "{text:?}");
        assert_eq!(&out[..6], b"\x1b[200~");
        assert_eq!(&out[out.len() - 6..], b"\x1b[201~");
        assert!(!out[6..out.len() - 6].contains(&0x1B), "{text:?}");
        let plain = encode(text, false);
        assert!(plain.len() <= text.len());
        assert!(
            !plain.contains(&0x1B) && !plain.contains(&b'\n'),
            "{text:?}"
        );
    }
}

#[test]
fn alternate_scroll_is_one_key_per_line_up_to_the_cap() {
    use tililix_engine::input::mouse::MAX_ALT_SCROLL_KEYS;
    use tililix_engine::input::{alternate_scroll, AltScrollModes};
    let counts = (-300..=300).chain([i32::MIN, i32::MIN + 1, i32::MAX, i32::MAX - 1]);
    for lines in counts {
        for application in [false, true] {
            let modes = AltScrollModes {
                alternate_screen: true,
                mouse_tracking: false,
                alternate_scroll: true,
                cursor_keys_application: application,
            };
            let out = alternate_scroll(lines, modes)
                .expect("the alternate screen with scroll on applies");
            let bytes = out.as_slice();
            assert_eq!(bytes.len() % 3, 0);
            assert!(bytes.len() <= MAX_ALT_SCROLL_KEYS * 3);
            assert_eq!(
                bytes.len() / 3,
                (lines.unsigned_abs() as usize).min(MAX_ALT_SCROLL_KEYS)
            );
            for key in bytes.chunks(3) {
                assert_eq!(key[0], 0x1B);
                assert_eq!(key[1], if application { b'O' } else { b'[' });
                assert_eq!(key[2] == b'A', lines < 0);
            }
        }
    }
}
