//! Runs only with `RUSTFLAGS='--cfg shuttle'`: the publish and revocation protocol under
//! randomised schedules.
//!
//! Run: RUSTFLAGS='--cfg shuttle' cargo test -p tililix-engine --test storage_history_shuttle --test sync_shuttle --test kitty_pool_shuttle
//! (use a target directory of its own: the flag rebuilds the whole crate).
#![cfg(shuttle)]

mod history_support;
use history_support::{id_at, Rig};
use tililix_engine::storage::{HistoryBudget, ReadError};
use tililix_engine::sync::atomic::{AtomicBool, Ordering};
use tililix_engine::sync::{thread, Arc};

fn read_all(s: &tililix_engine::storage::HistorySnapshot) -> Result<Vec<String>, ReadError> {
    // A revoked snapshot reports empty bounds, so probe it first: the empty range would read as `Ok`.
    s.line(s.first_line())?;
    (s.first_line().get()..s.sealed_end().get())
        .map(|raw| {
            s.line(id_at(raw))
                .map(|l| l.map_or(String::new(), |l| l.text))
        })
        .collect()
}

/// Catches: a snapshot whose view is mutated in place by a seal or prune (a reader would see a
/// torn list: some old, some new blocks).
#[test]
fn snapshot_publish_is_never_torn() {
    shuttle::check_random(
        || {
            let mut rig = Rig::new(4, 20).small_blocks(2);
            rig.lines(40, "a");
            rig.s.settle(&rig.t);
            let snap = rig.s.history();
            let want = read_all(&snap).expect("fresh");
            let reader = thread::spawn(move || {
                for _ in 0..3 {
                    assert_eq!(read_all(&snap).expect("not cleared"), want);
                }
            });
            rig.s
                .set_history_budget(HistoryBudget::new(Some(5), 1 << 30, 1 << 20).unwrap());
            rig.lines(60, "b");
            rig.s.settle(&rig.t);
            reader.join().expect("reader");
        },
        200,
    );
}

/// Catches: a clear epoch that is bumped after the revoke flag is raised, or never published to
/// readers: a read that starts after ED3 returned must see `Revoked` in every schedule.
#[test]
fn clear_epoch_revokes_every_old_snapshot_in_every_schedule() {
    shuttle::check_random(
        || {
            let mut rig = Rig::new(4, 20).small_blocks(2);
            rig.lines(30, "a");
            rig.s.settle(&rig.t);
            let snap = rig.s.history();
            let done = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&done);
            let reader = thread::spawn(move || loop {
                let cleared = flag.load(Ordering::SeqCst);
                let r = read_all(&snap);
                if cleared {
                    assert_eq!(r, Err(ReadError::Revoked));
                    break;
                }
                assert!(r.is_ok() || r == Err(ReadError::Revoked));
                thread::yield_now();
            });
            rig.s.erase_scrollback();
            done.store(true, Ordering::SeqCst);
            reader.join().expect("reader");
        },
        200,
    );
}
