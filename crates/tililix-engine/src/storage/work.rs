//! Exact work counters of the storage tables, per thread, for the hard bounds of the hostile-input gates.
//!
//! Compiled only for unit tests and under the `work-counters` feature; without either, `work_add!` expands
//! to nothing, so no product or speed build pays for them.

use std::cell::Cell;

/// What the tables did since the last [`reset`].
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Work {
    /// Calls of the folded multiply.
    pub fold_calls: u64,
    /// Slots examined by probes (one per slot visited, hit or miss).
    pub probe_slots: u64,
    /// Palette entries appended by block writers.
    pub palette_appends: u64,
    /// Cells the run encoder looked at (never more than the cells of the rows it was given).
    pub encoder_cells: u64,
}

thread_local! {
    static WORK: Cell<Work> = const { Cell::new(Work { fold_calls: 0, probe_slots: 0, palette_appends: 0, encoder_cells: 0 }) };
}

/// Zeroes every counter of this thread.
pub fn reset() {
    WORK.with(|w| w.set(Work::default()));
}

/// The counters of this thread since `reset`; they keep counting.
pub fn take() -> Work {
    WORK.with(Cell::get)
}

/// Adds `n` to the counter `field` picks out of the work record.
pub(crate) fn add(field: impl FnOnce(&mut Work) -> &mut u64, n: u64) {
    WORK.with(|w| {
        let mut v = w.get();
        let slot = field(&mut v);
        *slot = slot.saturating_add(n);
        w.set(v);
    });
}
