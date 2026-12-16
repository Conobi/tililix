//! Hostile input: state that must not leak, sizes the program controls, and victims.

mod history_support;
use history_support::{id_at, live_lines, Rig};
use tililix_engine::storage::{
    CursorTrack, HistoryBudget, NoticeKind, PromptRedraw, ResizeError, ResizeOpts, Size,
    NOTICE_QUEUE_MAX,
};

fn opts(pull: bool) -> ResizeOpts {
    ResizeOpts {
        reflow: true,
        pull_history: pull,
        prompt: PromptRedraw::None,
    }
}

/// Catches: text, a style or a link of erased lines reaching a snapshot, a notice or a new line.
#[test]
fn nothing_of_the_erased_scrollback_is_readable_afterwards() {
    let mut r = Rig::new(4, 20).small_blocks(4);
    r.lines(80, "secret-");
    r.s.settle(&r.t);
    let old = r.s.history();
    let first = old.first_line();
    // the rows still on screen survive ED3 and may scroll into history later
    let on_screen = live_lines(&r.s);
    r.s.erase_scrollback();
    r.lines(30, "fresh-");
    r.s.settle(&r.t);
    assert!(old.line(first).is_err(), "old snapshot revoked");
    let fresh = r.s.history();
    for raw in fresh.first_line().get()..fresh.sealed_end().get() {
        let l = fresh.line(id_at(raw)).unwrap().unwrap();
        assert!(
            !l.text.contains("secret") || on_screen.contains(&l.text),
            "{}",
            l.text
        );
    }
    assert!(r
        .all_lines()
        .iter()
        .all(|l| !l.contains("secret") || on_screen.contains(l)));
    let mut out = Vec::new();
    r.s.take_notices(&mut out);
    assert!(out
        .iter()
        .all(|n| n.kind == NoticeKind::Cleared || n.lines.start.get() >= first.get()));
}

#[test]
fn ris_leaves_no_old_flag_or_cell_in_any_row_and_the_next_text_starts_clean() {
    let mut r = Rig::new(4, 8);
    r.lines(20, "x");
    r.s.reset();
    r.cur = 0;
    r.line("ok");
    assert_eq!(r.all_lines(), ["ok"]);
    for row in 1..4 {
        assert!(
            !r.s.grid().row_flags(row).wrap() && !r.s.grid().row_flags(row).wrap_continuation()
        );
    }
}

/// Catches: a thaw leaving the old stored copy readable through a snapshot as if it were still
/// the tail (a snapshot is a frozen view by design; the epoch is how a reader learns).
#[test]
fn a_snapshot_taken_before_a_thaw_keeps_its_view_and_the_epoch_tells() {
    let mut r = Rig::new(4, 10).small_blocks(4);
    r.lines(40, "t");
    r.s.settle(&r.t);
    let snap = r.s.history();
    let before: Vec<_> = (snap.first_line().get()..snap.sealed_end().get())
        .map(|x| snap.line(id_at(x)).unwrap().unwrap().text)
        .collect();
    r.resize(12, 10, true, true);
    let after: Vec<_> = (snap.first_line().get()..snap.sealed_end().get())
        .map(|x| snap.line(id_at(x)).unwrap().unwrap().text)
        .collect();
    assert_eq!(before, after);
    assert!(r.s.frozen().tail_epoch() > snap.tail_epoch());
}

/// Catches: a prune whose victim is the open tail or the newest closed line: with a cap of one
/// line, the one kept is always the last closed line, and appending goes on after it.
#[test]
fn prune_never_removes_the_open_line_or_the_newest_closed_one() {
    let mut r = Rig::new(4, 10).small_blocks(4);
    r.s.set_history_budget(HistoryBudget::new(Some(1), 1 << 30, 1 << 20).unwrap());
    for i in 0..200 {
        r.line(&format!("n{i}"));
        r.s.settle(&r.t);
        let f = r.s.frozen();
        assert!(f.lines() <= 1);
        if f.lines() == 1 {
            let newest = f
                .line(id_at(f.frozen_end().get() - 1))
                .unwrap()
                .unwrap()
                .text;
            assert_eq!(
                r.frozen_lines(),
                [newest],
                "the single kept line is the newest closed one"
            );
        }
        assert!(f.first_line() <= f.frozen_end());
        r.s.check_history().unwrap();
    }
}

