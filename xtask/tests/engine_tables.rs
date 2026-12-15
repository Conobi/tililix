//! The engine's table against the generator's derivation and against the raw properties,
//! for every code point.

use std::collections::HashSet;
use std::fs;
use std::sync::OnceLock;

use tililix_engine::unicode::props;
use xtask::derive::{derive, Category, Gcb, RawProps};
use xtask::emoji_vs::parse_rendered;
use xtask::gen_unicode::{repo_root, EMOJI_VS_FILE};
use xtask::icu::{in_ranges, Source, CODE_POINTS};

/// The raw row of every code point, computed once per test binary.
fn rows() -> &'static [RawProps] {
    static ROWS: OnceLock<Vec<RawProps>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let text = fs::read_to_string(repo_root().join(EMOJI_VS_FILE)).expect("emoji_vs.rs");
        let ranges = parse_rendered(&text).expect("parse");
        let source = Source::new();
        (0..CODE_POINTS)
            .map(|cp| source.raw(cp, in_ranges(&ranges, cp)).expect("raw row"))
            .collect()
    })
}

#[test]
fn the_engine_table_equals_the_derivation_for_every_code_point() {
    let mut classes = HashSet::new();
    for (cp, raw) in (0..CODE_POINTS).zip(rows()) {
        let derived = derive(cp, raw).expect("derive");
        let got = props(cp);
        assert_eq!(got.bits(), derived.pack(), "U+{cp:04X}");
        if classes.insert(derived.gb as u8) {
            // Same variant, same discriminant: the engine decodes what the generator wrote.
            // Names differ only in case (`LV` in the engine, `Lv` here).
            assert_eq!(
                got.gb() as u8,
                derived.gb as u8,
                "class {}",
                derived.gb as u8
            );
            assert!(
                format!("{:?}", got.gb()).eq_ignore_ascii_case(&format!("{:?}", derived.gb)),
                "class {}",
                derived.gb as u8
            );
        }
    }
    assert_eq!(classes.len(), 18, "every class occurs in Unicode 18");
}

#[test]
fn u20e3_and_every_mn_me_have_cell_width_zero() {
    assert_eq!(props(0x20E3).cell_width(), 0);
    let mut marks = 0;
    for (cp, raw) in (0..CODE_POINTS).zip(rows()) {
        if matches!(
            raw.category,
            Category::NonspacingMark | Category::EnclosingMark
        ) {
            marks += 1;
            assert_eq!(props(cp).cell_width(), 0, "U+{cp:04X}");
        }
        if matches!(raw.gcb, Gcb::V | Gcb::T) {
            assert_eq!(props(cp).cell_width(), 0, "Hangul V/T U+{cp:04X}");
        }
    }
    assert!(marks > 1_000, "{marks} marks");
}

#[test]
fn emoji_modifier_and_prepend_keep_standalone_width() {
    let mut modifiers = 0;
    let mut prepends = 0;
    for (cp, raw) in (0..CODE_POINTS).zip(rows()) {
        if raw.emoji_modifier {
            modifiers += 1;
            assert_eq!(props(cp).cell_width(), 2, "emoji modifier U+{cp:04X}");
        }
        let printable = !raw.default_ignorable
            && !matches!(raw.category, Category::Control | Category::Surrogate);
        if raw.gcb == Gcb::Prepend && printable {
            prepends += 1;
            assert!(
                props(cp).cell_width() >= 1,
                "Prepend U+{cp:04X} must not vanish alone"
            );
        }
    }
    assert_eq!(modifiers, 5, "U+1F3FB..U+1F3FF");
    assert!(prepends > 5, "{prepends} prepend scalars");
}
