//! Every line of the Unicode 18 `GraphemeBreakTest.txt` against `grapheme_break`, applying
//! the two deliberate deviations (controls are not segmented; an emoji modifier after a
//! non-base breaks) and nothing else. The Latin-1 gate belongs to the printer, not to the
//! primitive, and is not applied here.

use std::fs;

use tililix_engine::unicode::{grapheme_break, props, BreakState, Gb};
use xtask::cache::cache_dir;
use xtask::derive::Gcb;
use xtask::fetch::sha256_hex;
use xtask::icu::Source;
use xtask::pins::GRAPHEME_BREAK_TEST;

/// Lines with a Control, CR or LF scalar, which are skipped (deviation 1). Recorded so a
/// later Unicode version cannot silently skip more.
const SKIPPED_LINES: usize = 223;
/// Lines that are checked.
const CHECKED_LINES: usize = 630;

/// `(scalars, expected break after each)` of one data line, or `None` for a comment.
fn parse(line: &str) -> Option<(Vec<u32>, Vec<bool>)> {
    let data = line.split('#').next()?.trim();
    if data.is_empty() {
        return None;
    }
    let mut tokens = data.split_whitespace();
    assert_eq!(tokens.next(), Some("÷"), "{line}");
    let (mut cps, mut breaks) = (Vec::new(), Vec::new());
    while let Some(cp) = tokens.next() {
        cps.push(u32::from_str_radix(cp, 16).expect("a hex scalar"));
        match tokens.next() {
            Some("÷") => breaks.push(true),
            Some("×") => breaks.push(false),
            other => panic!("unexpected marker {other:?} in {line}"),
        }
    }
    breaks.pop(); // the marker after the last scalar is the end of text
    Some((cps, breaks))
}

#[test]
fn grapheme_break_test_txt_18() {
    let dir = cache_dir().expect("no cache directory: set TILILIX_XTASK_CACHE or HOME");
    let text = fs::read_to_string(dir.join(GRAPHEME_BREAK_TEST.name)).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run `cargo xtask fetch-test-data` to fill the cache",
            dir.join(GRAPHEME_BREAK_TEST.name).display()
        )
    });
    assert_eq!(
        sha256_hex(text.as_bytes()),
        GRAPHEME_BREAK_TEST.sha256,
        "not the pinned revision"
    );

    let source = Source::new();
    let (mut skipped, mut checked) = (0, 0);
    for line in text.lines() {
        let Some((cps, expected)) = parse(line) else {
            continue;
        };
        let has_control = cps.iter().any(|&cp| {
            let gcb = source.raw(cp, false).expect("raw row").gcb;
            matches!(gcb, Gcb::Control | Gcb::Cr | Gcb::Lf)
        });
        if has_control {
            skipped += 1;
            continue;
        }
        checked += 1;
        let mut state = BreakState::default();
        for (pair, &listed) in cps.windows(2).zip(&expected) {
            let (gb1, gb2) = (props(pair[0]).gb(), props(pair[1]).gb());
            let mut want = listed;
            if gb2 == Gb::EmojiModifier && gb1 != Gb::EmojiModifierBase {
                assert!(!want, "the file joins a modifier to anything: {line}");
                want = true; // deviation 4
            }
            let got = grapheme_break(gb1, gb2, &mut state);
            assert_eq!(got, want, "U+{:04X} U+{:04X} in: {line}", pair[0], pair[1]);
        }
    }
    assert_eq!((skipped, checked), (SKIPPED_LINES, CHECKED_LINES));
}
