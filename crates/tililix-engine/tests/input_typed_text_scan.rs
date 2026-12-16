//! `classify_typed_text` equals the reference filter at every alignment of a special byte
//! against the scan's 8-byte word, and at every size up to a megabyte.

mod input_support;

use std::borrow::Cow;

use input_support::{cases, hostile_string};
use proptest::prelude::*;
use tililix_engine::input::{classify_typed_text, TypedText};

/// The rule, written as a filter: `None` stands for `Paste`.
fn reference(text: &str) -> Option<String> {
    if text.contains(['\n', '\r', '\t']) {
        None
    } else {
        Some(text.chars().filter(|c| !c.is_control()).collect())
    }
}

fn outcome(text: &str) -> Option<String> {
    match classify_typed_text(text) {
        TypedText::Text(t) => Some(t.into_owned()),
        TypedText::Paste => None,
    }
}

/// Every C0, DEL and C1 scalar, the Latin-1 scalars whose UTF-8 also starts with 0xC2
/// (U+00A0 to U+00BF, which the scan must keep), and neighbours of every width.
fn specials() -> Vec<char> {
    let mut all: Vec<char> = (0u32..=0x1F)
        .chain(0x7F..=0xBF)
        .filter_map(char::from_u32)
        .collect();
    all.extend(['~', ' ', 'é', 'Ā', '日', '😀']);
    all
}

#[test]
fn a_special_scalar_at_every_offset_against_every_tail() {
    for (filler, offsets) in [("x", 24), ("é", 8), ("日", 8), ("😀", 8)] {
        for offset in 0..=offsets {
            for tail in 0..=17 {
                for special in specials() {
                    let text = format!("{}{special}{}", filler.repeat(offset), "y".repeat(tail));
                    assert_eq!(outcome(&text), reference(&text), "{text:?}");
                }
            }
        }
    }
}

#[test]
fn two_special_scalars_at_every_pair_of_positions() {
    let pair = ['\u{1b}', '\u{85}', '\n', '\u{a0}', 'é', '\t'];
    for first in 0..24 {
        for gap in 0..24 {
            for a in pair {
                for b in pair {
                    let text = format!(
                        "{}{a}{}{b}{}",
                        "x".repeat(first),
                        "y".repeat(gap),
                        "z".repeat(9)
                    );
                    assert_eq!(outcome(&text), reference(&text), "{text:?}");
                }
            }
        }
    }
}

#[test]
fn a_paste_after_a_dirty_scalar_still_pastes() {
    let long_dirty = format!("{}\u{85}{}\n", "x".repeat(100), "y".repeat(100));
    for text in [
        "\u{1b}abc\n",
        "\u{85}\u{85}\r",
        "a\u{7f}b\tc",
        long_dirty.as_str(),
    ] {
        assert!(
            matches!(classify_typed_text(text), TypedText::Paste),
            "{text:?}"
        );
    }
    let flood = format!("{}\n", "\u{1b}".repeat(5000));
    assert!(matches!(classify_typed_text(&flood), TypedText::Paste));
}

#[test]
fn megabyte_inputs_are_classified_like_the_reference() {
    let mib = 1usize << 20;
    let inputs = [
        format!("{}\u{85}", "a".repeat(mib)),
        "\u{1b}".repeat(mib),
        "\u{85}".repeat(mib / 2),
        format!("{}\n", "\u{1b}".repeat(mib)),
        "é日😀".repeat(mib / 16),
    ];
    for text in &inputs {
        assert_eq!(outcome(text), reference(text), "{} bytes", text.len());
    }
    // 0xC2 starts every one of these scalars and none is a control: kept, not copied.
    let latin1 = "\u{a0}".repeat(mib / 2);
    match classify_typed_text(&latin1) {
        TypedText::Text(Cow::Borrowed(kept)) => assert_eq!(kept.as_ptr(), latin1.as_ptr()),
        other => panic!(
            "not borrowed: {} bytes",
            match other {
                TypedText::Text(t) => t.len(),
                TypedText::Paste => 0,
            }
        ),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn arbitrary_strings_match_the_reference(text in any::<String>()) {
        prop_assert_eq!(outcome(&text), reference(&text));
    }

    #[test]
    fn hostile_strings_match_the_reference(text in hostile_string()) {
        prop_assert_eq!(outcome(&text), reference(&text));
    }

    #[test]
    fn classified_text_is_a_fixed_point(text in hostile_string()) {
        if let TypedText::Text(first) = classify_typed_text(&text) {
            match classify_typed_text(&first) {
                TypedText::Text(second) => {
                    prop_assert_eq!(&second, &first);
                    prop_assert!(matches!(second, Cow::Borrowed(_)));
                }
                TypedText::Paste => prop_assert!(false, "clean text classified as a paste"),
            }
        }
    }
}
