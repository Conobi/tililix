//! One Kitty key sequence and the writer that renders it:
//! `CSI code[:shifted[:base]] ; mods[:event] ; text u`, or the short `CSI 1 ; mods[:event] final`.
//!
//! The writer appends to the caller's local buffer; on any error the caller drops that buffer
//! whole, so a prefix of a sequence is never returned. The error cannot happen within the
//! 128-byte text limit (the assertion below).

use crate::input::legacy::bytes::{KeyBytes, OutputFull};
use crate::input::{KeyText, Mods, KEY_OUT_MAX, MAX_KEY_TEXT};

/// Longest sequence without text: `ESC [`, three seven-digit codes with two colons, `;` mods
/// `:` event, final byte.
pub(crate) const HEADER_MAX: usize = 32;

// A text scalar costs one separator plus its digits, at most 4 bytes per input byte, so the
// header plus the longest text fits the buffer and `OutputFull` is unreachable.
const _: () = assert!(HEADER_MAX.saturating_add(MAX_KEY_TEXT.saturating_mul(4)) <= KEY_OUT_MAX);

/// The event-type field of a sequence (`:1` press, `:2` repeat, `:3` release).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Event {
    /// Not reported: no flag asked for events.
    None,
    /// A press; the full form omits it, the short form writes it.
    Press,
    /// An auto-repeat.
    Repeat,
    /// A release.
    Release,
}

impl Event {
    /// The number the protocol sends.
    const fn code(self) -> u8 {
        match self {
            Event::None => 0,
            Event::Press => 1,
            Event::Repeat => 2,
            Event::Release => 3,
        }
    }
}

/// The modifier bits of a sequence: shift 1, alt 2, ctrl 4, super 8, caps 64, num 128
/// (hyper 16 and meta 32 do not exist in [`Mods`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct KittyMods(u8);

impl KittyMods {
    /// The protocol's bits for `mods`; side bits are dropped.
    pub(crate) const fn from_mods(mods: Mods) -> KittyMods {
        let mut raw = 0u8;
        if mods.contains(Mods::SHIFT) {
            raw |= 1;
        }
        if mods.contains(Mods::ALT) {
            raw |= 2;
        }
        if mods.contains(Mods::CTRL) {
            raw |= 4;
        }
        if mods.contains(Mods::SUPER) {
            raw |= 8;
        }
        if mods.contains(Mods::CAPS_LOCK) {
            raw |= 64;
        }
        if mods.contains(Mods::NUM_LOCK) {
            raw |= 128;
        }
        KittyMods(raw)
    }

    /// The number written in the modifier field: the bits plus one.
    pub(crate) const fn param(self) -> u16 {
        (self.0 as u16).wrapping_add(1)
    }

    /// Alt, Ctrl and Super stop the associated text (Linux: Alt always does).
    pub(crate) const fn prevents_text(self) -> bool {
        self.0 & 0b1110 != 0
    }

    /// Shift is held.
    pub(crate) const fn has_shift(self) -> bool {
        self.0 & 1 != 0
    }
}

/// Everything one sequence says. Built by the encoder, rendered by [`Sequence::write`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sequence<'a> {
    pub(crate) code: u32,
    pub(crate) final_byte: u8,
    pub(crate) mods: KittyMods,
    pub(crate) event: Event,
    /// Shifted key and base-layout key, written only by the full form.
    pub(crate) alternates: [Option<char>; 2],
    /// Associated text, written only by the full form; empty writes no field.
    pub(crate) text: KeyText<'a>,
}

