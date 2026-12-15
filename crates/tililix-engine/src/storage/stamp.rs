//! The grid's write clock: the stamp each mutated row carries and the comparison readers make.

use super::ids::Gen;

/// The `seen` value of a reader that has captured nothing: every row is newer.
pub const UNSEEN: Gen = Gen(0);

/// Whether a row stamped `changed_at` was written after the capture that returned `seen`.
pub const fn changed_since(changed_at: u64, seen: Gen) -> bool {
    changed_at > seen.0
}

/// The write clock of one grid. Writers stamp `now()`; a capture returns it and moves on, so every
/// later write carries a larger stamp than the returned value.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Clock {
    now: u64,
}

impl Clock {
    pub(crate) const fn new() -> Clock {
        Clock { now: 1 }
    }

    pub(crate) const fn now(&self) -> u64 {
        self.now
    }

    pub(crate) fn capture(&mut self) -> Gen {
        let seen = self.now;
        self.now = self.now.saturating_add(1);
        Gen(seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_returns_the_clock_and_moves_it_on() {
        let mut clock = Clock::new();
        assert_eq!(clock.now(), 1);
        let first = clock.capture();
        assert_eq!(first, Gen(1));
        assert_eq!(clock.now(), 2);
        assert!(
            !changed_since(1, first),
            "a write before the capture is not newer"
        );
        assert!(changed_since(clock.now(), first), "a write after it is");
    }

    #[test]
    fn unseen_makes_every_stamp_newer() {
        assert!(changed_since(1, UNSEEN));
        assert!(changed_since(Clock::new().now(), UNSEEN));
    }

    #[test]
    fn two_readers_keep_independent_marks() {
        let mut clock = Clock::new();
        let a = clock.capture();
        let stamp_between = clock.now();
        let b = clock.capture();
        assert!(
            changed_since(stamp_between, a),
            "reader A has not seen the write between"
        );
        assert!(
            !changed_since(stamp_between, b),
            "reader B captured after it"
        );
    }
}
