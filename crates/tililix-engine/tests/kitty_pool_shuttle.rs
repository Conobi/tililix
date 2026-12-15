//! Runs only with `RUSTFLAGS='--cfg shuttle'`: the pool and the generation clock under
//! shuttle's randomised scheduler (a pass is not a proof; the counter step is proved by Kani).
#![cfg(shuttle)]
#![allow(clippy::disallowed_types, clippy::disallowed_methods)] // crate::sync re-exports the std types; wave 0 aliases them

use tililix_engine::graphics::budget::{ChargeKind, Charger, GraphicsPool, NoEvictor, PaneShare};
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::{lock, thread, Arc, Mutex};

#[test]
fn pool_never_exceeds_limit_two_threads() {
    shuttle::check_random(
        || {
            let limits = GraphicsLimits::tiny();
            let pool = GraphicsPool::new(6_000);
            let workers: Vec<_> = (0..2)
                .map(|_| {
                    let pool = Arc::clone(&pool);
                    let pane = PaneShare::new(&limits);
                    thread::spawn(move || {
                        for _ in 0..3 {
                            let mut none = NoEvictor;
                            let mut charger =
                                Charger::new(&pool, &pane, ScreenKey::Primary, &mut none, None);
                            if let Ok(lease) = charger.charge(4_000, ChargeKind::Pixels) {
                                assert!(pool.used() <= pool.limit(), "over the limit");
                                drop(lease);
                            }
                        }
                    })
                })
                .collect();
            for worker in workers {
                worker.join().expect("worker");
            }
            assert_eq!(pool.used(), 0);
            assert_eq!(pool.accounting_errors(), 0);
        },
        2_000,
    );
}

#[test]
fn a_lease_dropped_on_another_thread_returns_its_bytes() {
    shuttle::check_random(
        || {
            let limits = GraphicsLimits::tiny();
            let pool = GraphicsPool::new(16_384);
            let pane = PaneShare::new(&limits);
            let mut none = NoEvictor;
            let lease = Charger::new(&pool, &pane, ScreenKey::Alternate, &mut none, None)
                .charge(1_000, ChargeKind::Upload)
                .expect("fits");
            let other = thread::spawn(move || drop(lease));
            let seen = pool.used();
            assert!(seen == 1_000 || seen == 0);
            other.join().expect("worker");
            assert_eq!(pool.used(), 0);
            assert_eq!(pane.in_flight(), 0);
        },
        500,
    );
}

#[test]
fn generations_are_unique_in_every_schedule() {
    shuttle::check_random(
        || {
            let pool = GraphicsPool::new(1);
            let seen = Arc::new(Mutex::new(Vec::new()));
            let workers: Vec<_> = (0..2)
                .map(|_| {
                    let pool = Arc::clone(&pool);
                    let seen = Arc::clone(&seen);
                    thread::spawn(move || {
                        for _ in 0..3 {
                            let generation = pool.next_generation();
                            lock(&seen).push(generation);
                        }
                    })
                })
                .collect();
            for worker in workers {
                worker.join().expect("worker");
            }
            let mut all = lock(&seen).clone();
            all.sort_unstable();
            let total = all.len();
            all.dedup();
            assert_eq!(all.len(), total);
            assert!(all.iter().all(|g| *g != 0));
        },
        500,
    );
}
