//! Resizing the terminal: validation, the same-size no-op, both screens, the reports after.

use crate::engine::rig::Rig;
use crate::storage::{ResizeError, ScreenKey, Size};

#[test]
fn a_too_large_grid_is_refused_and_changes_nothing() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"abc\x1b[?2026h");
    let before = rig.snapshot();
    assert!(rig.resize(u16::MAX, u16::MAX).is_err());
    assert_eq!(rig.snapshot(), before);
    assert_eq!(rig.size(), Size { rows: 4, cols: 10 });
    assert!(
        rig.term().modes.get(crate::engine::modes::Mode::SyncOutput),
        "a refused resize keeps 2026"
    );
    assert_eq!(
        crate::engine::resize::validate(Size {
            rows: u16::MAX,
            cols: u16::MAX
        }),
        Err(ResizeError::TooLarge)
    );
}

#[test]
fn a_zero_side_becomes_one() {
    let mut rig = Rig::new(4, 10);
    assert!(rig.resize(0, 0).is_ok());
    assert_eq!(rig.size(), Size { rows: 1, cols: 1 });
    assert_eq!(rig.invariants(), Ok(()));
}

#[test]
fn the_same_size_does_nothing_and_keeps_synchronized_output() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"abc\x1b[?2026h");
    let before = rig.snapshot();
    assert!(rig.resize(4, 10).is_ok());
    assert_eq!(rig.snapshot(), before);
}

#[test]
fn a_real_resize_resets_synchronized_output() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b[?2026h");
    rig.resize(5, 10).unwrap();
    rig.feed(b"\x1b[?2026$p");
    assert_eq!(rig.reply_bytes(), b"\x1b[?2026;2$y");
}

#[test]
fn the_size_report_follows_a_resize_while_mode_2048_is_set() {
    let mut rig = Rig::new(4, 10);
    rig.set_cell_px(2, 4);
    rig.feed(b"\x1b[?2048h");
    rig.reply_bytes();
    rig.resize(6, 12).unwrap();
    assert_eq!(rig.reply_bytes(), b"\x1b[48;6;12;24;24t");
}

#[test]
fn the_alternate_screen_is_cut_and_padded_never_reflowed() {
    let mut rig = Rig::new(3, 6);
    rig.feed(b"\x1b[?1049h0123456789");
    rig.resize(3, 4).unwrap();
    let rows = rig.rows_text_on(ScreenKey::Alternate);
    assert_eq!(rows[0].trim_end(), "0123");
    assert_eq!(rows[1].trim_end(), "6789");
    assert_eq!(rig.invariants(), Ok(()));
}

#[test]
fn a_full_reset_ends_the_pen_link_and_restores_the_primary_screen() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b]8;;https://x.example/\x1b\\\x1b[?1049h\x1bc\x1b[Hq");
    assert_eq!(rig.screen_key(), ScreenKey::Primary);
    assert_eq!(rig.link_at(0, 0), None);
}

#[test]
fn margins_reset_to_the_full_grid() {
    let mut rig = Rig::new(6, 10);
    rig.feed(b"\x1b[?69h\x1b[2;5r\x1b[3;7s");
    rig.resize(8, 12).unwrap();
    let r = rig.term().region;
    assert_eq!((r.top, r.bottom, r.left, r.right), (0, 7, 0, 11));
}

#[test]
fn tab_stops_are_rebuilt_to_every_eight_when_the_columns_change() {
    // Key mutation: stops resized instead of rebuilt (keeps the stop set by HTS).
    let mut rig = Rig::new(4, 20);
    rig.feed(b"\x1b[3g\x1b[1;4H\x1bH");
    rig.resize(4, 30).unwrap();
    rig.feed(b"\x1b[1;1H\t");
    assert_eq!(rig.term().screen_state().cursor.col, 8);
    rig.resize(5, 30).unwrap();
    rig.feed(b"\x1b[3g\x1b[1;5H\x1bH");
    rig.resize(8, 30).unwrap();
    rig.feed(b"\x1b[1;1H\t");
    assert_eq!(
        rig.term().screen_state().cursor.col,
        4,
        "rows-only resize keeps the stops"
    );
}

