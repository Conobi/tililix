//! The output buffer of one encoded key and the atomic builders that fill it.
//!
//! A builder assembles its sequence in a stack scratch and copies it whole or not at all, so
//! a prefix of an escape sequence can never be left in the buffer.

use super::event::KEY_OUT_MAX;
use crate::input::{KeyText, Mods};

const ESC: &[u8] = &[0x1B];

/// A write would pass the end of [`KeyBytes`]; the legacy path writes at most 128 bytes, so
/// this cannot happen, and `encode_key` maps it to the only error a host handles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct OutputFull;

/// The bytes one key event sends: at most [`KEY_OUT_MAX`], inline, `Copy`.
///
/// Only crate-private writers fill it; `push_text` is the only one that copies bytes from
/// caller text, which is a [`KeyText`] and so has no control scalar.
#[derive(Clone, Copy)]
pub struct KeyBytes {
    buf: [u8; KEY_OUT_MAX],
    len: u16,
}

impl KeyBytes {
    /// No bytes: "send nothing for this event".
    pub const EMPTY: KeyBytes = KeyBytes {
        buf: [0; KEY_OUT_MAX],
        len: 0,
    };

    /// The encoded bytes.
    pub fn as_slice(&self) -> &[u8] {
        self.buf.get(..usize::from(self.len)).unwrap_or(&[])
    }

    /// True when the event sends nothing.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of encoded bytes.
    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    /// Appends all `parts` or none of them.
    fn push_parts(&mut self, parts: &[&[u8]]) -> Result<(), OutputFull> {
        let start = usize::from(self.len);
        let mut end = start;
        for part in parts {
            end = end.checked_add(part.len()).ok_or(OutputFull)?;
        }
        if end > KEY_OUT_MAX {
            return Err(OutputFull);
        }
        let new_len = u16::try_from(end).map_err(|_| OutputFull)?;
        let mut at = start;
        for part in parts {
            let next = at.wrapping_add(part.len());
            self.buf
                .get_mut(at..next)
                .ok_or(OutputFull)?
                .copy_from_slice(part);
            at = next;
        }
        self.len = new_len;
        Ok(())
    }

    /// Appends `bytes`, all or nothing.
    pub(crate) fn push_slice(&mut self, bytes: &[u8]) -> Result<(), OutputFull> {
        self.push_parts(&[bytes])
    }

    /// Appends the text; the one writer of text bytes.
    pub(crate) fn push_text(&mut self, text: KeyText<'_>) -> Result<(), OutputFull> {
        self.push_parts(&[text.as_str().as_bytes()])
    }

    /// Appends `ESC` then the text (the Meta pair); the caller checked it is one scalar.
    pub(crate) fn push_meta_text(&mut self, text: KeyText<'_>) -> Result<(), OutputFull> {
        self.push_parts(&[ESC, text.as_str().as_bytes()])
    }

    /// Appends `ESC` then `c`; a control scalar writes nothing and returns `Ok(false)`.
    pub(crate) fn push_meta_char(&mut self, c: char) -> Result<bool, OutputFull> {
        if c.is_control() {
            return Ok(false);
        }
        let mut utf8 = [0u8; 4];
        self.push_parts(&[ESC, c.encode_utf8(&mut utf8).as_bytes()])?;
        Ok(true)
    }

    /// Appends `prefix`, the modifier parameter of `mods` in decimal, then `suffix`.
    pub(crate) fn push_pc(
        &mut self,
        prefix: &[u8],
        mods: Mods,
        suffix: &[u8],
    ) -> Result<(), OutputFull> {
        let mut scratch = Scratch::new();
        scratch.bytes(prefix)?;
        scratch.decimal(u32::from(mods_param(mods)))?;
        scratch.bytes(suffix)?;
        self.push_slice(scratch.as_slice())
    }

    /// Appends xterm's modifyOtherKeys form `ESC [ 27 ; param ; scalar ~`.
    pub(crate) fn modify_other(&mut self, param: u8, scalar: char) -> Result<(), OutputFull> {
        let mut scratch = Scratch::new();
        scratch.bytes(b"\x1b[27;")?;
        scratch.decimal(u32::from(param))?;
        scratch.bytes(b";")?;
        scratch.decimal(u32::from(scalar))?;
        scratch.bytes(b"~")?;
        self.push_slice(scratch.as_slice())
    }

    /// Appends the fixterms form `ESC [ scalar ; param u`.
    pub(crate) fn csi_u(&mut self, scalar: char, param: u8) -> Result<(), OutputFull> {
        let mut scratch = Scratch::new();
        scratch.bytes(b"\x1b[")?;
        scratch.decimal(u32::from(scalar))?;
        scratch.bytes(b";")?;
        scratch.decimal(u32::from(param))?;
        scratch.bytes(b"u")?;
        self.push_slice(scratch.as_slice())
    }
}

