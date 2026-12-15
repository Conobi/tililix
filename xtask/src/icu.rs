//! Reads the raw Unicode properties from `icu_properties` 2.4.0, the Unicode 18.0.0 data
//! compiled into that crate, and runs the derivation over every code point.

use icu_properties::props as p;
use icu_properties::{
    CodePointMapData, CodePointMapDataBorrowed, CodePointSetData, CodePointSetDataBorrowed,
};

use crate::derive::{derive, Category, DeriveError, EastAsian, Gcb, Incb, RawProps};

/// Unicode version of the pinned `icu_properties` release. ICU4X reports no version, so a
/// test ties this to the `=2.4.0` pin and to Unicode-18-only data.
pub const UNICODE_VERSION: &str = "18.0.0";

/// The pinned `icu_properties` release.
pub const ICU_PROPERTIES_VERSION: &str = "2.4.0";

/// Code points from U+0000 to U+10FFFF.
pub const CODE_POINTS: u32 = 0x11_0000;

/// The eight blocks Ghostty's `IsSymbolComponent` treats as symbols.
const SYMBOL_BLOCKS: [p::Block; 8] = [
    p::Block::Arrows,
    p::Block::Dingbats,
    p::Block::Emoticons,
    p::Block::MiscellaneousSymbols,
    p::Block::EnclosedAlphanumerics,
    p::Block::EnclosedAlphanumericSupplement,
    p::Block::MiscellaneousSymbolsAndPictographs,
    p::Block::TransportAndMapSymbols,
];

/// ICU4X's Grapheme_Cluster_Break values that exist in Unicode 18. The legacy emoji values
/// (`EBase`, `EModifier`, ...) are deliberately absent: meeting one stops the generation.
const GCB: [(p::GraphemeClusterBreak, Gcb); 14] = [
    (p::GraphemeClusterBreak::Other, Gcb::Other),
    (p::GraphemeClusterBreak::Prepend, Gcb::Prepend),
    (p::GraphemeClusterBreak::Extend, Gcb::Extend),
    (p::GraphemeClusterBreak::SpacingMark, Gcb::SpacingMark),
    (p::GraphemeClusterBreak::L, Gcb::L),
    (p::GraphemeClusterBreak::V, Gcb::V),
    (p::GraphemeClusterBreak::T, Gcb::T),
    (p::GraphemeClusterBreak::LV, Gcb::Lv),
    (p::GraphemeClusterBreak::LVT, Gcb::Lvt),
    (p::GraphemeClusterBreak::ZWJ, Gcb::Zwj),
    (
        p::GraphemeClusterBreak::RegionalIndicator,
        Gcb::RegionalIndicator,
    ),
    (p::GraphemeClusterBreak::Control, Gcb::Control),
    (p::GraphemeClusterBreak::CR, Gcb::Cr),
    (p::GraphemeClusterBreak::LF, Gcb::Lf),
];

/// The ICU4X property lookups, borrowed from the data compiled into the crate.
pub struct Source {
    category: CodePointMapDataBorrowed<'static, p::GeneralCategory>,
    width: CodePointMapDataBorrowed<'static, p::EastAsianWidth>,
    gcb: CodePointMapDataBorrowed<'static, p::GraphemeClusterBreak>,
    incb: CodePointMapDataBorrowed<'static, p::IndicConjunctBreak>,
    block: CodePointMapDataBorrowed<'static, p::Block>,
    default_ignorable: CodePointSetDataBorrowed<'static>,
    emoji_modifier: CodePointSetDataBorrowed<'static>,
    emoji_modifier_base: CodePointSetDataBorrowed<'static>,
    extended_pictographic: CodePointSetDataBorrowed<'static>,
}

impl Default for Source {
    fn default() -> Self {
        Self::new()
    }
}

impl Source {
    /// Opens every property; the data is compiled in, so this never fails or reads a file.
    pub fn new() -> Source {
        Source {
            category: CodePointMapData::<p::GeneralCategory>::new(),
            width: CodePointMapData::<p::EastAsianWidth>::new(),
            gcb: CodePointMapData::<p::GraphemeClusterBreak>::new(),
            incb: CodePointMapData::<p::IndicConjunctBreak>::new(),
            block: CodePointMapData::<p::Block>::new(),
            default_ignorable: CodePointSetData::new::<p::DefaultIgnorableCodePoint>(),
            emoji_modifier: CodePointSetData::new::<p::EmojiModifier>(),
            emoji_modifier_base: CodePointSetData::new::<p::EmojiModifierBase>(),
            extended_pictographic: CodePointSetData::new::<p::ExtendedPictographic>(),
        }
    }