#[test]
fn pending_wrap_moves_off_the_edge_when_the_width_changes() {
    // Key mutation: the pending-wrap flag survives on a column that is no longer last.
    let mut rig = Rig::new(4, 5);
    rig.feed(b"abcde");
    assert!(rig.term().screen_state().cursor.pending_wrap);
    rig.resize(4, 8).unwrap();
    let c = rig.term().screen_state().cursor;
    assert!(!c.pending_wrap);
    assert_eq!(c.col, 5);
}

#[test]
fn pending_wrap_moves_off_the_edge_on_the_alternate_screen_and_in_the_saved_cursors() {
    // Key mutation: `settle_wrap` is skipped. Storage settles the primary cursor itself, so only the
    // alternate screen and the saved cursors reach this code.
    let mut rig = Rig::new(4, 5);
    rig.feed(b"abcde\x1b7\x1b[?1049habcde\x1b7");
    rig.resize(4, 8).unwrap();
    for key in [ScreenKey::Primary, ScreenKey::Alternate] {
        let state = rig.term().state(key);
        assert!(!state.cursor.pending_wrap, "{key:?} cursor");
        assert_eq!(state.cursor.col, 5, "{key:?} cursor");
        let saved = state.saved.as_ref().expect("saved by DECSC").cursor;
        assert!(!saved.pending_wrap, "{key:?} saved");
        assert_eq!(saved.col, 5, "{key:?} saved");
    }
}

#[test]
fn pending_wrap_stays_when_the_cursor_is_still_on_the_last_column() {
    let mut rig = Rig::new(4, 5);
    rig.feed(b"abcde");
    rig.resize(6, 5).unwrap();
    assert!(rig.term().screen_state().cursor.pending_wrap);
}

#[test]
fn both_screens_saved_cursors_are_clamped_into_the_new_grid() {
    let mut rig = Rig::new(6, 10);
    rig.feed(b"\x1b[6;10H\x1b7\x1b[?1049h\x1b[6;10H\x1b7");
    rig.resize(3, 4).unwrap();
    for key in [ScreenKey::Primary, ScreenKey::Alternate] {
        let s = rig.term().state(key).saved.as_ref().unwrap().cursor;
        assert!(s.row < 3 && s.col < 4, "{key:?}");
        let c = rig.term().state(key).cursor;
        assert!(c.row < 3 && c.col < 4, "{key:?}");
    }
    assert_eq!(rig.invariants(), Ok(()));
}

fn fill(rig: &mut Rig, lines: usize) {
    for i in 0..lines {
        rig.feed(format!("line{i}\r\n").as_bytes());
    }
}

#[test]
fn growing_the_rows_pulls_history_only_when_the_cursor_is_on_the_last_row() {
    // Key mutation: the last-row condition ignored.
    let mut rig = Rig::new(3, 10);
    fill(&mut rig, 6);
    rig.feed(b"\x1b[1;1H");
    rig.resize(5, 10).unwrap();
    assert_eq!(
        rig.term().screen_state().cursor.row,
        0,
        "cursor not on the last row: no pull"
    );
    let mut rig = Rig::new(3, 10);
    fill(&mut rig, 6);
    rig.resize(5, 10).unwrap();
    assert!(
        rig.rows_text()[0].starts_with("line"),
        "cursor on the last row: history pulled"
    );
    assert_eq!(rig.term().screen_state().cursor.row, 4);
}

#[test]
fn with_the_host_pull_switch_off_nothing_comes_back() {
    let mut rig = Rig::new(3, 10);
    rig.set_pull_history(false);
    fill(&mut rig, 6);
    rig.resize(5, 10).unwrap();
    assert!(rig.rows_text()[0].trim().is_empty() || !rig.rows_text()[0].starts_with("line0"));
    assert_eq!(rig.term().screen_state().cursor.row, 2);
}

#[test]
fn narrowing_wraps_and_widening_unwraps_with_the_cursor_on_its_cell() {
    let mut rig = Rig::new(6, 10);
    rig.feed(b"0123456789abcdefgh");
    rig.resize(6, 5).unwrap();
    assert_eq!(rig.rows_text()[0].trim_end(), "01234");
    rig.resize(6, 20).unwrap();
    assert_eq!(rig.rows_text()[0].trim_end(), "0123456789abcdefgh");
}

