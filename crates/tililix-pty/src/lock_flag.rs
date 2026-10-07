//! Marks that the current thread holds a terminal lock. It lives here, the
//! lowest crate that must check it: PtyWriter asserts that no write happens
//! under the lock.

use std::cell::Cell;
use std::marker::PhantomData;

thread_local! {
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

/// Proof that this thread holds a terminal lock; clears the flag on drop. `!Send`.
///
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<tililix_pty::lock_flag::InsideTerminalLock>();
/// ```
pub struct InsideTerminalLock {
    _not_send: PhantomData<*const ()>,
}

impl InsideTerminalLock {
    /// `None` when this thread already holds one (a nested acquisition).
    pub fn enter() -> Option<Self> {
        // Lazy on purpose: an eagerly built marker would be dropped on
        // refusal and clear the flag the outer marker still owns.
        INSIDE.with(|inside| {
            (!inside.replace(true)).then(|| Self {
                _not_send: PhantomData,
            })
        })
    }
}

impl Drop for InsideTerminalLock {
    fn drop(&mut self) {
        INSIDE.with(|inside| inside.set(false));
    }
}

/// Whether this thread holds a terminal lock right now.
pub fn inside_terminal_lock() -> bool {
    INSIDE.with(Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_is_set_while_a_marker_lives() {
        assert!(!inside_terminal_lock());
        let marker = InsideTerminalLock::enter().expect("first enter");
        assert!(inside_terminal_lock());
        drop(marker);
        assert!(!inside_terminal_lock());
    }

    #[test]
    fn a_second_marker_on_the_same_thread_is_refused() {
        let _marker = InsideTerminalLock::enter().expect("first enter");
        assert!(InsideTerminalLock::enter().is_none());
        assert!(inside_terminal_lock(), "a refused enter cleared the flag");
    }

    #[test]
    fn the_flag_is_per_thread() {
        let _marker = InsideTerminalLock::enter().expect("enter here");
        let elsewhere = std::thread::spawn(|| {
            (
                inside_terminal_lock(),
                InsideTerminalLock::enter().is_some(),
            )
        })
        .join()
        .expect("other thread");
        assert_eq!(elsewhere, (false, true));
    }
}
