//! GDK to engine mapping: keyvals, hardware keycodes, modifier state and mouse buttons.
//!
//! One table per fact, so a key and its unshifted character cannot drift apart.

use gtk4::gdk;
use tililix_engine::input::{Key, Mods, MouseButton};

/// Keyvals that are not characters. Super and Meta share a key; both Tabs are Tab.
const NAMED: &[(gdk::Key, Key)] = &[
    (gdk::Key::space, Key::Space),
    (gdk::Key::Return, Key::Enter),
    (gdk::Key::Tab, Key::Tab),
    (gdk::Key::ISO_Left_Tab, Key::Tab),
    (gdk::Key::BackSpace, Key::Backspace),
    (gdk::Key::Delete, Key::Delete),
    (gdk::Key::Escape, Key::Escape),
    (gdk::Key::Up, Key::ArrowUp),
    (gdk::Key::Down, Key::ArrowDown),
    (gdk::Key::Left, Key::ArrowLeft),
    (gdk::Key::Right, Key::ArrowRight),
    (gdk::Key::Home, Key::Home),
    (gdk::Key::End, Key::End),
    (gdk::Key::Page_Up, Key::PageUp),
    (gdk::Key::Page_Down, Key::PageDown),
    (gdk::Key::Insert, Key::Insert),
    (gdk::Key::Caps_Lock, Key::CapsLock),
    (gdk::Key::Num_Lock, Key::NumLock),
    (gdk::Key::Scroll_Lock, Key::ScrollLock),
    (gdk::Key::Print, Key::PrintScreen),
    (gdk::Key::Pause, Key::Pause),
    (gdk::Key::Menu, Key::ContextMenu),
    (gdk::Key::Shift_L, Key::ShiftLeft),
    (gdk::Key::Shift_R, Key::ShiftRight),
    (gdk::Key::Control_L, Key::ControlLeft),
    (gdk::Key::Control_R, Key::ControlRight),
    (gdk::Key::Alt_L, Key::AltLeft),
    (gdk::Key::Alt_R, Key::AltRight),
    (gdk::Key::Super_L, Key::MetaLeft),
    (gdk::Key::Meta_L, Key::MetaLeft),
    (gdk::Key::Super_R, Key::MetaRight),
    (gdk::Key::Meta_R, Key::MetaRight),
    (gdk::Key::F1, Key::F1),
    (gdk::Key::F2, Key::F2),
    (gdk::Key::F3, Key::F3),
    (gdk::Key::F4, Key::F4),
    (gdk::Key::F5, Key::F5),
    (gdk::Key::F6, Key::F6),
    (gdk::Key::F7, Key::F7),
    (gdk::Key::F8, Key::F8),
    (gdk::Key::F9, Key::F9),
    (gdk::Key::F10, Key::F10),
    (gdk::Key::F11, Key::F11),
    (gdk::Key::F12, Key::F12),
    (gdk::Key::F13, Key::F13),
    (gdk::Key::F14, Key::F14),
    (gdk::Key::F15, Key::F15),
    (gdk::Key::F16, Key::F16),
    (gdk::Key::F17, Key::F17),
    (gdk::Key::F18, Key::F18),
    (gdk::Key::F19, Key::F19),
    (gdk::Key::F20, Key::F20),
    (gdk::Key::F21, Key::F21),
    (gdk::Key::F22, Key::F22),
    (gdk::Key::F23, Key::F23),
    (gdk::Key::F24, Key::F24),
    (gdk::Key::KP_0, Key::Numpad0),
    (gdk::Key::KP_1, Key::Numpad1),
    (gdk::Key::KP_2, Key::Numpad2),
    (gdk::Key::KP_3, Key::Numpad3),
    (gdk::Key::KP_4, Key::Numpad4),
    (gdk::Key::KP_5, Key::Numpad5),
    (gdk::Key::KP_6, Key::Numpad6),
    (gdk::Key::KP_7, Key::Numpad7),
    (gdk::Key::KP_8, Key::Numpad8),
    (gdk::Key::KP_9, Key::Numpad9),
    (gdk::Key::KP_Add, Key::NumpadAdd),
    (gdk::Key::KP_Subtract, Key::NumpadSubtract),
    (gdk::Key::KP_Multiply, Key::NumpadMultiply),
    (gdk::Key::KP_Divide, Key::NumpadDivide),
    (gdk::Key::KP_Decimal, Key::NumpadDecimal),
    (gdk::Key::KP_Enter, Key::NumpadEnter),
    (gdk::Key::KP_Equal, Key::NumpadEqual),
];

