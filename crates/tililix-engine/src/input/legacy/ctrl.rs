//! Ctrl+key to a C0 byte: the table Kitty's legacy mode uses and Ghostty ports.

use super::event::binding_mods;
use super::key::Key;
use crate::input::Mods;

/// The C0 byte for a Ctrl+key event, or `None` when it must go another way.
///
/// `mods` is the full set: only a pure Ctrl (plus Alt, which the caller turns into an ESC
/// prefix) matches. `text` of exactly one byte is the character; otherwise the key's own
/// codepoint is used when it fits a byte and only Ctrl is held (layouts such as Russian,
/// whose text is not ASCII, still send Ctrl+C as 0x03). `i`, `m` and `[` are deliberately
/// absent so Tab, Enter and Escape stay distinct from Ctrl+I, Ctrl+M and Ctrl+[; they
/// reach fixterms CSI u instead. Ctrl+Shift+letter is CSI u too.
pub(crate) fn ctrl_seq(key: Key, text: &str, unshifted: Option<char>, mods: Mods) -> Option<u8> {
    if !mods.contains(Mods::CTRL) {
        return None;
    }
    let mut held = binding_mods(mods).without(Mods::ALT);
    let mut ch = match text.as_bytes() {
        [byte] => *byte,
        _ => {
            let byte = u8::try_from(u32::from(key.codepoint()?)).ok()?;
            if held != Mods::CTRL {
                return None;
            }
            byte
        }
    };
    // Shift made the character (Ctrl+Shift+- is `_`): forget it, except for fixterms' `@`.
    if held.contains(Mods::SHIFT) && !ch.is_ascii_uppercase() && ch != b'@' {
        held = held.without(Mods::SHIFT);
    }
    // Caps Lock gave an upper-case letter: the unshifted character is the one to look up.
    if ch.is_ascii_uppercase() {
        if let Some(byte) = unshifted.and_then(|c| u8::try_from(u32::from(c)).ok()) {
            ch = byte;
        }
    }
    if held != Mods::CTRL {
        return None;
    }
    Some(match ch {
        b' ' | b'2' | b'@' => 0,
        b'/' | b'7' | b'_' => 31,
        b'0' => 48,
        b'1' => 49,
        b'3' => 27,
        b'4' | b'\\' => 28,
        b'5' | b']' => 29,
        b'6' | b'^' | b'~' => 30,
        b'8' | b'?' => 127,
        b'9' => 57,
        b'a' => 1,
        b'b' => 2,
        b'c' => 3,
        b'd' => 4,
        b'e' => 5,
        b'f' => 6,
        b'g' => 7,
        b'h' => 8,
        b'j' => 10,
        b'k' => 11,
        b'l' => 12,
        b'n' => 14,
        b'o' => 15,
        b'p' => 16,
        b'q' => 17,
        b'r' => 18,
        b's' => 19,
        b't' => 20,
        b'u' => 21,
        b'v' => 22,
        b'w' => 23,
        b'x' => 24,
        b'y' => 25,
        b'z' => 26,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(key: Key, text: &str, unshifted: Option<char>, mods: Mods) -> Option<u8> {
        ctrl_seq(key, text, unshifted, mods)
    }

    #[test]
    fn normal_ctrl_c() {
        assert_eq!(
            seq(Key::Unidentified, "c", Some('c'), Mods::CTRL),
            Some(0x03)
        );
    }

    #[test]
    fn normal_ctrl_c_right_control() {
        let mods = Mods::CTRL | Mods::CTRL_SIDE;
        assert_eq!(seq(Key::Unidentified, "c", Some('c'), mods), Some(0x03));
    }

    #[test]
    fn alt_should_be_allowed() {
        let mods = Mods::ALT | Mods::CTRL;
        assert_eq!(seq(Key::Unidentified, "c", Some('c'), mods), Some(0x03));
    }

    #[test]
    fn no_ctrl_does_nothing() {
        let none = Mods::from_bits_truncate(0);
        assert_eq!(seq(Key::Unidentified, "c", Some('c'), none), None);
    }

    #[test]
    fn shifted_non_character() {
        let mods = Mods::CTRL | Mods::SHIFT;
        assert_eq!(seq(Key::Unidentified, "_", Some('-'), mods), Some(0x1F));
    }

    #[test]
    fn caps_ascii_letter() {
        let mods = Mods::CTRL | Mods::CAPS_LOCK;
        assert_eq!(seq(Key::Unidentified, "C", Some('c'), mods), Some(0x03));
    }

    #[test]
    fn shift_does_not_generate_ctrl_seq() {
        assert_eq!(seq(Key::Unidentified, "C", Some('c'), Mods::SHIFT), None);
        let mods = Mods::SHIFT | Mods::CTRL;
        assert_eq!(seq(Key::Unidentified, "C", Some('c'), mods), None);
    }

    #[test]
    fn russian_ctrl_c() {
        assert_eq!(seq(Key::KeyC, "с", Some('\u{441}'), Mods::CTRL), Some(0x03));
    }

    #[test]
    fn russian_shifted_ctrl_c() {
        let mods = Mods::CTRL | Mods::SHIFT;
        assert_eq!(seq(Key::KeyC, "с", Some('\u{441}'), mods), None);
    }

    #[test]
    fn russian_alt_ctrl_c() {
        let mods = Mods::CTRL | Mods::ALT;
        assert_eq!(seq(Key::KeyC, "с", Some('\u{441}'), mods), Some(0x03));
    }

    #[test]
    fn right_ctrl_c() {
        let mods = Mods::CTRL | Mods::CTRL_SIDE;
        assert_eq!(seq(Key::KeyC, "с", Some('c'), mods), Some(0x03));
    }

    #[test]
    fn the_fixterms_letters_are_not_c0() {
        for text in ["i", "m", "["] {
            assert_eq!(
                seq(Key::Unidentified, text, None, Mods::CTRL),
                None,
                "{text}"
            );
        }
    }

    #[test]
    fn the_kitty_table_has_the_odd_digits_and_punctuation() {
        let cases = [
            (" ", 0u8),
            ("/", 31),
            ("0", 48),
            ("1", 49),
            ("2", 0),
            ("3", 27),
            ("4", 28),
            ("5", 29),
            ("6", 30),
            ("7", 31),
            ("8", 127),
            ("9", 57),
            ("?", 127),
            ("@", 0),
            ("\\", 28),
            ("]", 29),
            ("^", 30),
            ("_", 31),
            ("~", 30),
        ];
        for (text, byte) in cases {
            assert_eq!(
                seq(Key::Unidentified, text, None, Mods::CTRL),
                Some(byte),
                "{text}"
            );
        }
        for letter in 'a'..='z' {
            if matches!(letter, 'i' | 'm') {
                continue;
            }
            let want = u8::try_from(u32::from(letter) - u32::from('a') + 1).unwrap();
            let text = letter.to_string();
            assert_eq!(
                seq(Key::Unidentified, &text, None, Mods::CTRL),
                Some(want),
                "{text}"
            );
        }
    }

    #[test]
    fn an_empty_text_uses_the_key_codepoint_with_ctrl_only() {
        assert_eq!(seq(Key::KeyC, "", None, Mods::CTRL), Some(0x03));
        assert_eq!(seq(Key::KeyC, "", None, Mods::CTRL | Mods::ALT), Some(0x03));
        assert_eq!(seq(Key::KeyC, "", None, Mods::CTRL | Mods::SHIFT), None);
        assert_eq!(seq(Key::KeyC, "", None, Mods::CTRL | Mods::SUPER), None);
        assert_eq!(seq(Key::Enter, "", None, Mods::CTRL), None);
    }

    #[test]
    fn an_unshifted_letter_that_is_not_a_byte_leaves_the_text_byte_alone() {
        assert_eq!(
            seq(Key::Unidentified, "C", Some('\u{441}'), Mods::CTRL),
            None
        );
    }
}
