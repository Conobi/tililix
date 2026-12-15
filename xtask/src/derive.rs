//! The width and grapheme-break derivation, one pure function over a plain row of raw
//! Unicode properties, so it is tested without ICU4X.
//!
//! A port of uucode's `Wcwidth`, `GraphemeBreakDerived` and `GraphemeBreakNoControlComponent`
//! and of Ghostty's `WidthComponent` and `IsSymbolComponent` (uucode 0.2.0, commit
//! `1fb73433`; Ghostty `src/build/uucode_config.zig`). The order of the checks matters and
//! follows the Zig source.

use std::fmt;

/// The General_Category values the derivation tells apart.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Category {
    /// Cc.
    Control,
    /// Cs.
    Surrogate,
    /// Zl.
    LineSeparator,
    /// Zp.
    ParagraphSeparator,
    /// Mn.
    NonspacingMark,
    /// Me.
    EnclosingMark,
    /// Co.
    PrivateUse,
    /// Every other value.
    #[default]
    Other,
}

/// East_Asian_Width reduced to what the width rule reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EastAsian {
    /// W.
    Wide,
    /// F.
    Fullwidth,
    /// Every other value (ambiguous counts as one cell).
    #[default]
    Other,
}

/// Grapheme_Cluster_Break as the UCD names it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[allow(missing_docs)]
pub enum Gcb {
    #[default]
    Other,
    Prepend,
    Extend,
    SpacingMark,
    L,
    V,
    T,
    Lv,
    Lvt,
    Zwj,
    RegionalIndicator,
    Control,
    Cr,
    Lf,
}

/// Indic_Conjunct_Break.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[allow(missing_docs)]
pub enum Incb {
    #[default]
    None,
    Extend,
    Linker,
    Consonant,
}

/// One code point's raw properties, as read from the Unicode data.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[allow(missing_docs)]
pub struct RawProps {
    pub category: Category,
    pub east_asian_width: EastAsian,
    pub gcb: Gcb,
    pub incb: Incb,
    pub default_ignorable: bool,
    pub emoji_modifier: bool,
    pub emoji_modifier_base: bool,
    pub extended_pictographic: bool,
    /// In one of Ghostty's eight symbol blocks (arrows, dingbats, emoticons, ...).
    pub symbol_block: bool,
    /// Has a text-style (VS15) line in `emoji-variation-sequences.txt`.
    pub emoji_vs_text_base: bool,
}

/// The grapheme-break class stored in a property word. The discriminants are the engine's
/// `Gb` values (a test compares the names), in uucode's declaration order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
#[allow(missing_docs)]
pub enum Gb {
    Other = 0,
    Prepend = 1,
    RegionalIndicator = 2,
    SpacingMark = 3,
    L = 4,
    V = 5,
    T = 6,
    Lv = 7,
    Lvt = 8,
    Zwj = 9,
    Zwnj = 10,
    ExtendedPictographic = 11,
    EmojiModifierBase = 12,
    EmojiModifier = 13,
    IndicConjunctBreakExtend = 14,
    IndicConjunctBreakLinkerExtend = 15,
    IndicConjunctBreakLinkerOther = 16,
    IndicConjunctBreakConsonant = 17,
}

/// What the generator keeps for one code point.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Derived {
    /// Cells the printer gives the scalar: 0, 1 or 2.
    pub cell_width: u8,
    /// Whether the scalar adds no width when it continues a cluster.
    pub zero_in_grapheme: bool,
    /// Grapheme-break class.
    pub gb: Gb,
    /// Whether a variation selector can follow the scalar.
    pub emoji_vs_base: bool,
    /// Derived like Ghostty does but not stored in the engine's table.
    pub is_symbol: bool,
}

impl Derived {
    /// The 16-bit word of Ghostty's packed `Properties`: width in bits 0 and 1, zero-in-grapheme
    /// in bit 2, class in bits 3 to 7, variation-selector eligibility in bit 8.
    pub fn pack(self) -> u16 {
        u16::from(self.cell_width)
            | (u16::from(self.zero_in_grapheme) << 2)
            | (u16::from(self.gb as u8) << 3)
            | (u16::from(self.emoji_vs_base) << 8)
    }
}

/// A raw row the derivation has no rule for; generation stops instead of guessing.
#[derive(Debug, PartialEq, Eq)]
pub struct DeriveError {
    /// The offending code point.
    pub cp: u32,
    /// Which combination was not handled.
    pub what: &'static str,
}

impl fmt::Display for DeriveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "U+{:04X}: {}", self.cp, self.what)
    }
}

impl std::error::Error for DeriveError {}

fn unhandled(cp: u32, what: &'static str) -> Result<Gb, DeriveError> {
    Err(DeriveError { cp, what })
}

