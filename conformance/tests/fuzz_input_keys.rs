//! Fuzz target for the whole key path: typed-text classification feeding `encode_key` under any
//! mode vector and any Kitty flag set (flag set 0 included, the legacy path). Under plain
//! `cargo test` it runs bolero's bounded loop.

use tililix_engine::input::{
    classify_typed_text, encode_key, Key, KeyAction, KeyEvent, KeyModes, KeyText, KittyFlags, Mods,
    TypedText, KEY_OUT_MAX, MAX_KEY_TEXT,
};

#[derive(Debug, bolero::TypeGenerator)]
struct Input {
    key: u8,
    mods: u16,
    consumed: u16,
    action: u8,
    composing: bool,
    unshifted: Option<char>,
    flags: u8,
    mode_bits: u8,
    text: String,
}

#[test]
fn the_key_path_is_total_and_bounded() {
    bolero::check!().with_type::<Input>().for_each(|input| {
        let TypedText::Text(clean) = classify_typed_text(&input.text) else {
            return;
        };
        let text = KeyText::new(&clean).expect("classified text has no control scalar");
        let action = match input.action % 3 {
            0 => KeyAction::Press,
            1 => KeyAction::Repeat,
            _ => KeyAction::Release,
        };
        let event = KeyEvent {
            key: Key::ALL[usize::from(input.key) % Key::ALL.len()],
            action,
            mods: Mods::from_bits_truncate(input.mods),
            consumed_mods: Mods::from_bits_truncate(input.consumed),
            text,
            unshifted: input.unshifted,
            composing: input.composing,
        };
        let bits = input.mode_bits;
        let modes = KeyModes {
            cursor_keys_application: bits & 1 != 0,
            keypad_application: bits & 2 != 0,
            backarrow_sends_bs: bits & 4 != 0,
            ignore_keypad_with_numlock: bits & 8 != 0,
            alt_sends_escape_prefix: bits & 16 != 0,
            modify_other_keys_2: bits & 32 != 0,
            kitty: KittyFlags::from_bits_truncate(input.flags & 31),
        };
        let live = action != KeyAction::Release && !input.composing;
        match encode_key(&event, &modes) {
            Ok(bytes) => {
                assert!(bytes.len() <= KEY_OUT_MAX, "{event:?}");
                if modes.kitty.is_empty() {
                    // The legacy path sends Ctrl+key as C0 bytes, so only its bound is checked.
                    assert!(bytes.len() <= MAX_KEY_TEXT, "{event:?}");
                } else {
                    // The Kitty path: no raw control byte besides ESC, CR, TAB and DEL ever
                    // leaves the encoder (text is printable, the rest is digits and `;` `:`).
                    assert!(
                        bytes.as_slice().iter().all(|b| {
                            (*b >= 0x20 && *b != 0x7F) || matches!(*b, 0x1B | b'\r' | b'\t' | 0x7F)
                        }),
                        "{event:?} -> {:?}",
                        bytes.as_slice()
                    );
                    // An ESC may only open a sequence, so none can come from text; and the
                    // bytes are UTF-8 with no C1 scalar.
                    assert!(
                        !bytes.as_slice().iter().skip(1).any(|b| *b == 0x1B),
                        "{event:?} -> {:?}",
                        bytes.as_slice()
                    );
                    let decoded = std::str::from_utf8(bytes.as_slice())
                        .unwrap_or_else(|_| panic!("{event:?} -> not UTF-8"));
                    assert!(
                        !decoded.chars().any(|c| ('\u{80}'..='\u{9f}').contains(&c)),
                        "{event:?} -> {decoded:?}"
                    );
                }
            }
            Err(_) => assert!(live && clean.len() > MAX_KEY_TEXT, "{event:?}"),
        }
    });
}
