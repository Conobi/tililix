//! Snapshots: O(1) to take, complete while held, isolated from the writer, readable off thread.

mod history_support;
use history_support::{id_at, Rig};
use tililix_engine::storage::{HistoryBudget, HistorySnapshot, ReadError};
use tililix_engine::sync::thread;

fn texts(s: &HistorySnapshot) -> Vec<String> {
    (s.first_line().get()..s.sealed_end().get())
        .map(|raw| {
            s.line(id_at(raw))
                .expect("not revoked")
                .expect("in range")
                .text
        })
        .collect()
}

#[test]
fn a_snapshot_is_send_and_sync() {
    fn check<T: Send + Sync + Clone>() {}
    check::<HistorySnapshot>();
}

#[test]
fn history_shares_one_view_until_something_is_published() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(100, "a");
    rig.s.settle(&rig.t);
    let (a, b) = (rig.s.history(), rig.s.history());
    assert_eq!(a.view_id(), b.view_id());
    rig.lines(100, "b");
    rig.s.settle(&rig.t);
    assert!(rig.s.history().view_id() > a.view_id());
}

#[test]
fn a_snapshot_covers_sealed_blocks_only() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(61, "s");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let f = rig.s.frozen();
    assert!(snap.sealed_end() <= f.frozen_end());
    assert!(
        snap.sealed_end() < f.frozen_end(),
        "the tail holds closed lines no block has"
    );
    assert!(
        snap.line(snap.sealed_end()).unwrap().is_none(),
        "the tail is not in the view"
    );
    assert!(
        snap.line(snap.first_line()).unwrap().is_some(),
        "no id exists below the origin, so the first line is the edge"
    );
    assert_eq!(
        texts(&snap).len() as u64,
        snap.sealed_end().get() - snap.first_line().get()
    );
}

/// Catches: a snapshot that reads through the engine's live list, so prune or later seals
/// change what it returns.
#[test]
fn snapshot_isolated_from_writer() {
    let mut rig = Rig::new(4, 20).small_blocks(8);
    rig.lines(200, "iso ");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let before = texts(&snap);
    assert!(before.len() >= 150);
    rig.s
        .set_history_budget(HistoryBudget::new(Some(10), 1 << 30, 1 << 20).unwrap());
    rig.lines(500, "later ");
    rig.s.settle(&rig.t);
    assert_eq!(
        texts(&snap),
        before,
        "complete and unchanged however long it is held"
    );
    assert!(rig.s.frozen().first_line() > snap.first_line());
}

#[test]
fn a_snapshot_reads_on_another_thread_while_the_writer_prunes() {
    let mut rig = Rig::new(4, 20).small_blocks(4);
    rig.lines(300, "t ");
    rig.s.settle(&rig.t);
    let snap = rig.s.history();
    let want = texts(&snap);
    let reader = thread::spawn(move || {
        for _ in 0..50 {
            assert_eq!(texts(&snap), want);
        }
    });
    rig.s
        .set_history_budget(HistoryBudget::new(Some(5), 1 << 30, 1 << 20).unwrap());
    rig.lines(2000, "w ");
    reader.join().expect("reader");
}

#[test]
fn a_publish_copies_at_most_one_chunk_even_with_a_snapshot_held() {
    let mut rig = Rig::new(4, 20).small_blocks(1);
    rig.lines(700, "c");
    rig.s.settle(&rig.t);
    let held = rig.s.history();
    let before = rig.s.stats().chunks_copied;
    rig.lines(1, "one more");
    rig.s.settle(&rig.t);
    assert!(rig.s.stats().chunks_copied - before <= 1);
    assert!(matches!(held.line(held.first_line()), Ok(Some(_))));
    let _ = ReadError::Revoked;
}