/// XKB hardware keycodes whose key the keyval cannot tell: the numpad and the right-hand modifiers.
const KEYCODES: &[(u32, Key)] = &[
    (87, Key::Numpad1),
    (88, Key::Numpad2),
    (89, Key::Numpad3),
    (83, Key::Numpad4),
    (84, Key::Numpad5),
    (85, Key::Numpad6),
    (79, Key::Numpad7),
    (80, Key::Numpad8),
    (81, Key::Numpad9),
    (90, Key::Numpad0),
    (86, Key::NumpadAdd),
    (82, Key::NumpadSubtract),
    (63, Key::NumpadMultiply),
    (106, Key::NumpadDivide),
    (91, Key::NumpadDecimal),
    (104, Key::NumpadEnter),
    (125, Key::NumpadEqual),
    (62, Key::ShiftRight),
    (105, Key::ControlRight),
    (108, Key::AltRight),
    (134, Key::MetaRight),
];

const LETTERS: [Key; 26] = [
    Key::KeyA,
    Key::KeyB,
    Key::KeyC,
    Key::KeyD,
    Key::KeyE,
    Key::KeyF,
    Key::KeyG,
    Key::KeyH,
    Key::KeyI,
    Key::KeyJ,
    Key::KeyK,
    Key::KeyL,
    Key::KeyM,
    Key::KeyN,
    Key::KeyO,
    Key::KeyP,
    Key::KeyQ,
    Key::KeyR,
    Key::KeyS,
    Key::KeyT,
    Key::KeyU,
    Key::KeyV,
    Key::KeyW,
    Key::KeyX,
    Key::KeyY,
    Key::KeyZ,
];

const DIGITS: [Key; 10] = [
    Key::Digit0,
    Key::Digit1,
    Key::Digit2,
    Key::Digit3,
    Key::Digit4,
    Key::Digit5,
    Key::Digit6,
    Key::Digit7,
    Key::Digit8,
    Key::Digit9,
];

/// The key and unshifted character of a keyval known by its GDK name: letters, digits, and the
/// symbols with their shifted twins (a US layout's unshifted key).
fn by_name(name: &str) -> Option<(Key, char)> {
    let lower = name.to_ascii_lowercase();
    if let &[byte] = lower.as_bytes() {
        return match byte {
            b'a'..=b'z' => LETTERS
                .get(usize::from(byte - b'a'))
                .map(|&key| (key, char::from(byte))),
            b'0'..=b'9' => DIGITS
                .get(usize::from(byte - b'0'))
                .map(|&key| (key, char::from(byte))),
            _ => None,
        };
    }
    Some(match lower.as_str() {
        "exclam" => (Key::Digit1, '1'),
        "at" => (Key::Digit2, '2'),
        "numbersign" => (Key::Digit3, '3'),
        "dollar" => (Key::Digit4, '4'),
        "percent" => (Key::Digit5, '5'),
        "asciicircum" => (Key::Digit6, '6'),
        "ampersand" => (Key::Digit7, '7'),
        "asterisk" => (Key::Digit8, '8'),
        "parenleft" => (Key::Digit9, '9'),
        "parenright" => (Key::Digit0, '0'),
        "minus" | "underscore" => (Key::Minus, '-'),
        "equal" | "plus" => (Key::Equal, '='),
        "bracketleft" | "braceleft" => (Key::BracketLeft, '['),
        "bracketright" | "braceright" => (Key::BracketRight, ']'),
        "backslash" | "bar" => (Key::Backslash, '\\'),
        "semicolon" | "colon" => (Key::Semicolon, ';'),
        "apostrophe" | "quotedbl" => (Key::Quote, '\''),
        "comma" | "less" => (Key::Comma, ','),
        "period" | "greater" => (Key::Period, '.'),
        "slash" | "question" => (Key::Slash, '/'),
        "grave" | "asciitilde" => (Key::Backquote, '`'),
        _ => return None,
    })
}