#[test]
fn with_autowrap_off_the_rows_are_cut_and_never_reflowed() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b[?7l0123456789");
    rig.resize(4, 5).unwrap();
    assert_eq!(rig.rows_text()[0].trim_end(), "01234");
    assert!(rig.rows_text()[1].trim().is_empty());
}

#[test]
fn a_column_change_keeps_the_rows_below_the_cursor() {
    let mut rig = Rig::new(5, 10);
    fill(&mut rig, 8);
    rig.feed(b"\x1b[2J\x1b[H");
    let below = rig.term().screen_state().cursor.row;
    rig.resize(5, 6).unwrap();
    assert_eq!(
        rig.term().screen_state().cursor.row,
        below,
        "the empty active area does not jump"
    );
    assert!(rig.rows_text().iter().all(|r| r.trim().is_empty()));
}

#[test]
fn a_cursor_row_below_a_shrunk_grid_stays_on_screen() {
    let mut rig = Rig::new(8, 10);
    fill(&mut rig, 4);
    rig.resize(3, 10).unwrap();
    assert!(rig.term().screen_state().cursor.row < 3);
    assert_eq!(rig.invariants(), Ok(()));
}

use crate::parser::Redraw;

/// A two-row prompt at the bottom of a 6-row screen, cursor in the input area.
fn at_prompt(redraw: &str) -> Rig {
    let mut rig = Rig::new(6, 12);
    rig.feed(b"out1\r\nout2\r\n");
    rig.feed(
        format!("\x1b]133;A;redraw={redraw}\x07$ one\r\n\x1b]133;A;k=c\x07> two\x1b]133;B\x07")
            .as_bytes(),
    );
    rig
}

#[test]
fn redraw_true_clears_from_the_prompt_start_down() {
    // Key mutation: the walk starts at the cursor row instead of the prompt start.
    let mut rig = at_prompt("1");
    rig.resize(6, 14).unwrap();
    let rows = rig.rows_text();
    assert!(rows[0].starts_with("out1") && rows[1].starts_with("out2"));
    assert!(rows[2..].iter().all(|r| r.trim().is_empty()), "{rows:?}");
}

#[test]
fn redraw_last_clears_only_the_cursor_row() {
    let mut rig = at_prompt("last");
    rig.resize(6, 14).unwrap();
    let rows = rig.rows_text();
    assert!(rows[2].starts_with("$ one"));
    assert!(rows[3].trim().is_empty());
}

#[test]
fn redraw_false_and_a_cursor_in_output_clear_nothing() {
    let mut rig = at_prompt("0");
    rig.resize(6, 14).unwrap();
    assert!(rig.rows_text()[3].starts_with("> two"));
    let mut rig = at_prompt("1");
    rig.feed(b"\x1b]133;C\x07");
    rig.resize(6, 14).unwrap();
    assert!(rig.rows_text()[3].starts_with("> two"));
}

#[test]
fn redraw_skips_unmarked_rows_going_up_to_find_the_prompt() {
    let mut rig = Rig::new(6, 12);
    rig.feed(b"\x1b]133;A;redraw=1\x07$ \x1b]133;B\x07\r\nunmarked1\r\nunmarked2");
    rig.resize(6, 14).unwrap();
    assert!(rig.rows_text().iter().all(|r| r.trim().is_empty()));
}

/// The reference clears the primary screen's prompt from the primary cursor's content class, whichever
/// screen is showing: the shell redraws it once the full-screen program quits.
#[test]
fn a_primary_prompt_is_cleared_for_redraw_while_the_alternate_screen_shows() {
    for (redraw, kept) in [("1", 2), ("last", 3)] {
        let mut rig = at_prompt(redraw);
        rig.feed(b"\x1b[?1049h\x1b[H\x1b]133;A;redraw=1\x07x\x1b]133;B\x07");
        rig.resize(6, 14).unwrap();
        assert!(
            rig.rows_text()[0].starts_with('x'),
            "the alternate rows stay"
        );
        let primary = rig.rows_text_on(ScreenKey::Primary);
        assert!(
            primary[0].starts_with("out1"),
            "redraw={redraw}: {primary:?}"
        );
        assert!(
            primary[kept..].iter().all(|r| r.trim().is_empty()),
            "redraw={redraw}: {primary:?}"
        );
    }
}

