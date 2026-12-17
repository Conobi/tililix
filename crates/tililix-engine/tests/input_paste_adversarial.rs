//! Paste under attack: reassembled markers, exhaustive fragment sweeps, a char-level
//! reference model, and floods.

mod input_support;

use input_support::{cases, hostile_string};
use proptest::prelude::*;
use tililix_engine::input::paste::{encode, has_end_marker, STRIPPED_BYTES};

const START: &[u8] = b"\x1b[200~";
const END: &[u8] = b"\x1b[201~";

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

/// The rule at scalar level, written independently of the byte scan.
fn reference_body(text: &str, lf_to_cr: bool) -> Vec<u8> {
    text.chars()
        .map(|c| match c {
            '\u{80}'..='\u{9f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => ' ',
            '\n' if lf_to_cr => '\r',
            c if c.is_ascii() && STRIPPED_BYTES.contains(&(c as u8)) => ' ',
            c => c,
        })
        .collect::<String>()
        .into_bytes()
}

fn bracketed_body(text: &str) -> Vec<u8> {
    let out = encode(text, true);
    out[START.len()..out.len() - END.len()].to_vec()
}

fn assert_frame_invariants(text: &str) {
    let out = encode(text, true);
    assert_eq!(&out[..START.len()], START, "{text:?}");
    assert_eq!(&out[out.len() - END.len()..], END, "{text:?}");
    assert_eq!(
        out.iter().filter(|b| **b == 0x1B).count(),
        2,
        "ESC only in the two markers: {text:?}"
    );
    assert_eq!(count(&out, END), 1, "one end marker: {text:?}");
    assert!(out.len() <= text.len() + 12, "{text:?}");
    let plain = encode(text, false);
    assert!(
        !plain.contains(&0x1B) && !plain.contains(&b'\n'),
        "{text:?}"
    );
    assert!(plain.len() <= text.len(), "{text:?}");
}

#[test]
fn nested_end_marker_cannot_survive() {
    // Every string of up to seven fragments of the marker (and U+009B, the 8-bit CSI).
    let fragments = ["\x1b", "[", "2", "0", "1", "~", "\u{9b}"];
    fn walk(fragments: &[&str], depth: usize, text: &mut String) {
        assert_frame_invariants(text);
        if depth == 0 {
            return;
        }
        for f in fragments {
            let len = text.len();
            text.push_str(f);
            walk(fragments, depth - 1, text);
            text.truncate(len);
        }
    }
    walk(&fragments, 7, &mut String::new());
}

#[test]
fn repeated_markers_at_buffer_edges_cannot_survive() {
    for n in [1, 2, 3, 1000] {
        let markers = "\x1b[201~".repeat(n);
        for text in [
            markers.clone(),
            format!("x{markers}"),
            format!("{markers}x"),
            format!("\x1b[201{markers}~"),
            format!("\x1b[2{markers}01~"),
        ] {
            assert_frame_invariants(&text);
        }
    }
}

#[test]
fn every_scalar_in_every_context_agrees_with_the_reference() {
    let mut buf = [0_u8; 4];
    for c in (0..=0x10FFFF).filter_map(char::from_u32) {
        let s: &str = c.encode_utf8(&mut buf);
        let text = format!("x{s}y");
        assert_eq!(
            bracketed_body(&text),
            reference_body(&text, false),
            "{:#x}",
            c as u32
        );
        assert_eq!(
            encode(&text, false),
            reference_body(&text, true),
            "{:#x}",
            c as u32
        );
    }
}

#[test]
fn ten_mib_of_escape_is_ten_mib_of_spaces() {
    let text = "\x1b".repeat(10 << 20);
    let out = encode(&text, true);
    assert_eq!(out.len(), text.len() + 12);
    assert_eq!(&out[..6], START);
    assert_eq!(&out[out.len() - 6..], END);
    assert!(out[6..out.len() - 6].iter().all(|b| *b == b' '));
}

#[test]
#[ignore = "long: 64 MiB, run in release"]
fn sixty_four_mib_of_escape_is_sixty_four_mib_of_spaces() {
    let text = "\x1b".repeat(64 << 20);
    let out = encode(&text, false);
    assert_eq!(out.len(), text.len());
    assert!(out.iter().all(|b| *b == b' '));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn paste_has_no_esc_but_the_frame(text in hostile_string()) {
        assert_frame_invariants(&text);
    }

    #[test]
    fn paste_agrees_with_the_char_level_reference(text in hostile_string()) {
        prop_assert_eq!(bracketed_body(&text), reference_body(&text, false));
        prop_assert_eq!(encode(&text, false), reference_body(&text, true));
    }

    #[test]
    fn the_body_sanitiser_is_a_fixed_point(text in hostile_string()) {
        let once = bracketed_body(&text);
        let once_str = String::from_utf8(once.clone()).expect("the body stays valid UTF-8");
        prop_assert_eq!(bracketed_body(&once_str), once);
    }

    #[test]
    fn has_end_marker_matches_a_substring_search(text in hostile_string()) {
        prop_assert_eq!(has_end_marker(&text), text.contains("\x1b[201~"));
    }
}