impl PartialEq for KeyBytes {
    fn eq(&self, other: &KeyBytes) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for KeyBytes {}

impl std::fmt::Debug for KeyBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("KeyBytes").field(&self.as_slice()).finish()
    }
}

/// xterm's modifier parameter: `1 + shift + 2 alt + 4 ctrl + 8 super`; locks and sides ignored.
///
/// For every non-empty set it equals "2 + index in Ghostty's modifier list".
pub(crate) fn mods_param(mods: Mods) -> u8 {
    let mut bits = 0u8;
    if mods.contains(Mods::SHIFT) {
        bits |= 1;
    }
    if mods.contains(Mods::ALT) {
        bits |= 2;
    }
    if mods.contains(Mods::CTRL) {
        bits |= 4;
    }
    if mods.contains(Mods::SUPER) {
        bits |= 8;
    }
    bits.saturating_add(1)
}

/// A stack buffer for one escape sequence, copied whole into a [`KeyBytes`].
struct Scratch {
    buf: [u8; 32],
    len: usize,
}

impl Scratch {
    const fn new() -> Scratch {
        Scratch {
            buf: [0; 32],
            len: 0,
        }
    }

    fn bytes(&mut self, src: &[u8]) -> Result<(), OutputFull> {
        let end = self.len.checked_add(src.len()).ok_or(OutputFull)?;
        self.buf
            .get_mut(self.len..end)
            .ok_or(OutputFull)?
            .copy_from_slice(src);
        self.len = end;
        Ok(())
    }

    fn decimal(&mut self, value: u32) -> Result<(), OutputFull> {
        let mut digits = [0u8; 10];
        let mut start = digits.len();
        let mut rest = value;
        loop {
            start = start.checked_sub(1).ok_or(OutputFull)?;
            let digit = u8::try_from(rest.wrapping_rem(10)).map_err(|_| OutputFull)?;
            *digits.get_mut(start).ok_or(OutputFull)? = b'0'.wrapping_add(digit);
            rest = rest.wrapping_div(10);
            if rest == 0 {
                break;
            }
        }
        self.bytes(digits.get(start..).ok_or(OutputFull)?)
    }

    fn as_slice(&self) -> &[u8] {
        self.buf.get(..self.len).unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> KeyText<'_> {
        KeyText::new(s).expect("no control scalar")
    }

    #[test]
    fn push_meta_char_refuses_every_control_scalar() {
        let controls = (0u32..=0x1F).chain(0x7F..=0x9F).filter_map(char::from_u32);
        for c in controls {
            let mut out = KeyBytes::EMPTY;
            assert_eq!(out.push_meta_char(c), Ok(false), "{c:?}");
            assert!(out.is_empty(), "{c:?}");
        }
        let mut out = KeyBytes::EMPTY;
        assert_eq!(out.push_meta_char('a'), Ok(true));
        assert_eq!(out.as_slice(), b"\x1ba");
    }

    #[test]
    fn a_new_buffer_is_empty_and_inline() {
        assert!(KeyBytes::EMPTY.is_empty());
        assert_eq!(KeyBytes::EMPTY.as_slice(), b"");
        assert_eq!(KeyBytes::EMPTY.len(), 0);
        assert!(std::mem::size_of::<KeyBytes>() <= 580);
    }

    #[test]
    fn push_slice_appends_in_order() {
        let mut out = KeyBytes::EMPTY;
        out.push_slice(b"ab").unwrap();
        out.push_slice(b"").unwrap();
        out.push_slice(b"c").unwrap();
        assert_eq!(out.as_slice(), b"abc");
    }

    #[test]
    fn a_write_that_does_not_fit_leaves_the_buffer_unchanged() {
        let mut out = KeyBytes::EMPTY;
        out.push_slice(&[b'x'; KEY_OUT_MAX - 2]).unwrap();
        assert_eq!(out.push_slice(b"abc"), Err(OutputFull));
        assert_eq!(out.len(), KEY_OUT_MAX - 2);
        assert_eq!(out.push_meta_text(text("é")), Err(OutputFull));
        assert_eq!(out.len(), KEY_OUT_MAX - 2);
        out.push_slice(b"ab").unwrap();
        assert_eq!(out.len(), KEY_OUT_MAX);
        assert_eq!(out.push_slice(b"c"), Err(OutputFull));
    }

    #[test]
    fn equality_and_debug_look_at_the_live_bytes_only() {
        let mut a = KeyBytes::EMPTY;
        let mut b = KeyBytes::EMPTY;
        b.push_slice(b"zzzz").unwrap();
        b.len = 0;
        a.push_slice(b"q").unwrap();
        b.push_slice(b"q").unwrap();
        assert_eq!(a, b);
        assert_eq!(format!("{a:?}"), "KeyBytes([113])");
    }