impl Sequence<'_> {
    /// A sequence with no event, no alternates and no text.
    pub(crate) const fn new(code: u32, final_byte: u8, mods: KittyMods) -> Sequence<'static> {
        Sequence {
            code,
            final_byte,
            mods,
            event: Event::None,
            alternates: [None, None],
            text: KeyText::EMPTY,
        }
    }

    /// Appends the sequence: the full form for final `u` and `~`, the short form otherwise.
    pub(crate) fn write(&self, out: &mut KeyBytes) -> Result<(), OutputFull> {
        if matches!(self.final_byte, b'u' | b'~') {
            self.write_full(out)
        } else {
            self.write_short(out)
        }
    }

    fn write_full(&self, out: &mut KeyBytes) -> Result<(), OutputFull> {
        out.push_slice(b"\x1b[")?;
        push_decimal(out, self.code)?;
        let [shifted, base] = self.alternates;
        if let Some(c) = shifted {
            out.push_slice(b":")?;
            push_decimal(out, u32::from(c))?;
        }
        if let Some(c) = base {
            if shifted.is_none() {
                out.push_slice(b"::")?;
            } else {
                out.push_slice(b":")?;
            }
            push_decimal(out, u32::from(c))?;
        }
        let param = self.mods.param();
        let mut emit_prior = false;
        if !matches!(self.event, Event::None | Event::Press) {
            out.push_slice(b";")?;
            push_decimal(out, u32::from(param))?;
            out.push_slice(b":")?;
            push_decimal(out, u32::from(self.event.code()))?;
            emit_prior = true;
        } else if param > 1 {
            out.push_slice(b";")?;
            push_decimal(out, u32::from(param))?;
            emit_prior = true;
        }
        let mut first = true;
        for c in self.text.as_str().chars() {
            if first {
                if !emit_prior {
                    out.push_slice(b";")?;
                }
                out.push_slice(b";")?;
            } else {
                out.push_slice(b":")?;
            }
            first = false;
            push_decimal(out, u32::from(c))?;
        }
        out.push_slice(&[self.final_byte])
    }

    fn write_short(&self, out: &mut KeyBytes) -> Result<(), OutputFull> {
        let param = self.mods.param();
        out.push_slice(b"\x1b[")?;
        if self.event != Event::None {
            out.push_slice(b"1;")?;
            push_decimal(out, u32::from(param))?;
            out.push_slice(b":")?;
            push_decimal(out, u32::from(self.event.code()))?;
        } else if param > 1 {
            out.push_slice(b"1;")?;
            push_decimal(out, u32::from(param))?;
        }
        out.push_slice(&[self.final_byte])
    }
}

