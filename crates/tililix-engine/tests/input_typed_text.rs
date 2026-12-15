//! `KeyText` and `classify_typed_text`: no control scalar ever reaches the key encoder.

mod input_support;

use std::borrow::Cow;

use input_support::{cases, hostile_string};
use proptest::prelude::*;
use tililix_engine::input::{classify_typed_text, ControlInText, KeyText, TypedText};

/// What the host must never let through: Unicode `Cc`, the filter `keyval_text` uses today.
fn is_control(c: char) -> bool {
    c.is_control()
}

/// The rule, written as a filter: `None` stands for `Paste`.
fn reference(text: &str) -> Option<String> {
    if text.contains(['\n', '\r', '\t']) {
        None
    } else {
        Some(text.chars().filter(|c| !is_control(*c)).collect())
    }
}

fn outcome(text: &str) -> Option<String> {
    match classify_typed_text(text) {
        TypedText::Text(t) => Some(t.into_owned()),
        TypedText::Paste => None,
    }
}

#[test]
fn the_control_set_is_the_sixty_five_cc_scalars() {
    let controls: Vec<char> = (0..=0x10FFFF)
        .filter_map(char::from_u32)
        .filter(|c| is_control(*c))
        .collect();
    assert_eq!(controls.len(), 65);
    assert!(controls
        .iter()
        .all(|c| matches!(*c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}')));
}

#[test]
fn clean_text_is_borrowed_unchanged() {
    for text in [
        "abc",
        "é",
        "あい",
        "",
        "日本語 ok",
        "a\u{2028}b\u{2029}",
        "\u{a0}",
    ] {
        match classify_typed_text(text) {
            TypedText::Text(Cow::Borrowed(t)) => {
                assert_eq!(t, text);
                assert_eq!(t.as_ptr(), text.as_ptr(), "no copy for clean text");
            }
            other => panic!("{text:?}: {other:?}"),
        }
    }
}

#[test]
fn controls_are_dropped_and_the_rest_kept_in_order() {
    let rows = [
        ("a\x1bb", "ab"),
        ("\x1b[2J", "[2J"),
        ("\x1b]52;c;AAAA\x07", "]52;c;AAAA"),
        ("a\x7f", "a"),
        ("a\u{85}b", "ab"),
        ("a\u{9b}31m", "a31m"),
        ("\x01\x02\x1b\x7f\u{80}\u{9f}", ""),
        ("\x1b\x1b[201~", "[201~"),
    ];
    for (input, want) in rows {
        match classify_typed_text(input) {
            TypedText::Text(t) => assert_eq!(t, want, "{input:?}"),
            TypedText::Paste => panic!("{input:?} must not paste"),
        }
    }
}

#[test]
fn newline_cr_and_tab_send_the_commit_to_paste() {
    for text in [
        "a\nb",
        "a\r",
        "a\tb",
        "\n",
        "\x1b\n",
        "a\n\x1b[201~",
        "\u{9b}\t",
    ] {
        assert_eq!(classify_typed_text(text), TypedText::Paste, "{text:?}");
    }
}

#[test]
fn only_controls_without_newline_or_tab_give_empty_text() {
    assert_eq!(outcome("\x1b\x1b\x7f\u{9b}"), Some(String::new()));
}

#[test]
fn every_scalar_alone_is_classified_by_the_reference() {
    let mut buf = [0_u8; 4];
    for c in (0..=0x10FFFF).filter_map(char::from_u32) {
        let text: &str = c.encode_utf8(&mut buf);
        assert_eq!(outcome(text), reference(text), "{:#x}", c as u32);
    }
}

#[test]
fn every_pair_of_representative_scalars_is_classified_by_the_reference() {
    let alphabet = [
        '\u{0}',
        '\u{1}',
        '\t',
        '\n',
        '\r',
        '\u{1b}',
        '\u{1f}',
        ' ',
        'a',
        '~',
        '\u{7e}',
        '\u{7f}',
        '\u{80}',
        '\u{85}',
        '\u{9b}',
        '\u{9f}',
        '\u{a0}',
        'é',
        '\u{2028}',
        '日',
        '\u{10ffff}',
    ];
    for a in alphabet {
        for b in alphabet {
            let text: String = [a, b].iter().collect();
            assert_eq!(outcome(&text), reference(&text), "{text:?}");
        }
    }
}

#[test]
fn a_flood_of_escape_is_classified_in_one_pass() {
    let flood = "\x1b".repeat(8 << 20);
    assert_eq!(outcome(&flood), Some(String::new()));
}

#[test]
fn key_text_rejects_every_control_scalar_in_every_position() {
    for c in (0..=0x10FFFF)
        .filter_map(char::from_u32)
        .filter(|c| is_control(*c))
    {
        for text in [
            format!("{c}"),
            format!("a{c}"),
            format!("{c}b"),
            format!("a{c}b"),
        ] {
            assert_eq!(KeyText::new(&text), Err(ControlInText), "{text:?}");
        }
    }
}

#[test]
fn key_text_accepts_text_without_controls_and_the_empty_text() {
    assert_eq!(KeyText::EMPTY.as_str(), "");
    assert_eq!(KeyText::new("").map(|t| t.as_str()), Ok(""));
    for text in ["abc", "é", "日本語", "a\u{2028}b", "\u{a0}"] {
        assert_eq!(KeyText::new(text).map(|t| t.as_str()), Ok(text));
    }
}

#[test]
fn as_key_text_is_none_for_paste_and_some_for_text() {
    assert!(TypedText::Paste.as_key_text().is_none());
    let classified = classify_typed_text("a\x1bb");
    assert_eq!(classified.as_key_text().map(|t| t.as_str()), Some("ab"));
}

#[test]
fn a_forged_text_variant_never_becomes_key_text() {
    for text in ["\x1b", "a\u{9b}", "\u{7f}", "\n"] {
        let forged = TypedText::Text(Cow::Borrowed(text));
        assert!(forged.as_key_text().is_none(), "{text:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn classified_text_has_no_controls(text in hostile_string()) {
        if let TypedText::Text(t) = classify_typed_text(&text) {
            prop_assert!(t.chars().all(|c| !is_control(c)));
            prop_assert!(KeyText::new(&t).is_ok());
            let key_text = classify_typed_text(&text);
            prop_assert_eq!(key_text.as_key_text().map(|k| k.as_str().to_owned()), Some(t.into_owned()));
        }
    }

    #[test]
    fn typed_text_routes_newline_and_tab_to_paste(text in hostile_string()) {
        let wants_paste = text.contains(['\n', '\r', '\t']);
        prop_assert_eq!(classify_typed_text(&text) == TypedText::Paste, wants_paste);
    }

    #[test]
    fn classification_equals_the_reference_filter(text in hostile_string()) {
        prop_assert_eq!(outcome(&text), reference(&text));
    }

    #[test]
    fn classified_text_classified_again_is_unchanged(text in hostile_string()) {
        if let TypedText::Text(first) = classify_typed_text(&text) {
            match classify_typed_text(&first) {
                TypedText::Text(second) => {
                    prop_assert_eq!(&second, &first);
                    prop_assert!(matches!(second, Cow::Borrowed(_)), "the second pass copies nothing");
                }
                TypedText::Paste => prop_assert!(false, "Text became Paste"),
            }
        }
    }
}
