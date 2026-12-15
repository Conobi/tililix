//! Hand-written property tests: anchors of the spec's edge-case table, the gates and the
//! invariants of the generated table.

use tililix_engine::unicode::{print_width, props, Gb};

#[test]
fn ascii_fast_path_matches_the_tables() {
    for cp in 0x20_u32..=0x7E {
        let p = props(cp);
        assert_eq!(p.cell_width(), 1, "U+{cp:04X}");
        assert!(!p.zero_in_grapheme(), "U+{cp:04X}");
        assert_eq!(p.gb(), Gb::Other, "U+{cp:04X}");
        // `#`, `*` and the digits have variation sequences (keycaps); nothing else does.
        let keycap_base = matches!(cp, 0x23 | 0x2A | 0x30..=0x39);
        assert_eq!(p.emoji_vs_base(), keycap_base, "U+{cp:04X}");
    }
}

#[test]
fn codepoints_above_the_range_use_ghosttys_default() {
    for cp in [0x11_0000, 0x20_0000, u32::MAX] {
        let p = props(cp);
        assert_eq!(p.cell_width(), 1, "{cp:#X}");
        assert!(p.zero_in_grapheme(), "{cp:#X}");
        assert_eq!(p.gb(), Gb::Other, "{cp:#X}");
        assert!(!p.emoji_vs_base(), "{cp:#X}");
    }
}

#[test]
fn surrogates_and_controls_have_cell_width_zero_in_the_raw_table() {
    for cp in (0xD800_u32..=0xDFFF).chain(0..=0x1F).chain(0x7F..=0x9F) {
        assert_eq!(props(cp).cell_width(), 0, "U+{cp:04X}");
        assert_eq!(props(cp).gb(), Gb::Other, "U+{cp:04X}");
    }
}

#[test]
fn print_width_gate_covers_c1() {
    for cp in 0_u32..=0xFF {
        assert_eq!(
            print_width(cp),
            1,
            "U+{cp:04X}: the printer never reads the table up to 0xFF"
        );
    }
    assert_eq!(props(0x85).cell_width(), 0, "the raw table keeps C1 at 0");
    assert_eq!(print_width(0x301), 0);
    assert_eq!(print_width(0x4E00), 2);
    assert_eq!(print_width(0x1F600), 2);
    assert_eq!(print_width(0x11_0000), 1);
}

#[test]
fn spec_edge_cases_have_their_widths_and_classes() {
    // (code point, cell_width, zero_in_grapheme, class)
    let anchors = [
        (0xAD, 1, false, Gb::Other),
        (0x200B, 0, true, Gb::Other),
        (0x2060, 0, true, Gb::Other),
        (0xFEFF, 0, true, Gb::Other),
        (0x3000, 2, false, Gb::Other),
        (0x4E00, 2, false, Gb::Other),
        (0xFF21, 2, false, Gb::Other),
        (0x1F1E6, 2, false, Gb::RegionalIndicator),
        (0x2E3B, 2, false, Gb::Other),
        (0x20E3, 0, true, Gb::IndicConjunctBreakExtend),
        (0x1F3FB, 2, true, Gb::EmojiModifier),
        (0x1F3FF, 2, true, Gb::EmojiModifier),
        (0x600, 1, true, Gb::Prepend),
        (0x301, 0, true, Gb::IndicConjunctBreakExtend),
        (0x1100, 2, false, Gb::L),
        (0x1161, 0, true, Gb::V),
        (0x11A8, 0, true, Gb::T),
        (0xAC00, 2, false, Gb::LV),
        (0xAC01, 2, false, Gb::LVT),
        (0x200D, 0, true, Gb::Zwj),
        (0x200C, 0, true, Gb::Zwnj),
        (0x2764, 1, false, Gb::ExtendedPictographic),
        (0x261D, 1, false, Gb::EmojiModifierBase),
        (0x94D, 0, true, Gb::IndicConjunctBreakLinkerExtend),
        (0x1CF5, 1, false, Gb::IndicConjunctBreakLinkerOther),
        (0x915, 1, false, Gb::IndicConjunctBreakConsonant),
        (0x903, 1, false, Gb::SpacingMark),
    ];
    for (cp, width, zero, gb) in anchors {
        let p = props(cp);
        assert_eq!(
            (p.cell_width(), p.zero_in_grapheme(), p.gb()),
            (width, zero, gb),
            "U+{cp:04X}"
        );
    }
}

#[test]
fn variation_selector_anchors_from_ghosttys_tests() {
    assert!(
        props(0x231A).emoji_vs_base(),
        "U+231A is Emoji_Presentation and still has a text variant"
    );
    assert!(props(0x2764).emoji_vs_base());
    assert!(!props(0x41).emoji_vs_base());
}

#[test]
fn generated_tables_contain_only_valid_gb_values() {
    for cp in 0..0x11_0000_u32 {
        let bits = props(cp).bits();
        assert!(
            bits >> 9 == 0,
            "U+{cp:04X}: padding bits set in {bits:#06x}"
        );
        assert!(
            (bits >> 3) & 0x1F < Gb::COUNT as u16,
            "U+{cp:04X}: class {} out of range",
            (bits >> 3) & 0x1F
        );
        assert!(bits & 0b11 <= 2, "U+{cp:04X}: width 3");
    }
}
