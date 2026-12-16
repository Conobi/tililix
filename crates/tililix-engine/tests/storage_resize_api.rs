//! `Screen::resize`: eager reflow of the live grid, the window, the cursor, the errors.

mod history_support;
use history_support::{live_lines, Rig};
use tililix_engine::storage::{
    CursorTrack, PromptRedraw, ResizeError, ResizeOpts, ScreenKey, ScreenSet, Size, TableBudgets,
};

fn opts(reflow: bool) -> ResizeOpts {
    ResizeOpts {
        reflow,
        pull_history: false,
        prompt: PromptRedraw::None,
    }
}

#[test]
fn narrowing_wraps_and_widening_unwraps_with_no_text_lost() {
    let mut r = Rig::new(6, 20);
    r.line("the quick brown fox");
    r.line("jumps");
    let before = r.all_lines();
    r.resize(8, 7, true, false);
    assert_eq!(r.all_lines(), before);
    r.resize(6, 30, true, false);
    assert_eq!(r.all_lines(), before);
    r.s.check_history().expect("consistent");
}

/// Catches: the cursor staying at its old (row, col) instead of following its cell.
#[test]
fn the_cursor_follows_its_cell_through_a_reflow() {
    let mut r = Rig::new(6, 20);
    r.line("0123456789abcdefghij");
    r.line("second");
    let mut tr = [CursorTrack {
        row: 0,
        col: 12,
        pending_wrap: false,
    }];
    let rep =
        r.s.resize(&mut r.t, Size { rows: 6, cols: 5 }, opts(true), &mut tr)
            .unwrap();
    assert_eq!(
        (tr[0].row, tr[0].col),
        (2, 2),
        "cell 12 is the third cell of the third row of width 5"
    );
    assert_eq!(rep.size, Size { rows: 6, cols: 5 });
}

#[test]
fn rows_pushed_off_the_top_by_narrowing_become_history_in_order() {
    let mut r = Rig::new(4, 20);
    r.line("aaaaaaaaaaaaaaaaaaaa");
    r.line("bbbbbbbbbbbbbbbbbbbb");
    r.line("cc");
    r.cur = 2;
    let ids = r.s.first_live_line();
    r.resize(4, 5, true, false);
    assert!(r.s.frozen().frozen_end() > ids || r.s.frozen().lines() > 0);
    assert_eq!(
        r.all_lines()[..3],
        ["a".repeat(20), "b".repeat(20), "cc".to_string()]
    );
    r.s.check_history().expect("consistent");
}

/// Catches: freezing the overflow rows without the open-line prefix, so a wrapped line that
/// straddles the top is cut in two stored lines.
#[test]
fn a_line_straddling_the_top_after_narrowing_stays_one_line() {
    let mut r = Rig::new(3, 30);
    r.line(&"w".repeat(29));
    r.line("tail");
    r.resize(3, 6, true, false);
    let all = r.all_lines();
    assert_eq!(all[0], "w".repeat(29));
    assert_eq!(all[1], "tail");
    r.resize(3, 40, true, false);
    assert_eq!(r.all_lines(), all);
    assert!(
        r.s.frozen().open_line().is_none(),
        "the prefix is back in the grid"
    );
    let top = history_support::row_text(r.s.grid().row_cells(0));
    assert_eq!(top.trim_end(), "w".repeat(29));
}

/// Catches: rejoining the open prefix through `retreat_to` (a bumped epoch and a `tail_changed`
/// report for lines that did not change), or dropping the closed lines with it.
#[test]
fn rejoining_the_open_prefix_changes_no_stored_line_and_no_epoch() {
    let mut r = Rig::new(3, 30);
    r.line(&"w".repeat(29));
    r.line("tail");
    r.resize(3, 6, true, false);
    assert!(
        r.s.frozen().open_line().is_some(),
        "the straddling line is open"
    );
    let (epoch, lines) = (r.s.frozen().tail_epoch(), r.frozen_lines());
    let rep = r.resize(3, 40, true, false);
    assert!(r.s.frozen().open_line().is_none());
    assert_eq!(
        (
            r.s.frozen().tail_epoch(),
            r.frozen_lines(),
            rep.tail_changed
        ),
        (epoch, lines, false)
    );
    r.s.check_history().expect("consistent");
}

#[test]
fn shrinking_rows_freezes_the_top_and_growing_adds_blank_rows_without_pull() {
    let mut r = Rig::new(6, 10);
    r.lines(3, "n");
    r.cur = 3;
    r.resize(3, 10, true, false);
    assert!(r.s.frozen().lines() >= 1);
    let kept = r.all_lines();
    r.resize(8, 10, true, false);
    assert_eq!(r.all_lines(), kept, "no pull: no line comes back");
}

