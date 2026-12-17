//! Fuzz targets for `tililix_engine::input`: typed-text classification and the paste frame.

use tililix_engine::input::paste::encode;
use tililix_engine::input::{classify_typed_text, TypedText};

const START: &[u8] = b"\x1b[200~";
const END: &[u8] = b"\x1b[201~";

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

#[test]
fn classification_is_total_for_arbitrary_strings() {
    bolero::check!().with_type::<String>().for_each(|text| {
        if let TypedText::Text(t) = classify_typed_text(text) {
            assert!(t.chars().all(|c| !c.is_control()));
        }
    });
}

#[test]
fn paste_is_total_for_arbitrary_strings() {
    bolero::check!().with_type::<String>().for_each(|text| {
        let out = encode(text, true);
        assert_eq!(&out[..START.len()], START, "{text:?}");
        assert_eq!(&out[out.len() - END.len()..], END, "{text:?}");
        assert_eq!(out.iter().filter(|b| **b == 0x1B).count(), 2, "{text:?}");
        assert_eq!(count(&out, END), 1, "{text:?}");
        let plain = encode(text, false);
        assert!(
            !plain.contains(&0x1B) && !plain.contains(&b'\n'),
            "{text:?}"
        );
    });
}
