//! Memory only snapshots keep alive is counted and capped; the oldest snapshot pays.

mod history_support;
use history_support::Rig;
use tililix_engine::storage::history::MAX_LIVE_SNAPSHOTS;
use tililix_engine::storage::{HistoryBudget, ReadError};

fn budget(lines: u64) -> HistoryBudget {
    HistoryBudget::new(Some(lines), 1 << 30, 1 << 20).unwrap()
}

fn rig_with_blocks() -> Rig {
    let mut rig = Rig::new(4, 20).small_blocks(4);
    rig.lines(400, "held ");
    rig.s.settle(&rig.t);
    rig
}

/// Catches: counting blocks that are still in the live list, or forgetting the 256-byte overhead
/// (the expected value is the drop in `stored_bytes`, which includes it).
#[test]
fn snapshot_held_memory_is_counted() {
    let mut rig = rig_with_blocks();
    let snap = rig.s.history();
    assert_eq!(rig.s.snapshot_held_bytes(), 0, "nothing left yet");
    let stored = rig.s.frozen().stored_bytes();
    rig.s.set_history_budget(budget(40));
    let dropped = stored - rig.s.frozen().stored_bytes();
    assert!(dropped > 0);
    assert_eq!(
        rig.s.snapshot_held_bytes(),
        dropped,
        "exactly the blocks only the snapshot holds"
    );
    assert!(
        snap.line(snap.first_line()).unwrap().is_some(),
        "and it still reads"
    );
    drop(snap);
    rig.s.trim_snapshots();
    assert_eq!(
        rig.s.snapshot_held_bytes(),
        0,
        "back to zero when they drop"
    );
}

#[test]
fn without_a_snapshot_nothing_is_held() {
    let mut rig = rig_with_blocks();
    rig.s.set_history_budget(budget(40));
    assert_eq!(rig.s.snapshot_held_bytes(), 0);
}

/// Catches: revoking the youngest instead of the oldest, or not releasing the older entries
/// once the oldest snapshot is gone (the young one would be revoked too).
#[test]
fn held_memory_cap_revokes_the_oldest_snapshot() {
    let mut rig = rig_with_blocks();
    let old = rig.s.history();
    let stored = rig.s.frozen().stored_bytes();
    rig.s.set_history_budget(budget(300));
    let a = stored - rig.s.frozen().stored_bytes();
    assert!(a > 0 && rig.s.snapshot_held_bytes() == a);
    rig.s.set_max_snapshot_held_bytes(a + 1);
    let young = rig.s.history();
    // Nothing may leave while the young snapshot is the only holder, or it would pay too.
    rig.s.set_history_budget(budget(10_000));
    rig.lines(200, "more ");
    rig.s.settle(&rig.t);
    rig.s.set_history_budget(budget(450));
    assert!(
        matches!(old.line(old.first_line()), Err(ReadError::Revoked)),
        "the oldest paid"
    );
    assert!(old.is_stale());
    assert!(
        young.line(young.first_line()).is_ok(),
        "the younger one survives"
    );
    assert!(rig.s.snapshots_revoked() >= 1);
    assert!(rig.s.snapshot_held_bytes() <= a + 1);
}

/// Catches: a registry cap that revokes the snapshot being registered.
#[test]
fn the_live_snapshot_cap_revokes_the_oldest_never_the_new_one() {
    let mut rig = rig_with_blocks();
    let all: Vec<_> = (0..=MAX_LIVE_SNAPSHOTS).map(|_| rig.s.history()).collect();
    assert!(all[0].is_stale(), "the first is the victim");
    assert!(matches!(
        all[0].line(all[0].first_line()),
        Err(ReadError::Revoked)
    ));
    let last = all.last().unwrap();
    assert!(
        !last.is_stale(),
        "the one just registered is never the victim"
    );
    assert!(last.line(last.first_line()).unwrap().is_some());
    assert!(all[1..].iter().all(|s| !s.is_stale()));
    assert_eq!(rig.s.snapshots_revoked(), 1);
}

#[test]
fn a_dropped_snapshot_frees_its_registry_slot_on_the_next_trim() {
    let mut rig = rig_with_blocks();
    for _ in 0..(3 * MAX_LIVE_SNAPSHOTS) {
        let _ = rig.s.history();
    }
    assert_eq!(
        rig.s.snapshots_revoked(),
        0,
        "dropped snapshots are dead entries, not live ones"
    );
}

/// Catches: dead entries counting toward the cap, so one snapshot the host keeps is revoked
/// by a few thousand per-frame snapshots it dropped at once (`history()` runs every frame).
#[test]
fn dropped_snapshots_never_revoke_an_older_live_one() {
    let mut rig = rig_with_blocks();
    let kept = rig.s.history();
    for _ in 0..(MAX_LIVE_SNAPSHOTS + 10) {
        let _ = rig.s.history();
    }
    assert!(!kept.is_stale(), "nothing live was over the cap");
    assert_eq!(rig.s.snapshots_revoked(), 0);
    assert!(kept.line(kept.first_line()).unwrap().is_some());
}

/// Catches: blocks that leave while only dead snapshots trail the registry being counted as
/// held by nobody, or by the dead: the older live snapshot still holds them.
#[test]
fn blocks_leaving_behind_dead_snapshots_stay_held_for_the_live_older_one() {
    let mut rig = rig_with_blocks();
    let kept = rig.s.history();
    for _ in 0..50 {
        let _ = rig.s.history();
    }
    let stored = rig.s.frozen().stored_bytes();
    rig.s.set_history_budget(budget(40));
    let dropped = stored - rig.s.frozen().stored_bytes();
    assert!(dropped > 0);
    assert_eq!(rig.s.snapshot_held_bytes(), dropped);
    assert!(kept.line(kept.first_line()).unwrap().is_some());
}

/// A snapshot's decode cache is lazy and capped: holding many snapshots costs nothing until one
/// reads, and one that reads everything keeps at most its budget.
#[test]
fn a_snapshot_cache_is_empty_until_it_reads_and_never_passes_its_budget() {
    use tililix_engine::storage::MIN_CACHE_BYTES;
    let mut rig = rig_with_blocks();
    let snaps: Vec<_> = (0..64).map(|_| rig.s.history()).collect();
    assert!(snaps.iter().all(|s| s.cache_stats().bytes == 0));
    let s = &snaps[0];
    for raw in s.first_line().get()..s.sealed_end().get() {
        let _ = s.line(history_support::id_at(raw)).unwrap();
    }
    let st = s.cache_stats();
    assert!(st.decodes > 0 && st.bytes > 0);
    assert!(st.bytes <= MIN_CACHE_BYTES, "{} bytes", st.bytes);
    assert!(snaps[1..].iter().all(|s| s.cache_stats().bytes == 0));
}

/// Catches: a block born after a snapshot counted as held by it when the tail is cut back: the
/// snapshot never saw that block, so nothing is kept alive for it.
#[test]
fn blocks_born_after_a_snapshot_are_not_held_for_it() {
    let mut rig = rig_with_blocks();
    let snap = rig.s.history();
    rig.lines(200, "later ");
    rig.s.settle(&rig.t);
    assert!(rig.s.frozen().sealed_end() > snap.sealed_end());
    rig.s.truncate_tail(snap.sealed_end(), false);
    assert_eq!(rig.s.snapshot_held_bytes(), 0);
    assert!(snap.line(snap.first_line()).unwrap().is_some());
}