/// A zero side is raised to one (as `Size::checked` does for a new grid), not refused.
#[test]
fn a_zero_side_becomes_one() {
    let mut r = Rig::new(5, 12);
    r.lines(3, "z");
    let rep = r.resize(0, 0, true, false);
    assert_eq!(rep.size, Size { rows: 1, cols: 1 });
    assert_eq!((r.s.size().rows, r.s.size().cols), (1, 1));
    r.s.check_history().expect("consistent");
}

#[test]
fn a_same_size_resize_changes_nothing() {
    let mut r = Rig::new(5, 12);
    r.lines(8, "s");
    let gen = r.s.layout_gen();
    let rep = r.resize(5, 12, true, false);
    assert_eq!(rep.size, Size { rows: 5, cols: 12 });
    assert_eq!(r.s.layout_gen(), gen);
}

/// Catches: a failed validation leaving the grid half-resized.
#[test]
fn too_large_changes_nothing() {
    let mut r = Rig::new(5, 12);
    r.lines(8, "s");
    let (lines, gen, size) = (r.all_lines(), r.s.layout_gen(), r.s.size());
    let mut tr = [CursorTrack {
        row: 1,
        col: 1,
        pending_wrap: false,
    }];
    for s in [
        Size {
            rows: u16::MAX,
            cols: u16::MAX,
        },
        Size {
            rows: u16::MAX,
            cols: 1000,
        },
        Size {
            rows: 1000,
            cols: u16::MAX,
        },
    ] {
        let e = r.s.resize(&mut r.t, s, opts(true), &mut tr);
        assert_eq!(e.unwrap_err(), ResizeError::TooLarge);
    }
    assert_eq!(
        (r.all_lines(), r.s.layout_gen(), r.s.size()),
        (lines, gen, size)
    );
    assert_eq!(
        tr[0],
        CursorTrack {
            row: 1,
            col: 1,
            pending_wrap: false
        }
    );
}

#[test]
fn without_reflow_rows_are_cut_and_padded_and_a_cut_wide_cell_is_blanked() {
    let mut r = Rig::new(3, 6);
    r.line("ab");
    let _ = r.s.grid_mut().put(
        1,
        4,
        '\u{4e2d}',
        2,
        history_support::D,
        tililix_engine::storage::CellAttrs::NONE,
    );
    r.resize(3, 5, false, false);
    assert!(r
        .s
        .grid()
        .row_cells(1)
        .iter()
        .all(|c| c.wide() != tililix_engine::storage::Wide::Wide));
    assert_eq!(r.s.grid().cols(), 5);
}

#[test]
fn a_no_reflow_row_stays_one_row() {
    let mut r = Rig::new(4, 10);
    r.line("abcdefghij");
    r.s.grid_mut().set_row_flags(
        0,
        tililix_engine::storage::RowFlags::EMPTY.with_no_reflow(true),
    );
    r.resize(4, 4, true, false);
    assert_eq!(
        history_support::row_text(r.s.grid().row_cells(0)).trim_end(),
        "abcd"
    );
    assert!(!r.s.grid().row_flags(0).wrap());
}

#[test]
fn the_alternate_screen_is_resized_without_reflow_or_history() {
    let mut set = ScreenSet::new(Size { rows: 4, cols: 10 }, TableBudgets::default(), 1).unwrap();
    let mut tr = [CursorTrack {
        row: 0,
        col: 0,
        pending_wrap: false,
    }];
    set.resize(Size { rows: 3, cols: 6 }, opts(true), &mut tr)
        .unwrap();
    for k in [ScreenKey::Primary, ScreenKey::Alternate] {
        assert_eq!(set.get(k).size(), Size { rows: 3, cols: 6 });
    }
    assert_eq!(set.get(ScreenKey::Alternate).frozen().lines(), 0);
    assert!(set.get(ScreenKey::Alternate).check_history().is_ok());
}

#[test]
fn the_report_counts_rows_moved_into_history_and_rows_dropped() {
    let mut r = Rig::new(8, 10);
    r.lines(6, "q");
    r.cur = 6;
    let rep = r.resize(2, 10, true, false);
    assert_eq!(rep.dropped_rows, 0, "the cursor is on the last content row");
    assert!(rep.rows_frozen >= 5);
    assert!(live_lines(&r.s).len() <= 2);
}
