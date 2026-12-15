//! The port of uucode's derivation on hand-made rows, independent of ICU4X.

use xtask::derive::{derive, Category, Derived, EastAsian, Gb, Gcb, Incb, RawProps};

/// The derived row of `cp` described by `raw`.
fn row(cp: u32, raw: RawProps) -> Derived {
    derive(cp, &raw).unwrap_or_else(|e| panic!("U+{cp:04X}: {e}"))
}

#[test]
fn derive_matches_uucode_on_hand_made_rows() {
    // (code point, raw row, cell_width, zero_in_grapheme, class)
    let cases = [
        // 'A'
        (0x41, RawProps::default(), 1, false, Gb::Other),
        // U+0000, a control: width 0, class folded to Other
        (
            0x0,
            RawProps {
                category: Category::Control,
                gcb: Gcb::Control,
                ..RawProps::default()
            },
            0,
            true,
            Gb::Other,
        ),
        // U+0301 combining acute: Mn, InCB Extend
        (
            0x301,
            RawProps {
                category: Category::NonspacingMark,
                gcb: Gcb::Extend,
                incb: Incb::Extend,
                ..RawProps::default()
            },
            0,
            true,
            Gb::IndicConjunctBreakExtend,
        ),
        // U+200B zero width space: Cf, default ignorable, Control
        (
            0x200B,
            RawProps {
                default_ignorable: true,
                gcb: Gcb::Control,
                ..RawProps::default()
            },
            0,
            true,
            Gb::Other,
        ),
        // U+00AD soft hyphen: default ignorable but forced to one cell
        (
            0xAD,
            RawProps {
                default_ignorable: true,
                gcb: Gcb::Control,
                ..RawProps::default()
            },
            1,
            false,
            Gb::Other,
        ),
        // U+20E3 combining keycap: Me, so zero in a cluster and cell width 0 (not 2)
        (
            0x20E3,
            RawProps {
                category: Category::EnclosingMark,
                gcb: Gcb::Extend,
                incb: Incb::Extend,
                ..RawProps::default()
            },
            0,
            true,
            Gb::IndicConjunctBreakExtend,
        ),
        // U+1F3FB emoji modifier: zero in a cluster, but keeps its standalone width 2
        (
            0x1F3FB,
            RawProps {
                east_asian_width: EastAsian::Wide,
                gcb: Gcb::Extend,
                incb: Incb::Extend,
                emoji_modifier: true,
                ..RawProps::default()
            },
            2,
            true,
            Gb::EmojiModifier,
        ),
        // U+0600 Prepend: zero in a cluster, keeps width 1
        (
            0x600,
            RawProps {
                gcb: Gcb::Prepend,
                ..RawProps::default()
            },
            1,
            true,
            Gb::Prepend,
        ),
        // U+1100 Hangul L (wide) and U+1161 Hangul V (zero in a cluster)
        (
            0x1100,
            RawProps {
                east_asian_width: EastAsian::Wide,
                gcb: Gcb::L,
                ..RawProps::default()
            },
            2,
            false,
            Gb::L,
        ),
        (
            0x1161,
            RawProps {
                gcb: Gcb::V,
                ..RawProps::default()
            },
            0,
            true,
            Gb::V,
        ),
        // U+2E3B three-em dash: standalone 3, clamped to 2
        (0x2E3B, RawProps::default(), 2, false, Gb::Other),
        // U+3000 ideographic space
        (
            0x3000,
            RawProps {
                east_asian_width: EastAsian::Fullwidth,
                ..RawProps::default()
            },
            2,
            false,
            Gb::Other,
        ),
        // U+1F1E6 regional indicator: width 2 by class
        (
            0x1F1E6,
            RawProps {
                gcb: Gcb::RegionalIndicator,
                ..RawProps::default()
            },
            2,
            false,
            Gb::RegionalIndicator,
        ),
        // U+D800 surrogate and U+2028 line separator
        (
            0xD800,
            RawProps {
                category: Category::Surrogate,
                ..RawProps::default()
            },
            0,
            true,
            Gb::Other,
        ),
        (
            0x2028,
            RawProps {
                category: Category::LineSeparator,
                ..RawProps::default()
            },
            0,
            true,
            Gb::Other,
        ),
        // U+0903 spacing mark
        (
            0x903,
            RawProps {
                gcb: Gcb::SpacingMark,
                ..RawProps::default()
            },
            1,
            false,
            Gb::SpacingMark,
        ),
        // U+094D virama (Linker, Extend), U+1CF5 (Linker, Other), U+0915 (Consonant)
        (
            0x94D,
            RawProps {
                category: Category::NonspacingMark,
                gcb: Gcb::Extend,
                incb: Incb::Linker,
                ..RawProps::default()
            },
            0,
            true,
            Gb::IndicConjunctBreakLinkerExtend,
        ),
        (
            0x1CF5,
            RawProps {
                incb: Incb::Linker,
                ..RawProps::default()
            },
            1,
            false,
            Gb::IndicConjunctBreakLinkerOther,
        ),
        (
            0x915,
            RawProps {
                incb: Incb::Consonant,
                ..RawProps::default()
            },
            1,
            false,
            Gb::IndicConjunctBreakConsonant,
        ),
        // U+200D ZWJ and U+200C ZWNJ
        (
            0x200D,
            RawProps {
                default_ignorable: true,
                gcb: Gcb::Zwj,
                incb: Incb::Extend,
                ..RawProps::default()
            },
            0,
            true,
            Gb::Zwj,
        ),
        (
            0x200C,
            RawProps {
                default_ignorable: true,
                gcb: Gcb::Extend,
                ..RawProps::default()
            },
            0,
            true,
            Gb::Zwnj,
        ),
    ];
    for (cp, raw, cell_width, zero, gb) in cases {
        let got = row(cp, raw);
        assert_eq!(
            (got.cell_width, got.zero_in_grapheme, got.gb),
            (cell_width, zero, gb),
            "U+{cp:04X}"
        );
    }
}

