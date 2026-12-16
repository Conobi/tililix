//! ED3, RIS and the history switch: what they drop, what they keep rising, who they revoke.

mod history_support;
use history_support::{id_at, Rig};
use tililix_engine::storage::{
    Fill, HistoryMode, NoticeKind, ReadError, Region, ScreenSet, Size, TableBudgets,
};

fn filled() -> Rig {
    let mut rig = Rig::new(4, 20).small_blocks(4);
    rig.lines(100, "x");
    rig.s.settle(&rig.t);
    rig
}

#[test]
fn ed3_ris_ids_keep_rising() {
    let mut rig = filled();
    let end = rig.s.frozen().frozen_end();
    rig.s.erase_scrollback();
    assert_eq!(rig.s.frozen().first_line(), rig.s.frozen().frozen_end());
    assert_eq!(rig.s.frozen().frozen_end(), rig.s.first_live_line());
    assert!(rig.s.first_live_line() >= end, "ids never go back");
    let was = rig.s.first_live_line();
    rig.lines(10, "after");
    rig.s.settle(&rig.t);
    assert!(rig.s.frozen().first_line() >= was);
    rig.s.reset();
    assert!(rig.s.first_live_line() > was, "RIS continues the id clock");
}

/// Catches: freezing the pending rows before dropping them (ED3 would then leave history).
#[test]
fn ed3_drops_the_pending_ring() {
    let mut rig = Rig::new(4, 20);
    rig.lines(9, "p");
    assert!(rig.s.pending_len() > 0, "rows wait in the ring");
    rig.s.erase_scrollback();
    assert_eq!(rig.s.pending_len(), 0);
    rig.s.settle(&rig.t);
    assert_eq!(rig.s.frozen().lines(), 0, "nothing came back");
    assert_eq!(
        rig.s.stats().pending_dropped,
        0,
        "dropped by ED3, not by the fail-safe"
    );
}

/// Catches: a snapshot left readable after ED3, or revoked only through the notice queue. The
/// registry revoke and the clear epoch are two guards for the same thing; this test passes with
/// either alone, and `ed3_and_ris_bump_the_clear_epoch` pins the epoch.
#[test]
fn a_snapshot_taken_before_ed3_is_revoked_at_once() {
    let mut rig = filled();
    let snap = rig.s.history();
    assert!(snap.line(snap.first_line()).unwrap().is_some());
    rig.s.erase_scrollback();
    assert!(snap.is_stale());
    assert_eq!(
        snap.line(snap.first_line()).unwrap_err(),
        ReadError::Revoked
    );
    let fresh = rig.s.history();
    assert!(!fresh.is_stale());
    assert_eq!(fresh.line(id_at(fresh.first_line().get())).unwrap(), None);
}

#[test]
fn ed3_posts_one_cleared_notice_covering_the_dropped_lines() {
    let mut rig = filled();
    let (first, end) = (rig.s.frozen().first_line(), rig.s.frozen().frozen_end());
    let mut out = Vec::new();
    rig.s.take_notices(&mut out);
    rig.s.erase_scrollback();
    rig.s.take_notices(&mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(
        (out[0].kind, out[0].lines.clone()),
        (NoticeKind::Cleared, first..end)
    );
}

#[test]
fn ris_blanks_the_grid_and_every_flag_and_bumps_the_layout() {
    let mut rig = filled();
    rig.line("keep me not");
    let gen = rig.s.layout_gen();
    rig.s.reset();
    assert!(rig.s.layout_gen() > gen);
    for r in 0..rig.s.size().rows {
        assert!(rig
            .s
            .grid()
            .row_cells(r)
            .iter()
            .all(|c| c.scalar().is_none()));
        assert!(!rig.s.grid().row_flags(r).wrap());
    }
    assert_eq!(rig.s.frozen().lines(), 0);
    assert_eq!(rig.s.pending_len(), 0);
}

#[test]
fn switching_history_off_clears_it_and_rows_then_leave_unrecorded() {
    let mut rig = filled();
    let snap = rig.s.history();
    rig.s.set_history_mode(HistoryMode::Off);
    assert!(snap.is_stale());
    assert_eq!(rig.s.frozen().lines(), 0);
    rig.lines(50, "gone");
    rig.s.settle(&rig.t);
    assert_eq!(rig.s.frozen().lines(), 0);
    assert_eq!(rig.s.pending_len(), 0);
}

#[test]
fn clearing_the_screen_into_history_keeps_ids_in_order() {
    let mut rig = Rig::new(3, 10);
    rig.line("one");
    rig.line("two");
    rig.s.clear_screen_into_history(&rig.t);
    rig.s.settle(&rig.t);
    assert_eq!(&rig.frozen_lines()[..2], ["one", "two"]);
    rig.cur = 0;
    rig.line("three");
    let full = Region::full(rig.s.size());
    rig.s.scroll_up(&rig.t, full, 3, Fill::BLANK);
    rig.s.settle(&rig.t);
    assert!(rig.frozen_lines().contains(&"three".to_owned()));
}

#[test]
fn a_screen_set_reset_clears_both_screens_and_the_tables() {
    let mut set = ScreenSet::new(Size { rows: 3, cols: 8 }, TableBudgets::default(), 1).unwrap();
    let epoch = set.tables().epoch();
    set.reset();
    assert!(set.tables().epoch() > epoch);
    assert_eq!(
        set.get(tililix_engine::storage::ScreenKey::Primary)
            .frozen()
            .lines(),
        0
    );
}

/// Catches: a clear that revokes snapshots but leaves the clear epoch where it was, so a reader
/// comparing epochs would not learn that the history it cached is gone.
#[test]
fn ed3_and_ris_bump_the_clear_epoch() {
    let mut rig = filled();
    let e0 = rig.s.history_state().clear_epoch;
    rig.s.erase_scrollback();
    let e1 = rig.s.history_state().clear_epoch;
    assert!(e1 > e0);
    rig.lines(20, "again");
    rig.s.reset();
    assert!(rig.s.history_state().clear_epoch > e1);
}
