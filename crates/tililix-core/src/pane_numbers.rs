//! Public pane numbers: small positive integers, per running process, never reused.
//!
//! The CLI and `TILILIX_PANE` name panes by number rather than by `PaneId`
//! (a uuid). Numbers are not persisted. A moved pane keeps its number because
//! it keeps its `PaneId`.

use std::collections::{HashMap, HashSet};

use crate::PaneId;

/// The number <-> pane map. Invariant: a number, once handed out, never names
/// another pane, even after its pane is gone (like tmux `%N`), so a stale
/// `TILILIX_PANE` fails with "no pane N" instead of hitting a stranger.
#[derive(Debug, Default)]
pub struct PaneNumbers {
    last: u32,
    by_pane: HashMap<PaneId, u32>,
    by_number: HashMap<u32, PaneId>,
}

impl PaneNumbers {
    /// The pane's number, handing out the next one (from 1) if it has none.
    pub fn assign(&mut self, pane: PaneId) -> u32 {
        if let Some(n) = self.by_pane.get(&pane) {
            return *n;
        }
        self.last = self
            .last
            .checked_add(1)
            .expect("fewer than 2^32 panes per process");
        self.by_pane.insert(pane, self.last);
        self.by_number.insert(self.last, pane);
        self.last
    }

    /// The number of `pane`; `None` once released or if never assigned.
    pub fn number(&self, pane: PaneId) -> Option<u32> {
        self.by_pane.get(&pane).copied()
    }

    /// The live pane numbered `n`; `None` for a number never handed out or already released.
    pub fn resolve(&self, n: u32) -> Option<PaneId> {
        self.by_number.get(&n).copied()
    }

    /// Releases the numbers of every pane not in `live`; released numbers stay retired.
    pub fn retain(&mut self, live: &[PaneId]) {
        let live: HashSet<PaneId> = live.iter().copied().collect();
        self.by_pane.retain(|pane, _| live.contains(pane));
        self.by_number.retain(|_, pane| live.contains(pane));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::IdSource;

    #[test]
    fn numbers_start_at_one_and_are_stable() {
        let mut ids = IdSource::counter();
        let (a, b) = (ids.new_pane(), ids.new_pane());
        let mut numbers = PaneNumbers::default();
        assert_eq!(numbers.assign(a), 1);
        assert_eq!(numbers.assign(b), 2);
        assert_eq!(numbers.assign(a), 1, "assigning again keeps the number");
        assert_eq!(numbers.resolve(2), Some(b));
        assert_eq!(numbers.number(a), Some(1));
    }

    #[test]
    fn released_numbers_resolve_to_nothing_and_are_never_reused() {
        let mut ids = IdSource::counter();
        let (a, b, c) = (ids.new_pane(), ids.new_pane(), ids.new_pane());
        let mut numbers = PaneNumbers::default();
        numbers.assign(a);
        numbers.assign(b);
        numbers.retain(&[b]);
        assert_eq!(numbers.resolve(1), None);
        assert_eq!(numbers.number(a), None);
        assert_eq!(numbers.assign(c), 3, "1 is retired, not recycled");
        assert_eq!(numbers.resolve(2), Some(b));
    }
}
