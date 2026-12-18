//! Character sets: the four designation slots, GL/GR locks, one single shift, and the
//! scalar mapping applied when text is printed.

use crate::parser::{CharsetId, CharsetOp, GSlot};

/// DEC special graphics for `0x60..=0x7E` (libghostty `charsets.zig`; `_` is not remapped).
const DEC_SPECIAL: [char; 31] = [
    '\u{25C6}', '\u{2592}', '\u{2409}', '\u{240C}', '\u{240D}', '\u{240A}', '\u{00B0}', '\u{00B1}',
    '\u{2424}', '\u{240B}', '\u{2518}', '\u{2510}', '\u{250C}', '\u{2514}', '\u{253C}', '\u{23BA}',
    '\u{23BB}', '\u{2500}', '\u{23BC}', '\u{23BD}', '\u{251C}', '\u{2524}', '\u{2534}', '\u{252C}',
    '\u{2502}', '\u{2264}', '\u{2265}', '\u{03C0}', '\u{2260}', '\u{00A3}', '\u{00B7}',
];

/// Designations and invocations of one screen; saved and restored by DECSC/DECRC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CharsetState {
    sets: [CharsetId; 4],
    gl: GSlot,
    gr: GSlot,
    single: Option<GSlot>,
}

impl Default for CharsetState {
    fn default() -> Self {
        CharsetState {
            sets: [CharsetId::Ascii; 4],
            gl: GSlot::G0,
            gr: GSlot::G2,
            single: None,
        }
    }
}

const fn index(slot: GSlot) -> usize {
    match slot {
        GSlot::G0 => 0,
        GSlot::G1 => 1,
        GSlot::G2 => 2,
        GSlot::G3 => 3,
    }
}

impl CharsetState {
    fn set_of(&self, slot: GSlot) -> CharsetId {
        self.sets
            .get(index(slot))
            .copied()
            .unwrap_or(CharsetId::Ascii)
    }

    /// Applies a designation, a lock shift or a single shift.
    pub(crate) fn apply(&mut self, op: CharsetOp) {
        match op {
            CharsetOp::Designate { slot, set } => {
                if let Some(s) = self.sets.get_mut(index(slot)) {
                    *s = set;
                }
            }
            CharsetOp::Lock { gl: true, slot } => self.gl = slot,
            CharsetOp::Lock { gl: false, slot } => self.gr = slot,
            CharsetOp::Single(slot) => self.single = Some(slot),
        }
    }

    /// SO: invoke G1 into GL.
    pub(crate) fn shift_out(&mut self) {
        self.gl = GSlot::G1;
    }

    /// SI: invoke G0 into GL.
    pub(crate) fn shift_in(&mut self) {
        self.gl = GSlot::G0;
    }

    /// Whether the next print maps through ASCII and resolving it would change nothing: no pending single shift,
    /// ASCII in GL. Reads two fields in place: copying the state to resolve the copy stalled every text piece.
    // Inlined: asked once per text event, a few instructions.
    #[inline(always)]
    pub(crate) fn prints_ascii(&self) -> bool {
        self.single.is_none() && self.set_of(self.gl) == CharsetId::Ascii
    }

    /// The set the next printed character uses; consumes a pending single shift.
    pub(crate) fn resolve_for_print(&mut self) -> CharsetId {
        match self.single.take() {
            Some(slot) => self.set_of(slot),
            None => self.set_of(self.gl),
        }
    }
}

/// `c` through `set`; only ASCII is ever remapped.
#[must_use]
pub(crate) fn map_scalar(set: CharsetId, c: char) -> char {
    let Ok(byte) = u8::try_from(c) else {
        return c;
    };
    match set {
        CharsetId::Ascii => c,
        CharsetId::British if byte == b'#' => '\u{A3}',
        CharsetId::British => c,
        CharsetId::DecSpecial => byte
            .checked_sub(0x60)
            .and_then(|i| DEC_SPECIAL.get(usize::from(i)))
            .copied()
            .unwrap_or(c),
    }
}
