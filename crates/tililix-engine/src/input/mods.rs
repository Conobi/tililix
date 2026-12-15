//! Keyboard modifier bits shared by the key and mouse encoders.

use std::ops::{BitOr, BitOrAssign};

/// Modifier set in libghostty's `GHOSTTY_MODS_*` layout, so differential tests need no mapping.
///
/// Bits 10 to 15 do not exist: [`Mods::from_bits_truncate`] is the only constructor from a
/// number. Side bits (64 to 512) never change any encoder's output.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Mods(u16);

impl Mods {
    /// Shift.
    pub const SHIFT: Mods = Mods(1);
    /// Control.
    pub const CTRL: Mods = Mods(2);
    /// Alt.
    pub const ALT: Mods = Mods(4);
    /// Super.
    pub const SUPER: Mods = Mods(8);
    /// Caps Lock; only Kitty modifier output reads it.
    pub const CAPS_LOCK: Mods = Mods(16);
    /// Num Lock; only Kitty modifier output reads it.
    pub const NUM_LOCK: Mods = Mods(32);
    /// The Shift pressed is the right one.
    pub const SHIFT_SIDE: Mods = Mods(64);
    /// The Control pressed is the right one.
    pub const CTRL_SIDE: Mods = Mods(128);
    /// The Alt pressed is the right one.
    pub const ALT_SIDE: Mods = Mods(256);
    /// The Super pressed is the right one.
    pub const SUPER_SIDE: Mods = Mods(512);

    const ALL: u16 = 0x03FF;

    /// Builds a set from raw bits, dropping bits 10 to 15.
    pub const fn from_bits_truncate(bits: u16) -> Mods {
        Mods(bits & Self::ALL)
    }

    /// The raw bits; always at most `0x03FF`.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// True when every bit of `other` is set; the empty set is contained in every set.
    pub const fn contains(self, other: Mods) -> bool {
        self.0 & other.0 == other.0
    }

    /// This set with the bits of `other` cleared.
    pub const fn without(self, other: Mods) -> Mods {
        Mods(self.0 & !other.0)
    }

    /// True when no bit is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for Mods {
    type Output = Mods;

    fn bitor(self, rhs: Mods) -> Mods {
        Mods(self.0 | rhs.0)
    }
}

impl BitOrAssign for Mods {
    fn bitor_assign(&mut self, rhs: Mods) {
        self.0 |= rhs.0;
    }
}