/// The engine key for a GDK keyval and hardware keycode: the keycode wins for the numpad and
/// the right-hand modifiers, then the named keyvals, then the keyval's name.
pub(super) fn key_from_gdk(keyval: gdk::Key, keycode: u32) -> Key {
    if let Some(&(_, key)) = KEYCODES.iter().find(|(code, _)| *code == keycode) {
        return key;
    }
    if let Some(&(_, key)) = NAMED.iter().find(|(named, _)| *named == keyval) {
        return key;
    }
    keyval
        .name()
        .and_then(|name| by_name(name.as_str()))
        .map_or(Key::Unidentified, |(key, _)| key)
}

/// The character the key types with no modifiers on a US layout; `None` for keys that have none.
pub(super) fn unshifted_char(keyval: gdk::Key) -> Option<char> {
    if keyval == gdk::Key::space {
        return Some(' ');
    }
    keyval
        .name()
        .and_then(|name| by_name(name.as_str()))
        .map(|(_, character)| character)
}

/// The text a key types by itself: its character, unless it is a control character (the
/// encoder owns those).
pub(super) fn keyval_text(keyval: gdk::Key) -> Option<String> {
    keyval
        .to_unicode()
        .filter(|ch| !ch.is_control())
        .map(String::from)
}

/// GDK modifier state plus the side bit of the hardware keycode, in the engine's bit layout.
pub(super) fn mods_from_gdk(state: gdk::ModifierType, keycode: u32) -> Mods {
    let mut mods = Mods::default();
    for (mask, bit) in [
        (gdk::ModifierType::SHIFT_MASK, Mods::SHIFT),
        (gdk::ModifierType::CONTROL_MASK, Mods::CTRL),
        (gdk::ModifierType::ALT_MASK, Mods::ALT),
        (gdk::ModifierType::SUPER_MASK, Mods::SUPER),
        (gdk::ModifierType::LOCK_MASK, Mods::CAPS_LOCK),
    ] {
        if state.contains(mask) {
            mods |= bit;
        }
    }
    match keycode {
        62 => mods |= Mods::SHIFT_SIDE,
        105 => mods |= Mods::CTRL_SIDE,
        108 => mods |= Mods::ALT_SIDE,
        134 => mods |= Mods::SUPER_SIDE,
        _ => {}
    }
    mods
}

/// A GDK button number as an engine button: 1 to 9 are named, anything else is `Unknown`.
pub(super) fn button_from_gdk(button: u32) -> MouseButton {
    match button {
        1 => MouseButton::Left,
        2 => MouseButton::Middle,
        3 => MouseButton::Right,
        4 => MouseButton::Four,
        5 => MouseButton::Five,
        6 => MouseButton::Six,
        7 => MouseButton::Seven,
        8 => MouseButton::Eight,
        9 => MouseButton::Nine,
        _ => MouseButton::Unknown,
    }
}

/// Serialises the tests that name a Unicode keyval (`0x01xxxxxx`): GDK builds that name in one
/// shared buffer, so two threads naming such keyvals race. The app names keys on one thread.
#[cfg(test)]
pub(super) fn unicode_name_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A keyval from its raw number, for tests that walk the whole range.
#[cfg(test)]
pub(super) fn raw_key(raw: u32) -> gdk::Key {
    glib::Value::from(raw)
        .get::<gdk::Key>()
        .expect("a keyval is a u32 value")
}

#[cfg(test)]
mod tests {
    use super::super::reference;
    use super::*;
    use tililix_vt::ffi;

