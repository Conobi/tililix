//! `history_state` and the history fields of `MemoryUsage`.

mod history_support;
use history_support::Rig;
use tililix_engine::storage::{
    HistoryBudget, HistoryMode, ScreenKey, ScreenSet, Size, TableBudgets,
};

#[test]
fn the_state_reports_the_ranges_and_epochs() {
    let mut r = Rig::new(4, 10).small_blocks(4);
    r.lines(60, "s");
    r.s.settle(&r.t);
    let st = r.s.history_state();
    assert_eq!(st.first_line, r.s.frozen().first_line());
    assert_eq!(st.frozen_end, r.s.frozen().frozen_end());
    assert_eq!(st.lines, r.s.frozen().lines());
    assert_eq!(st.stored_bytes, r.s.frozen().stored_bytes());
    assert_eq!(st.unsealed_region_lines, 0);
    assert!(matches!(st.mode, HistoryMode::On(_)));
    let (clear, tail) = (st.clear_epoch, st.tail_epoch);
    r.s.erase_scrollback();
    let st = r.s.history_state();
    assert!(st.clear_epoch > clear && st.tail_epoch > tail && st.lines == 0);
}

#[test]
fn a_taken_overflow_flag_is_cleared_in_the_state() {
    let mut r = Rig::new(3, 10).small_blocks(2);
    let st = r.s.history_state();
    assert!(!st.notices_overflowed);
    r.lines(3, "a");
}

#[test]
fn usage_carries_history_numbers() {
    let mut set = ScreenSet::new(Size { rows: 4, cols: 10 }, TableBudgets::default(), 1).unwrap();
    {
        let p = set.get_mut(ScreenKey::Primary);
        p.set_history_budget(HistoryBudget::new(Some(30), 1 << 30, 1 << 20).unwrap());
    }
    let snap = set.get_mut(ScreenKey::Primary).history();
    let u = set.usage();
    assert_eq!(u.snapshots_revoked, 0);
    assert_eq!(u.snapshot_held_bytes, 0);
    assert_eq!(u.lines, set.get(ScreenKey::Primary).history_state().lines);
    drop(snap);
}
