//! `dhat` counts: charging and dropping a lease allocates nothing (the hot path of every
//! transmission), alone in its file because dhat needs the global allocator.

#![cfg(not(shuttle))]

use tililix_engine::graphics::budget::{ChargeKind, Charger, GraphicsPool, NoEvictor, PaneShare};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::storage::ScreenKey;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[test]
fn charging_and_dropping_leases_allocates_nothing() {
    let limits = GraphicsLimits::default();
    let pool = GraphicsPool::new(limits.pool_bytes());
    let pane = PaneShare::new(&limits);
    let mut none = NoEvictor;
    let _profiler = dhat::Profiler::builder().testing().build();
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
    let after = dhat::HeapStats::get().total_blocks;
    assert_eq!(
        after,
        before,
        "the charge path allocated {} blocks",
        after - before
    );
    assert_eq!(pool.used(), 0);
}
