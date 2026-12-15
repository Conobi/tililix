//! The engine's one door to thread primitives.
//!
//! Every `Arc`, lock, atomic, channel and thread in the engine comes from here, so
//! `RUSTFLAGS='--cfg shuttle'` swaps the whole engine to shuttle's randomised
//! scheduler for the concurrency tests. `clippy.toml` disallows the `std` originals
//! everywhere else. There is no `loom` branch: add one only if a hand-rolled atomic
//! protocol ever appears.
//!
//! The banned types are exported as type aliases, not re-exports: a re-export resolves
//! to the `std` original, so `clippy.toml` would also flag every use of `crate::sync`.
//! An alias is its own item, so only a direct `std::sync::Arc` is rejected.
#![allow(clippy::disallowed_types, clippy::disallowed_methods)]

#[cfg(shuttle)]
use shuttle::sync as backend;
#[cfg(not(shuttle))]
use std::sync as backend;

/// Threads.
pub mod thread {
    #[cfg(shuttle)]
    use shuttle::thread as backend;
    #[cfg(not(shuttle))]
    use std::thread as backend;

    pub use backend::{current, yield_now, Builder, JoinHandle, Thread, ThreadId};

    /// Spawns a thread; a wrapper because a re-exported `spawn` resolves to the banned `std` one.
    pub fn spawn<F, T>(f: F) -> JoinHandle<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        backend::spawn(f)
    }
}

pub use backend::{
    LockResult, MutexGuard, RwLockReadGuard, RwLockWriteGuard, TryLockError, TryLockResult,
};

/// Reference-counted pointer; see the module docs for why this is an alias.
pub type Arc<T> = backend::Arc<T>;
/// Weak counterpart of [`Arc`].
pub type Weak<T> = backend::Weak<T>;
/// Mutual-exclusion lock.
pub type Mutex<T> = backend::Mutex<T>;
/// Reader-writer lock.
pub type RwLock<T> = backend::RwLock<T>;
/// Condition variable.
pub type Condvar = backend::Condvar;

/// Message channels.
pub mod mpsc {
    #[cfg(shuttle)]
    use shuttle::sync::mpsc as backend;
    #[cfg(not(shuttle))]
    use std::sync::mpsc as backend;

    pub use backend::{
        channel, sync_channel, RecvError, RecvTimeoutError, SendError, TryRecvError, TrySendError,
    };

    /// Sending half of a channel.
    pub type Sender<T> = backend::Sender<T>;
    /// Sending half of a bounded channel.
    pub type SyncSender<T> = backend::SyncSender<T>;
    /// Receiving half of a channel.
    pub type Receiver<T> = backend::Receiver<T>;
}

/// Atomic integers and flags.
pub mod atomic {
    #[cfg(shuttle)]
    use shuttle::sync::atomic as backend;
    #[cfg(not(shuttle))]
    use std::sync::atomic as backend;

    pub use backend::{fence, AtomicI16, AtomicI8, Ordering};

    /// Atomic `bool`.
    pub type AtomicBool = backend::AtomicBool;
    /// Atomic `u8`.
    pub type AtomicU8 = backend::AtomicU8;
    /// Atomic `u16`.
    pub type AtomicU16 = backend::AtomicU16;
    /// Atomic `u32`.
    pub type AtomicU32 = backend::AtomicU32;
    /// Atomic `u64`.
    pub type AtomicU64 = backend::AtomicU64;
    /// Atomic `usize`.
    pub type AtomicUsize = backend::AtomicUsize;
    /// Atomic `i32`.
    pub type AtomicI32 = backend::AtomicI32;
    /// Atomic `i64`.
    pub type AtomicI64 = backend::AtomicI64;
    /// Atomic `isize`.
    pub type AtomicIsize = backend::AtomicIsize;
}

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