/// The grapheme-break class with Control, CR and LF folded into `Other`, in uucode's order:
/// emoji modifier, emoji modifier base, extended pictographic, then Indic_Conjunct_Break.
fn grapheme_break(cp: u32, raw: &RawProps) -> Result<Gb, DeriveError> {
    if raw.emoji_modifier {
        return match raw.gcb {
            Gcb::Extend => Ok(Gb::EmojiModifier),
            _ => unhandled(cp, "Emoji_Modifier without Grapheme_Cluster_Break=Extend"),
        };
    }
    if raw.emoji_modifier_base {
        return match (raw.gcb, raw.extended_pictographic) {
            (Gcb::Other, true) => Ok(Gb::EmojiModifierBase),
            _ => unhandled(cp, "Emoji_Modifier_Base that is not an Other pictograph"),
        };
    }
    if raw.extended_pictographic {
        return match raw.gcb {
            Gcb::Other => Ok(Gb::ExtendedPictographic),
            _ => unhandled(
                cp,
                "Extended_Pictographic without Grapheme_Cluster_Break=Other",
            ),
        };
    }
    match raw.incb {
        Incb::None => match raw.gcb {
            Gcb::Extend if cp == 0x200C => Ok(Gb::Zwnj),
            Gcb::Extend => unhandled(
                cp,
                "Extend with Indic_Conjunct_Break=None other than U+200C",
            ),
            Gcb::Other | Gcb::Control | Gcb::Cr | Gcb::Lf => Ok(Gb::Other),
            Gcb::Prepend => Ok(Gb::Prepend),
            Gcb::SpacingMark => Ok(Gb::SpacingMark),
            Gcb::L => Ok(Gb::L),
            Gcb::V => Ok(Gb::V),
            Gcb::T => Ok(Gb::T),
            Gcb::Lv => Ok(Gb::Lv),
            Gcb::Lvt => Ok(Gb::Lvt),
            Gcb::Zwj => Ok(Gb::Zwj),
            Gcb::RegionalIndicator => Ok(Gb::RegionalIndicator),
        },
        Incb::Extend => match (cp, raw.gcb) {
            (0x200D, Gcb::Zwj) => Ok(Gb::Zwj),
            (_, Gcb::Extend) => Ok(Gb::IndicConjunctBreakExtend),
            _ => unhandled(cp, "InCB Extend that is neither U+200D nor Grapheme_Extend"),
        },
        Incb::Linker => match raw.gcb {
            Gcb::Extend => Ok(Gb::IndicConjunctBreakLinkerExtend),
            Gcb::Other => Ok(Gb::IndicConjunctBreakLinkerOther),
            _ => unhandled(cp, "InCB Linker with a class other than Extend or Other"),
        },
        Incb::Consonant => match raw.gcb {
            Gcb::Other => Ok(Gb::IndicConjunctBreakConsonant),
            _ => unhandled(
                cp,
                "InCB Consonant with Grapheme_Cluster_Break other than Other",
            ),
        },
    }
}

/// uucode's `wcwidth_standalone` before the U+20E3 override: 0, 1, 2 or 3.
fn raw_width(cp: u32, raw: &RawProps, gb: Gb) -> u8 {
    if matches!(
        raw.category,
        Category::Control
            | Category::Surrogate
            | Category::LineSeparator
            | Category::ParagraphSeparator
    ) {
        return 0;
    }
    if cp == 0xAD {
        return 1;
    }
    if raw.default_ignorable {
        return 0;
    }
    match cp {
        0x2E3A => return 2,
        0x2E3B => return 3,
        _ => {}
    }
    let wide = matches!(raw.east_asian_width, EastAsian::Wide | EastAsian::Fullwidth);
    if wide || gb == Gb::RegionalIndicator {
        2
    } else {
        1
    }
}

/// Derives the stored fields of one code point from its raw properties.
pub fn derive(cp: u32, raw: &RawProps) -> Result<Derived, DeriveError> {
    let gb = grapheme_break(cp, raw)?;
    let width = raw_width(cp, raw, gb);
    let standalone = if cp == 0x20E3 { 2 } else { width };
    let zero_in_grapheme = width == 0
        || raw.emoji_modifier
        || matches!(
            raw.category,
            Category::NonspacingMark | Category::EnclosingMark
        )
        || matches!(gb, Gb::V | Gb::T | Gb::Prepend);
    // Emoji modifiers and Prepend scalars keep their standalone width so they do not vanish
    // when printed alone (Ghostty's `WidthComponent`).
    let cell_width = if zero_in_grapheme && !raw.emoji_modifier && gb != Gb::Prepend {
        0
    } else {
        standalone.min(2)
    };
    Ok(Derived {
        cell_width,
        zero_in_grapheme,
        gb,
        emoji_vs_base: raw.emoji_vs_text_base,
        is_symbol: raw.category == Category::PrivateUse || raw.symbol_block,
    })
}
