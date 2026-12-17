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