    #[test]
    fn the_modifier_parameter_is_one_plus_the_binding_bits() {
        assert_eq!(mods_param(Mods::from_bits_truncate(0)), 1);
        assert_eq!(mods_param(Mods::SHIFT), 2);
        assert_eq!(mods_param(Mods::ALT), 3);
        assert_eq!(mods_param(Mods::CTRL), 5);
        assert_eq!(mods_param(Mods::SUPER), 9);
        let everything = Mods::SHIFT | Mods::ALT | Mods::CTRL | Mods::SUPER;
        assert_eq!(mods_param(everything), 16);
        let noise = Mods::SHIFT | Mods::CAPS_LOCK | Mods::NUM_LOCK | Mods::SHIFT_SIDE;
        assert_eq!(mods_param(noise), 2);
    }

    #[test]
    fn the_parameter_equals_ghosttys_list_index_plus_two() {
        let (s, a, c, u) = (Mods::SHIFT, Mods::ALT, Mods::CTRL, Mods::SUPER);
        let list = [
            s,
            a,
            s | a,
            c,
            s | c,
            a | c,
            s | a | c,
            u,
            s | u,
            a | u,
            s | a | u,
            c | u,
            s | c | u,
            a | c | u,
            s | a | c | u,
        ];
        for (index, set) in list.into_iter().enumerate() {
            assert_eq!(usize::from(mods_param(set)), index + 2, "{set:?}");
        }
    }

    #[test]
    fn push_pc_puts_the_digits_between_prefix_and_suffix() {
        let mut out = KeyBytes::EMPTY;
        out.push_pc(b"\x1b[1;", Mods::CTRL, b"A").unwrap();
        assert_eq!(out.as_slice(), b"\x1b[1;5A");
        let mut out = KeyBytes::EMPTY;
        let all = Mods::SHIFT | Mods::ALT | Mods::CTRL | Mods::SUPER;
        out.push_pc(b"\x1b[27;", all, b";127~").unwrap();
        assert_eq!(out.as_slice(), b"\x1b[27;16;127~");
    }

    #[test]
    fn modify_other_and_csi_u_write_one_complete_sequence() {
        let mut out = KeyBytes::EMPTY;
        out.modify_other(6, 'H').unwrap();
        assert_eq!(out.as_slice(), b"\x1b[27;6;72~");
        let mut out = KeyBytes::EMPTY;
        out.csi_u('ő', 5).unwrap();
        assert_eq!(out.as_slice(), b"\x1b[337;5u");
    }

    #[test]
    fn the_longest_builder_output_is_16_bytes() {
        let mut out = KeyBytes::EMPTY;
        out.modify_other(16, '\u{10FFFF}').unwrap();
        assert_eq!(out.as_slice(), b"\x1b[27;16;1114111~");
        assert_eq!(out.len(), 16);
        let mut out = KeyBytes::EMPTY;
        out.csi_u('\u{10FFFF}', 16).unwrap();
        assert_eq!(out.as_slice(), b"\x1b[1114111;16u");
        assert_eq!(out.len(), 13);
    }

    #[test]
    fn decimal_covers_the_whole_u32_range() {
        for (value, want) in [
            (0u32, "0"),
            (9, "9"),
            (10, "10"),
            (4294967295, "4294967295"),
        ] {
            let mut scratch = Scratch::new();
            scratch.decimal(value).unwrap();
            assert_eq!(scratch.as_slice(), want.as_bytes());
        }
    }

    #[test]
    fn a_meta_pair_is_escape_then_one_scalar() {
        let mut out = KeyBytes::EMPTY;
        out.push_meta_text(text("é")).unwrap();
        assert_eq!(out.as_slice(), "\u{1b}é".as_bytes());
        let mut out = KeyBytes::EMPTY;
        assert_eq!(out.push_meta_char('x'), Ok(true));
        assert_eq!(out.as_slice(), b"\x1bx");
    }

    #[test]
    fn a_meta_char_that_is_a_control_writes_nothing() {
        for code in (0u32..=0x1F).chain(0x7F..=0x9F) {
            let c = char::from_u32(code).unwrap();
            let mut out = KeyBytes::EMPTY;
            assert_eq!(out.push_meta_char(c), Ok(false), "{code:#x}");
            assert!(out.is_empty(), "{code:#x}");
        }
    }

    #[test]
    fn text_is_copied_whole_and_only_through_push_text() {
        let mut out = KeyBytes::EMPTY;
        out.push_text(text("日本")).unwrap();
        assert_eq!(out.as_slice(), "日本".as_bytes());
    }
}