    /// The host reports Caps Lock but never Num Lock: GDK has no portable Num Lock mask (Mod2 (bit 4) is
    /// only conventionally it), and the libghostty path never sent bit 128 either.
    /// Catches: Mod2 silently becoming a modifier the reference never reported.
    #[test]
    fn caps_lock_is_reported_and_num_lock_is_not() {
        assert_eq!(
            mods_from_gdk(gdk::ModifierType::LOCK_MASK, 0),
            Mods::CAPS_LOCK
        );
        assert_eq!(
            mods_from_gdk(gdk::ModifierType::from_bits_retain(1 << 4), 0),
            Mods::default()
        );
    }

    /// Hardware keycodes the old mapping refines: the numpad, the right-hand modifiers, and
    /// ones it ignores.
    const KEYCODES: [u32; 12] = [0, 38, 62, 63, 79, 87, 104, 105, 106, 108, 125, 134];

    /// Catches: any wrong row in `NAMED`, `KEYCODES` or `by_name`.
    #[test]
    fn every_keyval_and_keycode_maps_like_the_reference() {
        let _guard = unicode_name_guard();
        let samples = [0x100_65e5, 0x100_1f600, 0xff_ffff];
        for raw in (0..0x1_0000u32).chain(samples) {
            let keyval = raw_key(raw);
            for keycode in KEYCODES {
                let old = reference::refine_key_with_keycode(
                    reference::gdk_keyval_to_ghostty(keyval),
                    keycode,
                );
                assert_eq!(
                    key_from_gdk(keyval, keycode) as i32,
                    old,
                    "keyval {raw:#x} keycode {keycode}"
                );
            }
            assert_eq!(
                unshifted_char(keyval).map_or(0, u32::from),
                reference::unshifted_codepoint(keyval),
                "unshifted of keyval {raw:#x}"
            );
            assert_eq!(
                keyval_text(keyval),
                reference::keyval_text(keyval),
                "text of {raw:#x}"
            );
        }
    }

    #[test]
    fn every_modifier_state_maps_like_the_reference() {
        let flags = [
            gdk::ModifierType::SHIFT_MASK,
            gdk::ModifierType::CONTROL_MASK,
            gdk::ModifierType::ALT_MASK,
            gdk::ModifierType::SUPER_MASK,
            gdk::ModifierType::LOCK_MASK,
        ];
        for bits in 0..32u32 {
            let state = flags
                .iter()
                .enumerate()
                .filter(|(i, _)| bits >> i & 1 == 1)
                .fold(gdk::ModifierType::empty(), |all, (_, flag)| all | *flag);
            for keycode in KEYCODES {
                assert_eq!(
                    u32::from(mods_from_gdk(state, keycode).bits()),
                    u32::from(reference::gdk_mods_to_ghostty(state, keycode)),
                    "state {state:?} keycode {keycode}"
                );
            }
        }
    }

    #[test]
    fn gdk_buttons_one_to_nine_are_named_and_the_rest_unknown() {
        let named = [
            MouseButton::Left,
            MouseButton::Middle,
            MouseButton::Right,
            MouseButton::Four,
            MouseButton::Five,
            MouseButton::Six,
            MouseButton::Seven,
            MouseButton::Eight,
            MouseButton::Nine,
        ];
        for (index, button) in named.into_iter().enumerate() {
            let gdk_button = u32::try_from(index).expect("small") + 1;
            assert_eq!(button_from_gdk(gdk_button), button);
        }
        for gdk_button in [0, 10, 11, 12, 31, 32, u32::MAX] {
            assert_eq!(
                button_from_gdk(gdk_button),
                MouseButton::Unknown,
                "{gdk_button}"
            );
        }
    }

    #[test]
    fn the_engine_key_numbers_are_libghostty_s() {
        assert_eq!(Key::Unidentified as i32, ffi::GHOSTTY_KEY_UNIDENTIFIED);
        assert_eq!(Key::ArrowUp as i32, ffi::GHOSTTY_KEY_ARROW_UP);
        assert_eq!(Key::NumpadEnter as i32, ffi::GHOSTTY_KEY_NUMPAD_ENTER);
        assert_eq!(Key::F24 as i32, ffi::GHOSTTY_KEY_F24);
    }
}
