//! The key set, the event, the modes and the output buffer: shapes and constants.

use tililix_engine::input::{
    Key, KeyAction, KeyError, KeyEvent, KeyModes, KeyText, KittyFlags, KEY_OUT_MAX, MAX_KEY_TEXT,
};

#[test]
fn the_key_set_is_libghosttys_176_keys_in_its_order() {
    assert_eq!(Key::ALL.len(), 176);
    for (index, key) in Key::ALL.iter().enumerate() {
        assert_eq!(usize::from(*key as u16), index, "{key:?}");
    }
    assert_eq!(Key::Unidentified as u16, 0);
    assert_eq!(Key::Backquote as u16, 1);
    assert_eq!(Key::KeyA as u16, 20);
    assert_eq!(Key::F1 as u16, 121);
    assert_eq!(Key::Fn as u16, 146);
    assert_eq!(Key::Paste as u16, 175);
}

#[test]
fn keypad_keys_are_exactly_the_numpad_prefixed_variants() {
    for key in Key::ALL {
        assert_eq!(
            key.is_keypad(),
            format!("{key:?}").starts_with("Numpad"),
            "{key:?}"
        );
    }
    assert_eq!(Key::ALL.iter().filter(|k| k.is_keypad()).count(), 40);
}

#[test]
fn modifier_keys_are_the_eight_shift_control_alt_meta_keys() {
    let modifiers: Vec<Key> = Key::ALL.into_iter().filter(|k| k.is_modifier()).collect();
    assert_eq!(
        modifiers,
        [
            Key::AltLeft,
            Key::AltRight,
            Key::ControlLeft,
            Key::ControlRight,
            Key::MetaLeft,
            Key::MetaRight,
            Key::ShiftLeft,
            Key::ShiftRight
        ]
    );
    assert!(!Key::CapsLock.is_modifier());
}

#[test]
fn codepoints_follow_the_ghostty_map() {
    let cases = [
        (Key::KeyA, 'a'),
        (Key::KeyZ, 'z'),
        (Key::Digit0, '0'),
        (Key::Digit9, '9'),
        (Key::Space, ' '),
        (Key::Quote, '\''),
        (Key::Backquote, '`'),
        (Key::BracketLeft, '['),
        (Key::Backslash, '\\'),
        (Key::Tab, '\t'),
        (Key::Numpad7, '7'),
        (Key::NumpadDecimal, '.'),
        (Key::NumpadEqual, '='),
        (Key::NumpadAdd, '+'),
    ];
    for (key, ch) in cases {
        assert_eq!(key.codepoint(), Some(ch), "{key:?}");
    }
    let none = [
        Key::Enter,
        Key::Escape,
        Key::Backspace,
        Key::F1,
        Key::ArrowUp,
        Key::NumpadEnter,
        Key::ShiftLeft,
        Key::IntlBackslash,
        Key::Unidentified,
    ];
    for key in none {
        assert_eq!(key.codepoint(), None, "{key:?}");
    }
    assert_eq!(
        Key::ALL.iter().filter(|k| k.codepoint().is_some()).count(),
        65
    );
}

#[test]
fn letters_and_digits_map_in_order() {
    for offset in 0..26u8 {
        let key = Key::ALL[Key::KeyA as usize + usize::from(offset)];
        assert_eq!(key.codepoint(), Some(char::from(b'a' + offset)), "{key:?}");
    }
    for offset in 0..10u8 {
        let key = Key::ALL[Key::Digit0 as usize + usize::from(offset)];
        assert_eq!(key.codepoint(), Some(char::from(b'0' + offset)), "{key:?}");
    }
}

#[test]
fn a_new_event_is_a_plain_press() {
    let event = KeyEvent::new(Key::ArrowUp);
    assert_eq!(event.key, Key::ArrowUp);
    assert_eq!(event.action, KeyAction::Press);
    assert!(event.mods.is_empty());
    assert!(event.consumed_mods.is_empty());
    assert_eq!(event.text, KeyText::EMPTY);
    assert_eq!(event.unshifted, None);
    assert!(!event.composing);
}

#[test]
fn the_two_mode_constants_differ_in_1035_and_1036_only() {
    let off = KeyModes::ALL_OFF;
    let default = KeyModes::TERMINAL_DEFAULT;
    assert_eq!(off.kitty, KittyFlags::DISABLED);
    assert_eq!(default.kitty, KittyFlags::DISABLED);
    assert!(!off.ignore_keypad_with_numlock && !off.alt_sends_escape_prefix);
    assert!(default.ignore_keypad_with_numlock && default.alt_sends_escape_prefix);
    let same = KeyModes {
        ignore_keypad_with_numlock: false,
        alt_sends_escape_prefix: false,
        ..default
    };
    assert_eq!(same, off);
    assert!(!off.cursor_keys_application && !off.keypad_application);
    assert!(!off.backarrow_sends_bs && !off.modify_other_keys_2);
}

#[test]
fn the_limits_are_the_documented_ones() {
    assert_eq!(MAX_KEY_TEXT, 128);
    assert_eq!(KEY_OUT_MAX, 576);
    assert_eq!(KeyError::TextTooLong, KeyError::TextTooLong);
}

#[test]
fn the_output_buffer_is_inline_and_empty_by_default() {
    let bytes = tililix_engine::input::KeyBytes::EMPTY;
    assert!(bytes.is_empty());
    assert!(std::mem::size_of::<tililix_engine::input::KeyBytes>() <= 580);
}
