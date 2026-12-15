//! The ICU4X adapter reads the raw Unicode 18.0.0 properties the derivation needs.

use xtask::derive::{Category, EastAsian, Gcb, Incb, RawProps};
use xtask::icu::{in_ranges, Source, ICU_PROPERTIES_VERSION, UNICODE_VERSION};

fn raw(cp: u32) -> RawProps {
    Source::new()
        .raw(cp, false)
        .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn the_version_constants_name_the_pinned_release() {
    assert_eq!(ICU_PROPERTIES_VERSION, "2.4.0");
    assert_eq!(UNICODE_VERSION, "18.0.0");
}

#[test]
fn plain_and_wide_and_control_scalars_read_back() {
    assert_eq!(raw(0x41), RawProps::default());
    assert_eq!(raw(0x4E00).east_asian_width, EastAsian::Wide);
    assert_eq!(raw(0xFF21).east_asian_width, EastAsian::Fullwidth);
    assert_eq!(raw(0x0).category, Category::Control);
    assert_eq!(raw(0x0).gcb, Gcb::Control);
    assert_eq!(raw(0xD800).category, Category::Surrogate);
    assert_eq!(raw(0xE000).category, Category::PrivateUse);
    assert_eq!(raw(0x2028).category, Category::LineSeparator);
    assert_eq!(raw(0x2029).category, Category::ParagraphSeparator);
    assert_eq!(raw(0x301).category, Category::NonspacingMark);
    assert_eq!(raw(0x20E3).category, Category::EnclosingMark);
}

#[test]
fn grapheme_and_conjunct_classes_read_back() {
    assert_eq!(
        (raw(0x200D).gcb, raw(0x200D).incb),
        (Gcb::Zwj, Incb::Extend)
    );
    assert_eq!(
        (raw(0x200C).gcb, raw(0x200C).incb),
        (Gcb::Extend, Incb::None)
    );
    assert_eq!(
        (raw(0x94D).gcb, raw(0x94D).incb),
        (Gcb::Extend, Incb::Linker)
    );
    assert_eq!(
        (raw(0x915).gcb, raw(0x915).incb),
        (Gcb::Other, Incb::Consonant)
    );
    assert_eq!(raw(0x1F1E6).gcb, Gcb::RegionalIndicator);
    assert_eq!(raw(0x1100).gcb, Gcb::L);
    assert_eq!(raw(0x600).gcb, Gcb::Prepend);
}

#[test]
fn unicode_18_data_is_what_the_pin_provides() {
    // Linker characters whose Grapheme_Cluster_Break is Other: the case that makes
    // `IndicConjunctBreakLinkerOther` exist, and new in Unicode 18.0.0.
    for cp in [0x1CF5, 0x1CF6, 0x11A3A] {
        let r = raw(cp);
        assert_eq!((r.gcb, r.incb), (Gcb::Other, Incb::Linker), "U+{cp:04X}");
    }
}

#[test]
fn emoji_properties_and_symbol_blocks_read_back() {
    let modifier = raw(0x1F3FB);
    assert!(modifier.emoji_modifier && modifier.gcb == Gcb::Extend);
    let base = raw(0x261D);
    assert!(base.emoji_modifier_base && base.extended_pictographic);
    assert!(raw(0x231A).extended_pictographic);
    assert!(raw(0xAD).default_ignorable);
    assert!(raw(0x2190).symbol_block, "arrows");
    assert!(raw(0x1F600).symbol_block, "emoticons");
    assert!(!raw(0x41).symbol_block);
    let marked = Source::new().raw(0x231A, true).expect("raw");
    assert!(marked.emoji_vs_text_base);
}

#[test]
fn assigned_means_a_category_other_than_unassigned() {
    let source = Source::new();
    assert!(source.is_assigned(0x41));
    assert!(source.is_assigned(0xD800), "surrogates are assigned (Cs)");
    assert!(!source.is_assigned(0x378), "U+0378 is unassigned");
}

#[test]
fn in_ranges_finds_members_and_only_members() {
    let ranges = [(3, 5), (10, 10), (20, 30)];
    for cp in [3, 4, 5, 10, 20, 25, 30] {
        assert!(in_ranges(&ranges, cp), "{cp}");
    }
    for cp in [0, 2, 6, 9, 11, 19, 31, u32::MAX] {
        assert!(!in_ranges(&ranges, cp), "{cp}");
    }
    assert!(!in_ranges(&[], 5));
}
