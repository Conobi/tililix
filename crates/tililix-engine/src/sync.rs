//! The engine's one door to thread primitives.
//!
//! Every `Arc`, lock, atomic, channel and thread in the engine comes from here, so
//! `RUSTFLAGS='--cfg shuttle'` swaps the whole engine to shuttle's randomised
//! scheduler for the concurrency tests. `clippy.toml` disallows the `std` originals
//! everywhere else. There is no `loom` branch: add one only if a hand-rolled atomic
//! protocol ever appears.
#![allow(clippy::disallowed_types, clippy::disallowed_methods)]

#[cfg(not(shuttle))]
pub use std::sync::{
    atomic, mpsc, Arc, Condvar, LockResult, Mutex, MutexGuard, RwLock, RwLockReadGuard,
    RwLockWriteGuard, TryLockError, TryLockResult, Weak,
};
#[cfg(not(shuttle))]
pub use std::thread;

#[cfg(shuttle)]
pub use shuttle::sync::{
    atomic, mpsc, Arc, Condvar, LockResult, Mutex, MutexGuard, RwLock, RwLockReadGuard,
    RwLockWriteGuard, TryLockError, TryLockResult, Weak,
};
#[cfg(shuttle)]
pub use shuttle::thread;

/// Locks `m`, ignoring poisoning.
///
/// A panic while a guard is held poisons the lock. The host contains the panic at
/// the feed boundary and marks the pane dead, so the data is never trusted again but
/// must stay reachable to be read and dropped.
pub fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Read-locks `l`, ignoring poisoning (see [`lock`]).
pub fn read<T: ?Sized>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Write-locks `l`, ignoring poisoning (see [`lock`]).
pub fn write<T: ?Sized>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(all(test, not(shuttle)))]
mod tests {
    use super::*;

    #[test]
    fn the_std_primitives_are_re_exported_unchanged() {
        let shared: std::sync::Arc<std::sync::Mutex<u8>> = Arc::new(Mutex::new(1));
        let counter: &std::sync::atomic::AtomicU64 = &atomic::AtomicU64::new(0);
        assert_eq!(*lock(&shared), 1);
        assert_eq!(counter.load(atomic::Ordering::Relaxed), 0);
    }

    #[test]
    fn lock_returns_the_value_of_a_poisoned_mutex() {
        let shared = Arc::new(Mutex::new(5_u32));
        let held = Arc::clone(&shared);
        let joined = thread::spawn(move || {
            let _guard = held.lock().expect("not yet poisoned");
            panic!("poison the mutex");
        })
        .join();
        assert!(joined.is_err());
        assert!(shared.is_poisoned());
        assert_eq!(*lock(&shared), 5);
    }

    #[test]
    fn read_and_write_ignore_a_poisoned_rwlock() {
        let shared = Arc::new(RwLock::new(7_u32));
        let held = Arc::clone(&shared);
        let joined = thread::spawn(move || {
            let _guard = held.write().expect("not yet poisoned");
            panic!("poison the lock");
        })
        .join();
        assert!(joined.is_err());
        assert_eq!(*read(&shared), 7);
        *write(&shared) = 8;
        assert_eq!(*read(&shared), 8);
    }
}