#[test]
fn derive_sets_the_variation_selector_and_symbol_bits() {
    let emoji = row(
        0x231A,
        RawProps {
            east_asian_width: EastAsian::Wide,
            extended_pictographic: true,
            emoji_vs_text_base: true,
            symbol_block: false,
            ..RawProps::default()
        },
    );
    assert_eq!(
        (emoji.cell_width, emoji.gb, emoji.emoji_vs_base),
        (2, Gb::ExtendedPictographic, true)
    );
    let private = row(
        0xE000,
        RawProps {
            category: Category::PrivateUse,
            ..RawProps::default()
        },
    );
    assert!(private.is_symbol && !private.emoji_vs_base);
    let arrows = row(
        0x2190,
        RawProps {
            symbol_block: true,
            ..RawProps::default()
        },
    );
    assert!(arrows.is_symbol);
    assert!(!row(0x41, RawProps::default()).is_symbol);
}

#[test]
#[allow(clippy::unusual_byte_groupings, reason = "fields of a packed word")]
fn pack_uses_the_layout_of_ghosttys_properties() {
    let d = Derived {
        cell_width: 2,
        zero_in_grapheme: true,
        gb: Gb::IndicConjunctBreakConsonant,
        emoji_vs_base: true,
        is_symbol: true,
    };
    // width bits 0..1, zero bit 2, class bits 3..7 (17), vs bit 8, nothing above.
    assert_eq!(d.pack(), 0b1_10001_1_10);
    assert_eq!(Gb::Other as u8, 0);
    assert_eq!(Gb::IndicConjunctBreakConsonant as u8, 17);
}

#[test]
fn unhandled_combinations_fail_the_generation() {
    let extend_without_incb = RawProps {
        gcb: Gcb::Extend,
        ..RawProps::default()
    };
    assert!(
        derive(0x1234, &extend_without_incb).is_err(),
        "only U+200C is Extend with InCB None"
    );
    let modifier_not_extend = RawProps {
        emoji_modifier: true,
        ..RawProps::default()
    };
    assert!(derive(0x1F3FB, &modifier_not_extend).is_err());
    let linker_spacing = RawProps {
        incb: Incb::Linker,
        gcb: Gcb::SpacingMark,
        ..RawProps::default()
    };
    assert!(derive(0x1234, &linker_spacing).is_err());
    let base_without_pictographic = RawProps {
        emoji_modifier_base: true,
        ..RawProps::default()
    };
    assert!(derive(0x261D, &base_without_pictographic).is_err());
}