    /// The raw row of `cp`. `emoji_vs_text_base` comes from the variation sequence list, which
    /// ICU4X does not carry.
    pub fn raw(&self, cp: u32, emoji_vs_text_base: bool) -> Result<RawProps, DeriveError> {
        let gcb = self.gcb.get32(cp);
        let gcb = GCB
            .iter()
            .find(|(icu, _)| *icu == gcb)
            .map(|&(_, ours)| ours)
            .ok_or(DeriveError {
                cp,
                what: "a Grapheme_Cluster_Break value that Unicode 18 does not use",
            })?;
        let incb = self.incb.get32(cp);
        let incb = if incb == p::IndicConjunctBreak::None {
            Incb::None
        } else if incb == p::IndicConjunctBreak::Extend {
            Incb::Extend
        } else if incb == p::IndicConjunctBreak::Linker {
            Incb::Linker
        } else if incb == p::IndicConjunctBreak::Consonant {
            Incb::Consonant
        } else {
            return Err(DeriveError {
                cp,
                what: "an unknown Indic_Conjunct_Break value",
            });
        };
        let width = self.width.get32(cp);
        let east_asian_width = if width == p::EastAsianWidth::Wide {
            EastAsian::Wide
        } else if width == p::EastAsianWidth::Fullwidth {
            EastAsian::Fullwidth
        } else {
            EastAsian::Other
        };
        Ok(RawProps {
            category: category(self.category.get32(cp)),
            east_asian_width,
            gcb,
            incb,
            default_ignorable: self.default_ignorable.contains32(cp),
            emoji_modifier: self.emoji_modifier.contains32(cp),
            emoji_modifier_base: self.emoji_modifier_base.contains32(cp),
            extended_pictographic: self.extended_pictographic.contains32(cp),
            symbol_block: SYMBOL_BLOCKS.contains(&self.block.get32(cp)),
            emoji_vs_text_base,
        })
    }

    /// Whether `cp` has a General_Category other than Cn (unassigned).
    pub fn is_assigned(&self, cp: u32) -> bool {
        self.category.get32(cp) != p::GeneralCategory::Unassigned
    }
}

/// The categories the derivation tells apart; everything else is `Other`.
fn category(value: p::GeneralCategory) -> Category {
    if value == p::GeneralCategory::Control {
        Category::Control
    } else if value == p::GeneralCategory::Surrogate {
        Category::Surrogate
    } else if value == p::GeneralCategory::LineSeparator {
        Category::LineSeparator
    } else if value == p::GeneralCategory::ParagraphSeparator {
        Category::ParagraphSeparator
    } else if value == p::GeneralCategory::NonspacingMark {
        Category::NonspacingMark
    } else if value == p::GeneralCategory::EnclosingMark {
        Category::EnclosingMark
    } else if value == p::GeneralCategory::PrivateUse {
        Category::PrivateUse
    } else {
        Category::Other
    }
}

/// Whether `cp` lies in one of the sorted, disjoint, inclusive `ranges`.
pub fn in_ranges(ranges: &[(u32, u32)], cp: u32) -> bool {
    let index = ranges.partition_point(|&(_, last)| last < cp);
    ranges.get(index).is_some_and(|&(first, _)| first <= cp)
}

/// The derived words of every code point, and the sentinel count of assigned ones.
pub struct Computed {
    /// One property word per code point, U+0000 first.
    pub words: Vec<u16>,
    /// Code points whose General_Category is not Cn.
    pub assigned: u32,
}

/// Derives the word of every code point from the ICU4X data and the variation list.
pub fn compute(emoji_vs: &[(u32, u32)]) -> Result<Computed, DeriveError> {
    let source = Source::new();
    let mut words = Vec::with_capacity(CODE_POINTS as usize);
    let mut assigned = 0;
    for cp in 0..CODE_POINTS {
        let raw = source.raw(cp, in_ranges(emoji_vs, cp))?;
        words.push(derive(cp, &raw)?.pack());
        if source.is_assigned(cp) {
            assigned += 1;
        }
    }
    Ok(Computed { words, assigned })
}