/// Appends `value` in decimal (1 to 10 digits, no leading zero).
pub(crate) fn push_decimal(out: &mut KeyBytes, value: u32) -> Result<(), OutputFull> {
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
    out.push_slice(digits.get(start..).ok_or(OutputFull)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(code: u32, final_byte: u8) -> Sequence<'static> {
        Sequence::new(
            code,
            final_byte,
            KittyMods::from_mods(Mods::from_bits_truncate(0)),
        )
    }

    fn text(s: &str) -> KeyText<'_> {
        KeyText::new(s).expect("no control scalar")
    }

    fn rendered(seq: &Sequence<'_>) -> Vec<u8> {
        let mut out = KeyBytes::EMPTY;
        seq.write(&mut out).expect("a sequence fits");
        out.as_slice().to_vec()
    }

    #[test]
    fn ghostty_kitty_sequence_backspace() {
        let mut seq = plain(127, b'u');
        assert_eq!(rendered(&seq), b"\x1b[127u");
        seq.event = Event::Release;
        assert_eq!(rendered(&seq), b"\x1b[127;1:3u");
        seq.event = Event::None;
        seq.mods = KittyMods::from_mods(Mods::SHIFT);
        assert_eq!(rendered(&seq), b"\x1b[127;2u");
    }

    #[test]
    fn ghostty_kitty_sequence_text() {
        let mut seq = plain(127, b'u');
        seq.text = text("A");
        assert_eq!(rendered(&seq), b"\x1b[127;;65u");
        seq.event = Event::Release;
        assert_eq!(rendered(&seq), b"\x1b[127;1:3;65u");
        seq.event = Event::None;
        seq.mods = KittyMods::from_mods(Mods::SHIFT);
        assert_eq!(rendered(&seq), b"\x1b[127;2;65u");
    }

    #[test]
    fn ghostty_kitty_sequence_special_forms() {
        let mut seq = plain(1, b'A');
        assert_eq!(rendered(&seq), b"\x1b[A");
        seq.mods = KittyMods::from_mods(Mods::SHIFT);
        assert_eq!(rendered(&seq), b"\x1b[1;2A");
        seq.event = Event::Release;
        assert_eq!(rendered(&seq), b"\x1b[1;2:3A");
    }

    #[test]
    fn a_press_event_is_written_in_the_short_form_only() {
        let mut full = plain(97, b'u');
        full.event = Event::Press;
        assert_eq!(rendered(&full), b"\x1b[97u");
        let mut short = plain(1, b'A');
        short.event = Event::Press;
        assert_eq!(rendered(&short), b"\x1b[1;1:1A");
        short.event = Event::Repeat;
        assert_eq!(rendered(&short), b"\x1b[1;1:2A");
    }

    #[test]
    fn the_tilde_final_uses_the_full_form() {
        let mut seq = plain(3, b'~');
        assert_eq!(rendered(&seq), b"\x1b[3~");
        seq.mods = KittyMods::from_mods(Mods::CTRL);
        assert_eq!(rendered(&seq), b"\x1b[3;5~");
    }

    #[test]
    fn alternates_use_one_or_two_colons() {
        let mut seq = plain(97, b'u');
        seq.alternates = [Some('A'), Some('a')];
        assert_eq!(rendered(&seq), b"\x1b[97:65:97u");
        seq.alternates = [Some('A'), None];
        assert_eq!(rendered(&seq), b"\x1b[97:65u");
        seq.alternates = [None, Some('a')];
        assert_eq!(rendered(&seq), b"\x1b[97::97u");
        // The short form never carries alternates or text.
        let mut short = plain(1, b'A');
        short.alternates = [Some('x'), Some('y')];
        short.text = text("z");
        assert_eq!(rendered(&short), b"\x1b[A");
    }

    #[test]
    fn every_field_together() {
        let mut seq = plain(97, b'u');
        seq.alternates = [Some('A'), None];
        seq.mods = KittyMods::from_mods(Mods::SHIFT);
        seq.event = Event::Repeat;
        seq.text = text("A");
        assert_eq!(rendered(&seq), b"\x1b[97:65;2:2;65u");
    }

    #[test]
    fn text_is_one_code_per_scalar_joined_by_colons() {
        let mut seq = plain(97, b'u');
        seq.text = text("日本");
        assert_eq!(rendered(&seq), b"\x1b[97;;26085:26412u");
        seq.text = text("😀");
        assert_eq!(rendered(&seq), b"\x1b[97;;128512u");
        seq.text = text("e\u{301}");
        assert_eq!(rendered(&seq), b"\x1b[97;;101:769u");
    }

    #[test]
    fn the_modifier_parameter_is_one_plus_the_kitty_bits() {
        let cases = [
            (Mods::from_bits_truncate(0), 1),
            (Mods::SHIFT, 2),
            (Mods::ALT, 3),
            (Mods::CTRL, 5),
            (Mods::SUPER, 9),
            (Mods::CAPS_LOCK, 65),
            (Mods::NUM_LOCK, 129),
            (Mods::SHIFT | Mods::CAPS_LOCK | Mods::NUM_LOCK, 194),
            (
                Mods::SHIFT
                    | Mods::ALT
                    | Mods::CTRL
                    | Mods::SUPER
                    | Mods::CAPS_LOCK
                    | Mods::NUM_LOCK,
                208,
            ),
        ];
        for (mods, want) in cases {
            assert_eq!(KittyMods::from_mods(mods).param(), want, "{mods:?}");
        }
        // Side bits and the unused bits never reach the parameter.
        let sides = Mods::SHIFT_SIDE | Mods::CTRL_SIDE | Mods::ALT_SIDE | Mods::SUPER_SIDE;
        assert_eq!(KittyMods::from_mods(sides).param(), 1);
    }

    #[test]
    fn only_alt_ctrl_and_super_prevent_associated_text() {
        for (mods, prevents) in [
            (Mods::ALT, true),
            (Mods::CTRL, true),
            (Mods::SUPER, true),
            (Mods::SHIFT, false),
            (Mods::CAPS_LOCK, false),
            (Mods::NUM_LOCK, false),
            (Mods::from_bits_truncate(0), false),
        ] {
            assert_eq!(
                KittyMods::from_mods(mods).prevents_text(),
                prevents,
                "{mods:?}"
            );
        }
        assert!(KittyMods::from_mods(Mods::SHIFT).has_shift());
        assert!(!KittyMods::from_mods(Mods::CTRL).has_shift());
    }

    #[test]
    fn push_decimal_covers_the_whole_u32_range() {
        for (value, want) in [
            (0u32, "0"),
            (9, "9"),
            (10, "10"),
            (4_294_967_295, "4294967295"),
        ] {
            let mut out = KeyBytes::EMPTY;
            push_decimal(&mut out, value).expect("fits");
            assert_eq!(out.as_slice(), want.as_bytes());
        }
    }

    #[test]
    fn the_longest_header_is_exactly_32_bytes() {
        let mut seq = plain(0x10FFFF, b'u');
        seq.alternates = [Some('\u{10FFFF}'), Some('\u{10FFFF}')];
        seq.mods = KittyMods::from_mods(
            Mods::SHIFT | Mods::ALT | Mods::CTRL | Mods::SUPER | Mods::CAPS_LOCK | Mods::NUM_LOCK,
        );
        seq.event = Event::Release;
        assert_eq!(rendered(&seq), b"\x1b[1114111:1114111:1114111;208:3u");
        assert_eq!(rendered(&seq).len(), HEADER_MAX);
    }

    #[test]
    fn a_write_that_does_not_fit_returns_an_error_and_the_caller_drops_the_buffer() {
        let mut out = KeyBytes::EMPTY;
        out.push_slice(&[b'x'; 570]).expect("fits");
        let seq = plain(0x10FFFF, b'u');
        assert_eq!(seq.write(&mut out), Err(OutputFull));
    }
}
