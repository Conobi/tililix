//! Growing the grid pulls stored lines back above the content.

mod history_support;
use history_support::Rig;
use tililix_engine::storage::{Fill, NoticeKind};

fn rig() -> Rig {
    let mut r = Rig::new(4, 10).small_blocks(4);
    r.lines(30, "p");
    r.s.settle(&r.t);
    r
}

/// Catches: `pull_history` pulling more rows than the room above the cursor, or none.
#[test]
fn growing_with_pull_fills_the_rows_above_from_history() {
    let mut r = rig();
    let all = r.all_lines();
    let before = r.s.frozen().frozen_end();
    let rep = r.resize(10, 10, true, true);
    assert!(rep.lines_thawed >= 1);
    assert_eq!(rep.pull_stopped_at, None);
    assert!(r.s.frozen().frozen_end() < before, "stored lines retreated");
    assert_eq!(r.all_lines(), all, "the same lines, now more of them live");
    r.s.check_history().unwrap();
}

#[test]
fn the_cursor_moves_down_with_the_pulled_rows() {
    let mut r = rig();
    let before = r.cur;
    let rep = r.resize(9, 10, true, true);
    assert!(
        rep.lines_thawed > 0 && r.cur > before,
        "{} -> {}",
        before,
        r.cur
    );
}

#[test]
fn without_pull_nothing_comes_back() {
    let mut r = rig();
    let before = r.s.frozen().frozen_end();
    let rep = r.resize(10, 10, true, false);
    assert_eq!((rep.lines_thawed, r.s.frozen().frozen_end()), (0, before));
}

/// Catches: pieces or tail epoch: a thaw that retreats stored lines must bump `tail_epoch` and
/// post exactly one coalesced `Thawed` notice.
#[test]
fn a_thaw_bumps_the_tail_epoch_and_posts_a_thawed_notice() {
    let mut r = rig();
    let epoch = r.s.frozen().tail_epoch();
    let mut out = Vec::new();
    r.s.take_notices(&mut out);
    out.clear();
    let before = r.s.frozen().frozen_end();
    let rep = r.resize(10, 10, true, true);
    assert!(rep.tail_changed && r.s.frozen().tail_epoch() > epoch);
    r.s.take_notices(&mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].kind, NoticeKind::Thawed);
    assert_eq!(
        out[0].lines.end, before,
        "the notice covers the retreated range"
    );
    assert_eq!(out[0].lines.start, r.s.frozen().frozen_end());
}

/// Catches: pulling a wrapped stored line whole when only its tail rows fit (rows above the
/// cut must stay stored as the open prefix).
#[test]
fn a_long_line_is_split_at_a_row_start_and_its_head_stays_stored_as_the_open_prefix() {
    let mut r = Rig::new(3, 10).small_blocks(2);
    r.line(&"x".repeat(50));
    r.lines(6, "k");
    r.s.settle(&r.t);
    let all = r.all_lines();
    // Eight rows leave room for the six short lines and the last row of the long one only.
    r.resize(8, 10, true, true);
    assert_eq!(r.all_lines(), all);
    let top = history_support::row_text(r.s.grid().row_cells(0));
    assert_eq!(top, "x".repeat(10));
    assert!(r.s.grid().row_flags(0).wrap_continuation());
    assert_eq!(
        r.s.frozen().open_line().expect("head stays stored").text,
        "x".repeat(40)
    );
    r.s.check_history().unwrap();
}

#[test]
fn a_corrupt_block_stops_the_thaw_and_reports_where() {
    let mut r = rig();
    let last = r.s.frozen().blocks().count() - 1;
    r.s.frozen_mut().debug_corrupt_block(last);
    let rep = r.resize(12, 10, true, true);
    assert!(rep.pull_stopped_at.is_some());
    r.s.check_history().unwrap();
}

#[test]
fn nothing_stored_means_nothing_to_pull() {
    let mut r = Rig::new(4, 10);
    r.lines(2, "a");
    let rep = r.resize(9, 10, true, true);
    assert_eq!(
        (rep.lines_thawed, rep.pull_stopped_at, rep.tail_changed),
        (0, None, false)
    );
}

#[test]
fn a_width_change_with_pull_re_wraps_the_pulled_lines_at_the_new_width() {
    let mut r = Rig::new(4, 20).small_blocks(4);
    for _ in 0..12 {
        r.line("0123456789abcdefghij");
    }
    r.s.settle(&r.t);
    let all = r.all_lines();
    r.resize(8, 6, true, true);
    assert_eq!(r.all_lines(), all);
}

/// Catches: a width change on a cleared screen measuring the rows below the cursor after the blank tail was
/// trimmed, so history slid over the empty screen.
#[test]
fn a_cleared_screen_does_not_pull_history_when_the_width_changes() {
    let mut r = rig();
    r.s.grid_mut().erase_rows(0..4, Fill::BLANK);
    r.cur = 0;
    let rep = r.resize(4, 6, true, true);
    assert_eq!(rep.lines_thawed, 0);
    assert_eq!(r.cur, 0, "the cursor stays on the top row");
}

/// Catches: a resize that freezes a soft-wrapped head row and leaves its line open while the new top
/// row does not continue it, so the stored lines end before the first live line.
#[test]
fn a_resize_never_leaves_an_open_line_the_top_row_does_not_continue() {
    use tililix_engine::storage::{
        CursorTrack, PromptRedraw, ResizeOpts, RowFlags, Screen, ScreenKey, Size, TableBudgets,
        Tables,
    };
    let mut t = Tables::new(TableBudgets::default(), 5);
    let mut s = Screen::new(ScreenKey::Primary, Size { rows: 4, cols: 8 }).expect("screen");
    s.grid_mut()
        .set_row_flags(3, RowFlags::EMPTY.with_wrap(true));
    let full = tililix_engine::storage::Region::full(s.size());
    s.scroll_up(&t, full, 3, Fill::BLANK);
    s.grid_mut()
        .set_row_flags(3, RowFlags::EMPTY.with_wrap_continuation(true));
    let mut tracks = [CursorTrack {
        row: 3,
        col: 0,
        pending_wrap: false,
    }];
    let opts = ResizeOpts {
        reflow: true,
        pull_history: true,
        prompt: PromptRedraw::None,
    };
    s.resize(&mut t, Size { rows: 3, cols: 8 }, opts, &mut tracks)
        .expect("resize");
    s.check_history()
        .expect("frozen_end is the first live line");
}