#[test]
fn a_flood_of_notices_stays_bounded() {
    let mut r = Rig::new(3, 10).small_blocks(2);
    r.s.set_history_budget(HistoryBudget::new(Some(5), 1 << 30, 1 << 20).unwrap());
    for i in 0..5_000 {
        r.line("n");
        if i % 2 == 0 {
            let to = id_at(
                r.s.frozen()
                    .frozen_end()
                    .get()
                    .saturating_sub(1)
                    .max(r.s.frozen().first_line().get()),
            );
            r.s.truncate_tail(to, false);
        }
    }
    let mut out = Vec::new();
    r.s.take_notices(&mut out);
    assert!(out.len() <= NOTICE_QUEUE_MAX);
}

#[test]
fn hostile_sizes_are_refused_and_change_nothing() {
    let mut r = Rig::new(4, 10);
    r.lines(10, "h");
    let lines = r.all_lines();
    let mut tr = [CursorTrack {
        row: 3,
        col: 9,
        pending_wrap: true,
    }];
    for (rows, cols) in [
        (u16::MAX, u16::MAX),
        (u16::MAX, 1000),
        (1000, u16::MAX),
        (8192, 8192),
    ] {
        let e =
            r.s.resize(&mut r.t, Size { rows, cols }, opts(true), &mut tr);
        assert_eq!(e.unwrap_err(), ResizeError::TooLarge, "{rows}x{cols}");
    }
    assert_eq!(
        (r.all_lines(), tr[0]),
        (
            lines,
            CursorTrack {
                row: 3,
                col: 9,
                pending_wrap: true
            }
        )
    );
}

#[test]
fn the_smallest_and_widest_windows_survive_a_long_session() {
    let mut r = Rig::new(5, 12).small_blocks(3);
    r.line("a line with some words in it that wraps");
    for (rows, cols) in [(1, 1), (2, 1), (1, 2), (30, 3), (3, 90), (1, 1), (5, 12)] {
        r.resize(rows, cols, true, true);
        r.s.check_history().unwrap();
    }
    assert_eq!(
        r.all_lines().concat().replace(' ', ""),
        "alinewithsomewordsinitthatwraps"
    );
}

#[test]
fn a_wide_character_at_width_one_does_not_loop_or_vanish() {
    let mut r = Rig::new(3, 6);
    let _ = r.s.grid_mut().put(
        0,
        0,
        '\u{4e2d}',
        2,
        history_support::D,
        tililix_engine::storage::CellAttrs::NONE,
    );
    r.cur = 1;
    r.resize(3, 1, true, false);
    assert_eq!(r.s.grid().row_cells(0)[0].scalar(), Some('\u{4e2d}'));
    r.resize(3, 6, true, false);
}

#[test]
fn a_million_cell_open_prefix_is_not_thawed_at_width_one() {
    let mut r = Rig::new(3, 64).small_blocks(4);
    let long = "y".repeat(40_000);
    r.line(&long);
    r.lines(5, "z");
    r.s.settle(&r.t);
    let before = r.s.frozen().lines();
    r.resize(3, 1, true, true);
    assert!(
        r.s.frozen().lines() + 10 >= before,
        "history is not eaten by an oversized thaw"
    );
    r.s.check_history().unwrap();
}

/// Catches: a truncate that decodes the whole history for one prompt redraw.
#[test]
fn truncate_decodes_a_bounded_number_of_lines() {
    let mut r = Rig::new(4, 10).small_blocks(256);
    r.lines(30_000, "b");
    r.s.settle(&r.t);
    let rep = r.s.truncate_tail(
        id_at(tililix_engine::storage::LineId::ORIGIN.get() + 1),
        false,
    );
    assert_eq!(rep.lines_removed, 16_384);
    assert!(rep.clamped_to.is_some());
}
