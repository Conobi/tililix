//! Runs only with `RUSTFLAGS='--cfg shuttle'`: `crate::sync` must hand out shuttle's types.
#![cfg(shuttle)]

use tililix_engine::sync::atomic::{AtomicUsize, Ordering};
use tililix_engine::sync::{lock, thread, Arc, Mutex};

#[test]
fn a_locked_counter_is_exact_in_every_schedule() {
    shuttle::check_random(
        || {
            let counter = Arc::new(Mutex::new(0_usize));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let counter = Arc::clone(&counter);
                    thread::spawn(move || *lock(&counter) += 1)
                })
                .collect();
            for handle in handles {
                handle.join().expect("worker panicked");
            }
            assert_eq!(*lock(&counter), 2);
        },
        200,
    );
}

#[test]
#[should_panic]
fn a_racy_counter_loses_an_update() {
    shuttle::check_random(
        || {
            let value = Arc::new(AtomicUsize::new(0));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let value = Arc::clone(&value);
                    thread::spawn(move || {
                        let seen = value.load(Ordering::SeqCst);
                        value.store(seen + 1, Ordering::SeqCst);
                    })
                })
                .collect();
            for handle in handles {
                handle.join().expect("worker panicked");
            }
            assert_eq!(value.load(Ordering::SeqCst), 2, "lost update");
        },
        1000,
    );
}
