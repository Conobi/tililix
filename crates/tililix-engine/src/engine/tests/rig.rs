//! The test dispatcher: each action family reaches its handler from bytes, and chunking does not matter.

use crate::engine::rig::Rig;
use crate::storage::Color;

#[test]
fn text_and_line_breaks_reach_the_grid() {
    let mut rig = Rig::new(3, 5);
    rig.feed(b"hello\r\nworld");
    assert_eq!(rig.rows_text(), ["hello", "world", ""]);
    assert_eq!(rig.cursor(), (1, 4, true));
}

#[test]
fn history_collects_scrolled_lines() {
    let mut rig = Rig::new(3, 5);
    rig.feed(b"a\r\nb\r\nc\r\nd");
    assert_eq!(rig.rows_text(), ["b", "c", "d"]);
    let history: Vec<String> = rig
        .history_lines()
        .iter()
        .map(|l| l.trim_end().to_string())
        .collect();
    assert_eq!(history, ["a"]);
}

#[test]
fn a_sequence_split_across_feeds_is_the_same_as_one_feed() {
    let mut whole = Rig::new(2, 6);
    whole.feed(b"\x1b[44mab\x1b[2K");
    let mut split = Rig::new(2, 6);
    for chunk in [&b"\x1b[4"[..], b"4mab\x1b", b"[2", b"K"] {
        split.feed(chunk);
    }
    assert_eq!(whole.snapshot(), split.snapshot());
}

#[test]
fn sgr_erase_and_the_pen_background_combine() {
    let mut rig = Rig::new(2, 6);
    rig.feed(b"\x1b[44m\x1b[2K");
    assert_eq!(rig.bg(0, 3), Color::Palette(4));
    rig.feed(b"\x1b[0m\x1b[2;1H\x1b[2K");
    assert_eq!(rig.bg(1, 3), Color::Default);
}

#[test]
fn every_edit_family_is_dispatched() {
    let mut rig = Rig::new(3, 6);
    rig.feed(b"abcdef\x1b[1;3H\x1b[2@");
    assert_eq!(rig.rows_text()[0], "ab  cd");
    rig.feed(b"\x1b[2P");
    assert_eq!(rig.rows_text()[0], "abcd");
    rig.feed(b"\x1b[1;1H\x1b[L");
    assert_eq!(rig.rows_text()[1], "abcd");
    rig.feed(b"\x1b[M");
    assert_eq!(rig.rows_text()[0], "abcd");
    rig.feed(b"\x1b[S");
    assert_eq!(rig.rows_text()[0], "");
    rig.feed(b"\x1b[T");
    assert_eq!(rig.rows_text()[1], "");
    assert_eq!(rig.invariants(), Ok(()));
}

#[test]
fn rep_decsca_and_selective_erase_are_dispatched() {
    let mut rig = Rig::new(2, 8);
    rig.feed(b"a\x1b[3b");
    assert_eq!(rig.rows_text()[0], "aaaa");
    rig.feed(b"\x1b[1\"qXY\x1b[0\"q\x1b[1;1H\x1b[?2K");
    assert_eq!(rig.rows_text()[0], "    XY");
}

#[test]
fn the_index_family_is_dispatched() {
    let mut rig = Rig::new(3, 4);
    rig.feed(b"ab\x1bE");
    assert_eq!(rig.cursor(), (1, 0, false));
    rig.feed(b"\x1bM\x1bM");
    assert_eq!(rig.cursor(), (0, 0, false));
    assert_eq!(rig.invariants(), Ok(()));
}