#[test]
fn the_alternate_screen_keeps_its_own_rows_when_it_resizes() {
    let mut rig = at_prompt("1");
    rig.feed(b"\x1b[?1049h\x1b[H\x1b]133;A;redraw=1\x07x\x1b]133;B\x07");
    rig.resize(6, 14).unwrap();
    assert!(rig.rows_text()[0].starts_with('x'));
}

#[test]
fn a_prompt_row_that_reflowed_into_history_is_cut_from_the_stored_tail() {
    let mut rig = Rig::new(3, 12);
    rig.feed(b"a\r\nb\r\n\x1b]133;A;redraw=1\x07$ prompt that is long\x1b]133;B\x07");
    rig.resize(3, 6).unwrap();
    assert_eq!(rig.invariants(), Ok(()));
    assert!(rig.rows_text().iter().all(|r| !r.contains("prompt")));
    assert_eq!(rig.term().shell_redraws_prompt, Redraw::True);
}

use proptest::prelude::*;

const PIECES: &[&str] = &[
    "text",
    "wide世",
    "\r\n",
    "\x1b[?1049h",
    "\x1b[?1049l",
    "\x1b[?47h",
    "\x1b[?47l",
    "\x1b7",
    "\x1b8",
    "\x1b[2;3r",
    "\x1b[?69h",
    "\x1b[?7l",
    "\x1b[?7h",
    "\x1b]133;A;redraw=1\x07",
    "\x1b]133;B\x07",
    "\x1b]133;A;redraw=last\x07",
    "\x1b[2J",
    "\x1b[3g",
    "\x1bH",
    "\x1b[?2048h",
];

proptest! {
    #[test]
    fn random_resizes_between_programs_keep_every_invariant(
        steps in proptest::collection::vec((0usize..PIECES.len(), 1u16..9, 1u16..14), 1..40),
        pull in any::<bool>(),
    ) {
        let mut rig = Rig::new(4, 8);
        rig.set_pull_history(pull);
        for (piece, rows, cols) in steps {
            rig.feed(PIECES[piece].as_bytes());
            prop_assert!(rig.resize(rows, cols).is_ok());
            prop_assert_eq!(rig.invariants(), Ok(()));
            let c = rig.term().screen_state().cursor;
            prop_assert!(c.row < rows && c.col < cols);
            rig.reply_bytes();
        }
    }
}

#[test]
fn a_fixed_resize_sequence_across_both_screens_keeps_the_invariants() {
    let mut rig = Rig::new(4, 8);
    for (rows, cols) in [(6, 3), (2, 12), (9, 9), (1, 1), (5, 7)] {
        rig.feed(b"abc\x1b[?1049hxyz\x1b7\x1b[?1049l\x1b]133;A;redraw=1\x07$ ");
        assert!(rig.resize(rows, cols).is_ok());
        assert_eq!(rig.invariants(), Ok(()), "{rows}x{cols}");
    }
}

#[test]
fn growing_the_alternate_screen_leaves_its_text_and_ends_its_soft_wraps() {
    let mut rig = Rig::new(4, 6);
    let wrapped = |rig: &Rig| {
        rig.screens()
            .get(ScreenKey::Alternate)
            .grid()
            .row_flags(0)
            .wrap()
    };
    rig.feed(b"\x1b[?1049habcdefghij\x1b[1;1H");
    assert!(wrapped(&rig));
    assert!(rig.resize(4, 10).is_ok());
    assert_eq!(rig.rows_text(), ["abcdef", "ghij", "", ""]);
    assert!(!wrapped(&rig), "the row no longer ends where it wrapped");
    assert!(rig.resize(4, 3).is_ok());
    assert_eq!(rig.rows_text(), ["abc", "ghi", "", ""]);
}

#[test]
fn growing_a_screen_without_reflow_ends_its_soft_wraps() {
    let mut rig = Rig::new(4, 6);
    rig.feed(b"abcdefghij\x1b[?7l");
    assert!(rig.row_wrapped(0));
    assert!(rig.resize(4, 10).is_ok());
    assert_eq!(rig.rows_text(), ["abcdef", "ghij", "", ""]);
    assert!(!rig.row_wrapped(0));
}
