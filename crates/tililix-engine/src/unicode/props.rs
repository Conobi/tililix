//! Per-code-point properties: cell width, grapheme-break class and variation-selector
//! eligibility, read from the generated table.
//!
//! `Props` has the bit layout of Ghostty's packed `Properties`, so the golden dump compares
//! word for word: width in bits 0 and 1, zero-in-grapheme in bit 2, class in bits 3 to 7,
//! variation-selector eligibility in bit 8, zero above.

use super::tables::{BLOCK_SHIFT, STAGE1, STAGE2, STAGE3};

/// Highest Unicode scalar value.
const MAX_CODE_POINT: u32 = 0x10_FFFF;

/// Code points per table block, minus one.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "a constant shift of a literal"
)]
const BLOCK_MASK: u32 = (1 << BLOCK_SHIFT) - 1;

/// Grapheme-break class (uucode's `GraphemeBreakNoControl`, in its declaration order).
/// Control, CR and LF are `Other`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Gb {
    /// Everything not listed below, controls included.
    Other,
    /// Prepend.
    Prepend,
    /// Regional_Indicator.
    RegionalIndicator,
    /// SpacingMark.
    SpacingMark,
    /// Hangul leading jamo.
    L,
    /// Hangul vowel jamo.
    V,
    /// Hangul trailing jamo.
    T,
    /// Hangul LV syllable.
    LV,
    /// Hangul LVT syllable.
    LVT,
    /// U+200D.
    Zwj,
    /// U+200C.
    Zwnj,
    /// Extended_Pictographic.
    ExtendedPictographic,
    /// Emoji_Modifier_Base.
    EmojiModifierBase,
    /// Emoji_Modifier.
    EmojiModifier,
    /// InCB Extend (a Grapheme_Extend that is not a Linker or ZWNJ).
    IndicConjunctBreakExtend,
    /// InCB Linker that is a Grapheme_Extend (a virama).
    IndicConjunctBreakLinkerExtend,
    /// InCB Linker whose Grapheme_Cluster_Break is Other (U+1CF5, U+1CF6, U+11A3A).
    IndicConjunctBreakLinkerOther,
    /// InCB Consonant.
    IndicConjunctBreakConsonant,
}

impl Gb {
    /// Number of classes; the class field of a word never reaches it.
    pub const COUNT: usize = 18;
}

/// One code point's stored properties.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Props(u16);

impl Props {
    /// Cells the printer gives the scalar (0, 1 or 2); not uucode's standalone width.
    pub const fn cell_width(self) -> u8 {
        (self.0 & 0b11) as u8
    }

    /// Whether the scalar adds no width when it continues a cluster.
    pub const fn zero_in_grapheme(self) -> bool {
        self.0 & 0b100 != 0
    }

    /// The grapheme-break class. A value the generator never writes reads as `Other`
    /// (and trips a debug assertion); there is no panic path in release.
    pub const fn gb(self) -> Gb {
        match (self.0 >> 3) & 0x1F {
            0 => Gb::Other,
            1 => Gb::Prepend,
            2 => Gb::RegionalIndicator,
            3 => Gb::SpacingMark,
            4 => Gb::L,
            5 => Gb::V,
            6 => Gb::T,
            7 => Gb::LV,
            8 => Gb::LVT,
            9 => Gb::Zwj,
            10 => Gb::Zwnj,
            11 => Gb::ExtendedPictographic,
            12 => Gb::EmojiModifierBase,
            13 => Gb::EmojiModifier,
            14 => Gb::IndicConjunctBreakExtend,
            15 => Gb::IndicConjunctBreakLinkerExtend,
            16 => Gb::IndicConjunctBreakLinkerOther,
            17 => Gb::IndicConjunctBreakConsonant,
            _ => {
                debug_assert!(false, "the generator never writes a class above 17");
                Gb::Other
            }
        }
    }

    /// The raw class number, below 32 (below [`Gb::COUNT`] for every generated word).
    #[inline]
    pub(super) const fn gb_bits(self) -> usize {
        ((self.0 >> 3) & 0x1F) as usize
    }

    /// Whether VS15 or VS16 can follow the scalar (it has a text-style variation sequence).
    pub const fn emoji_vs_base(self) -> bool {
        self.0 & (1 << 8) != 0
    }

    /// The raw word, the unit of the golden dump.
    pub const fn bits(self) -> u16 {
        self.0
    }
}

/// What Ghostty returns above U+10FFFF: width 1, zero in a cluster, class `Other`.
const OUT_OF_RANGE: Props = Props(0b101);

/// The properties of `cp`; total, three array reads inside the range.
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "the generator writes only in-range indices (test `table_indices_stay_in_range`) \
              and `cp` is bounded by the check above"
)]
#[inline]
pub fn props(cp: u32) -> Props {
    if cp > MAX_CODE_POINT {
        return OUT_OF_RANGE;
    }
    let block = usize::from(STAGE1[(cp >> BLOCK_SHIFT) as usize]);
    let index = usize::from(STAGE2[(block << BLOCK_SHIFT) + (cp & BLOCK_MASK) as usize]);
    Props(STAGE3[index])
}

/// The width the printer uses: 1 up to U+00FF (it never reads the table there, so C0 and C1
/// controls count as one cell), else the table's `cell_width`. Everything that must agree with
/// the printer calls this, never `props(cp).cell_width()`.
pub fn print_width(cp: u32) -> u8 {
    if cp <= 0xFF {
        1
    } else {
        props(cp).cell_width()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_indices_stay_in_range() {
        assert!(STAGE1
            .iter()
            .all(|&block| (usize::from(block) << BLOCK_SHIFT) < STAGE2.len()));
        assert!(STAGE2
            .iter()
            .all(|&index| usize::from(index) < STAGE3.len()));
        assert_eq!(STAGE1.len(), 0x11_0000 >> BLOCK_SHIFT);
        assert!(STAGE3.len() <= 256);
    }

    #[test]
    fn unicode_tables_fit_in_budget() {
        let bytes = std::mem::size_of_val(&STAGE1)
            + std::mem::size_of_val(&STAGE2)
            + std::mem::size_of_val(&STAGE3)
            + super::super::grapheme_break::TABLE_BYTES;
        assert!(bytes <= 64 * 1024, "{bytes} bytes");
    }

    #[test]
    fn the_class_decoder_covers_exactly_the_declared_classes() {
        for value in 0..Gb::COUNT as u16 {
            assert_eq!(Props(value << 3).gb() as u16, value);
        }
    }
}
