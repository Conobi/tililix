//! The replacement of control scalars, over every Unicode scalar once and over mixed strings.

use proptest::prelude::*;
use tililix_engine::readers::copy::{is_replaced, scrub, REPLACE_REORDER_CONTROLS};

/// Independent of the implementation: the replaced ranges, written as numbers.
fn reference(c: char, reorder: bool) -> bool {
    let u = u32::from(c);
    u < 0x20
        || (0x7F..=0x9F).contains(&u)
        || (reorder && ((0x202A..=0x202E).contains(&u) || (0x2066..=0x2069).contains(&u)))
}

#[test]
fn every_scalar_is_classified_as_the_reference_says() {
    let mut seen = 0_u32;
    for reorder in [false, true] {
        for u in 0..=0x10_FFFF_u32 {
            let Some(c) = char::from_u32(u) else { continue };
            let s = c.to_string();
            let mut scratch = String::new();
            let want = if reference(c, reorder) {
                " ".to_owned()
            } else {
                s.clone()
            };
            assert_eq!(
                scrub(&s, reorder, &mut scratch),
                want,
                "U+{u:04X} reorder={reorder}"
            );
            assert_eq!(is_replaced(c, reorder), reference(c, reorder), "U+{u:04X}");
            seen += 1;
        }
    }
    assert_eq!(seen, 2 * 1_112_064);
}

#[test]
fn copied_text_replaces_the_reorder_controls() {
    const { assert!(REPLACE_REORDER_CONTROLS) };
}

#[test]
fn bidi_marks_joiners_and_tag_characters_are_never_replaced() {
    for c in [
        '\u{200B}',
        '\u{200C}',
        '\u{200D}',
        '\u{200E}',
        '\u{200F}',
        '\u{061C}',
        '\u{E0067}',
        '\u{E007F}',
        '\u{FEFF}',
    ] {
        assert!(!is_replaced(c, true), "U+{:04X}", u32::from(c));
    }
}

#[test]
fn a_clean_string_is_returned_without_a_copy() {
    let s = "plain text with é and 日本語 and 🏴\u{E0067}\u{E007F}";
    let mut scratch = String::new();
    let out = scrub(s, true, &mut scratch);
    assert!(std::ptr::eq(out.as_ptr(), s.as_ptr()) && out.len() == s.len());
    assert!(scratch.is_empty() && scratch.capacity() == 0);
}

#[test]
fn escape_and_csi_introducers_become_spaces() {
    let mut scratch = String::new();
    assert_eq!(scrub("a\u{1b}[31mb", false, &mut scratch), "a [31mb");
    assert_eq!(
        scrub("a\u{9b}31mb\u{85}c\u{7f}d\0e", false, &mut scratch),
        "a 31mb c d e"
    );
    assert_eq!(scrub("\u{9f}\u{9f}\u{80}", false, &mut scratch), "   ");
}

proptest! {
    #[test]
    fn no_output_holds_a_replaced_scalar_and_none_grows(s in "\\PC{0,40}|[\\x00-\\x1f\\x7f-\\u{9f}a-c\u{202e}\u{2066}]{0,40}", reorder in any::<bool>()) {
        let mut scratch = String::new();
        let out = scrub(&s, reorder, &mut scratch);
        prop_assert!(out.chars().all(|c| !reference(c, reorder)));
        prop_assert!(out.len() <= s.len());
        prop_assert_eq!(out.chars().count(), s.chars().count());
    }
}

/// The paste path keeps its own classification; both must agree on what is not text.
#[test]
fn copy_and_paste_replace_the_same_non_ascii_controls() {
    for u in 0x80..=0xFFFF_u32 {
        let Some(c) = char::from_u32(u) else { continue };
        let pasted = tililix_engine::input::paste::encode(&c.to_string(), false);
        assert_eq!(pasted == b" ", is_replaced(c, true), "U+{u:04X}");
    }
}
