//! `dhat` counts: charging and dropping a lease allocates nothing (the hot path of every
//! transmission), alone in its file because dhat needs the global allocator.

#![cfg(not(shuttle))]

use tililix_engine::graphics::budget::{ChargeKind, Charger, GraphicsPool, NoEvictor, PaneShare};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::storage::ScreenKey;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn charging_and_dropping_leases_allocates_nothing() {
    let limits = GraphicsLimits::default();
    let pool = GraphicsPool::new(limits.pool_bytes());
    let pane = PaneShare::new(&limits);
    let mut none = NoEvictor;
    let _profiler = dhat::Profiler::builder().testing().build();
    // dhat counts the whole process, so libtest's main thread can add a block to a window. A real
    // per-iteration allocation is in every window: the quietest of five must be empty.
    let mut quietest = u64::MAX;
    for _ in 0..5 {
        let before = dhat::HeapStats::get().total_blocks;
        for _ in 0..1_000 {
            let mut charger = Charger::new(&pool, &pane, ScreenKey::Primary, &mut none, None);
            let mut lease = charger.charge(4_096, ChargeKind::Upload).expect("fits");
            charger.grow(&mut lease, 4_096).expect("grows");
            lease.shrink_to(100);
            let part = lease.split_off(50);
            drop(part);
            drop(lease);
        }
        quietest = quietest.min(dhat::HeapStats::get().total_blocks - before);
    }
    assert_eq!(
        quietest, 0,
        "the charge path allocated at least {quietest} blocks in every window of 1000"
    );
    assert_eq!(pool.used(), 0);
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    charging_and_dropping_leases_allocates_nothing();
}
