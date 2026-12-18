//! The stale-head and flag rules, through the engine's escape sequences.

use crate::engine::rig::Rig;
use crate::storage::{ScreenKey, Wide};

/// A 3x4 screen whose first row wraps with a head (a wide scalar did not fit the last column) onto a wide pair.
fn rig() -> Rig {
    let mut rig = Rig::new(3, 4);
    rig.feed("abc\u{4e16}".as_bytes());
    rig
}

fn head(rig: &Rig) -> bool {
    rig.screens()
        .get(ScreenKey::Primary)
        .grid()
        .cell(0, 3)
        .wide()
        == Wide::SpacerHead
}

#[test]
fn the_fixture_has_a_head_and_a_wrap() {
    let r = rig();
    assert!(head(&r));
    assert!(r.row_wrapped(0));
}

#[test]
fn a_narrow_print_over_the_pair_blanks_the_head_and_keeps_the_wrap() {
    let mut r = rig();
    r.feed(b"\x1b[2;1Hx");
    assert!(!head(&r) && r.row_wrapped(0));
}

#[test]
fn ech_over_the_whole_pair_blanks_the_head_and_dch_at_column_one_too() {
    let mut r = rig();
    r.feed(b"\x1b[2;1H\x1b[2X");
    assert!(!head(&r) && r.row_wrapped(0));
    let mut r = rig();
    r.feed(b"\x1b[2;2H\x1b[P");
    assert!(!head(&r) && r.row_wrapped(0));
}

#[test]
fn el_and_ich_leave_the_head_over_a_pair_alone() {
    for seq in ["\x1b[2;1H\x1b[K", "\x1b[2;1H\x1b[@"] {
        let mut r = rig();
        r.feed(seq.as_bytes());
        assert!(head(&r), "{seq:?}");
    }
}

#[test]
fn clearing_wrap_under_a_protected_head_blanks_it_whatever_its_protection() {
    let mut r = Rig::new(3, 4);
    r.feed(b"\x1b[1\"qabc\xe4\xb8\x96\x1b[0\"q\x1b[1;1H\x1b[?K");
    assert!(
        !head(&r),
        "a selective erase to the end of a wrapped row ends the wrap and the head"
    );
}

#[test]
fn decic_inside_margins_that_start_below_the_head_row_leaves_the_head() {
    let mut r = rig();
    r.feed(b"\x1b[2;3r\x1b[2;1H\x1b['}");
    assert!(head(&r) && r.row_wrapped(0));
}

#[test]
fn ed_and_selective_ed_from_under_a_head_leave_it() {
    for seq in [
        "\x1b[2;1H\x1b[J",
        "\x1b[2;2H\x1b[J",
        "\x1b[2;1H\x1b[?J",
        "\x1b[2;2H\x1b[?J",
    ] {
        let mut r = rig();
        r.feed(seq.as_bytes());
        assert!(head(&r) && r.row_wrapped(0), "{seq:?}");
    }
}

#[test]
fn no_selective_erase_leaves_a_protected_head_behind_an_ended_wrap() {
    // Protection by DECSCA and by SPA (ISO, which every erase then honours).
    for (on, off) in [("\x1b[1\"q", "\x1b[0\"q"), ("\x1bV", "\x1bW")] {
        for erase in ["?K", "?1K", "?2K", "?J", "?1J", "?2J", "K", "2K", "J", "4X"] {
            for col in 1..=4 {
                let mut r = Rig::new(3, 4);
                r.feed(format!("{on}abc世{off}\x1b[1;{col}H\x1b[{erase}").as_bytes());
                assert_eq!(r.invariants(), Ok(()), "{on:?} {erase} at column {col}");
            }
        }
    }
}
