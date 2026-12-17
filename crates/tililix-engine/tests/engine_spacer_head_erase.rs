//! A selective erase that ends a soft wrap also blanks the spacer head at the row's end, as libghostty does.

use tililix_engine::engine::rig::Rig;

fn after(program: &str) -> Rig {
    let mut rig = Rig::new(4, 3);
    rig.set_history(false);
    rig.feed(program.as_bytes());
    rig
}

#[test]
fn selective_erase_over_protected_text_leaves_no_spacer_head() {
    // "ab" is protected; the wide character wraps, leaving a spacer head after "ab".
    let rig = after("\x1b[1\"qab\u{1F469}\x1b[1H\x1b[?K");
    assert_eq!(rig.invariants(), Ok(()));
    assert!(!rig.row_wrapped(0));
    assert_eq!(rig.rows_text(), ["ab", "\u{1F469}", "", ""]);
}

#[test]
fn selective_erase_of_a_whole_row_leaves_no_spacer_head() {
    let rig = after("\x1b[1\"qab\u{1F469}\x1b[1H\x1b[?2K");
    assert_eq!(rig.invariants(), Ok(()));
    assert!(!rig.row_wrapped(0));
}

#[test]
fn selective_erase_from_the_cursor_on_a_protected_prefix() {
    let rig = after("\x1b[1\"qab\u{1F469}\x1b[1;3H\x1b[?K");
    assert_eq!(rig.invariants(), Ok(()));
}

#[test]
fn erasing_or_deleting_the_wide_character_that_wrapped_blanks_the_head_above() {
    // "abcd" fills four of five columns, the wide character wraps and leaves a spacer head at column 4.
    for (name, edit) in [
        ("ECH", "\x1b[2;1H\x1b[X"),
        ("ECH at the tail", "\x1b[2;2H\x1b[X"),
        ("ECH of two", "\x1b[2;1H\x1b[2X"),
        ("DCH", "\x1b[2;1H\x1b[P"),
        ("DCH at the tail", "\x1b[2;2H\x1b[P"),
    ] {
        let mut rig = Rig::new(3, 5);
        rig.set_history(false);
        rig.feed(format!("abcd\u{4E2D}{edit}").as_bytes());
        assert_eq!(rig.invariants(), Ok(()), "{name}");
        assert_eq!(
            rig.cell_width(0, 4),
            1,
            "{name}: the head is a narrow blank"
        );
        assert!(rig.row_wrapped(0), "{name}: the row above keeps its wrap");
    }
}

#[test]
fn a_head_that_still_stands_for_its_wide_character_stays() {
    for edit in ["\x1b[2;3H\x1b[X", "\x1b[2;4H\x1b[P"] {
        let mut rig = Rig::new(3, 5);
        rig.set_history(false);
        rig.feed(format!("abcd\u{4E2D}{edit}").as_bytes());
        assert_eq!(rig.cell_width(0, 4), 0, "{edit:?}");
    }
}

#[test]
fn deleting_characters_on_a_row_that_ends_in_a_head_blanks_it() {
    let mut rig = Rig::new(3, 5);
    rig.set_history(false);
    rig.feed("abcd\u{4E2D}\x1b[1;1H\x1b[P".as_bytes());
    assert_eq!(rig.invariants(), Ok(()));
    assert_eq!(rig.rows_text()[0], "bcd");
    assert_eq!(rig.cell_width(0, 3), 1);
    assert_eq!(rig.cell_width(0, 4), 1);
}
