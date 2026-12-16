//! Peak and total allocation of the history and resize paths.
//!
//! dhat's heap statistics are process-global, so one test drives every case in turn.

mod history_support;
use history_support::Rig;
use tililix_engine::storage::{HistoryBudget, HistoryMode};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn big_rig() -> Rig {
    let mut r = Rig::new(24, 80).small_blocks(256);
    r.lines(20_000, "some terminal output that is about forty chars ");
    r.s.settle(&r.t);
    r
}

/// Catches: a resize that allocates per stored line (a reflow of history) instead of per grid row.
fn resizing_allocates_in_proportion_to_the_grid_not_the_history() {
    let mut r = big_rig();
    let _p = dhat::Profiler::builder().testing().build();
    let before = dhat::HeapStats::get();
    r.resize(50, 120, true, false);
    r.resize(24, 40, true, false);
    let after = dhat::HeapStats::get();
    let blocks = after.total_blocks - before.total_blocks;
    assert!(
        blocks < 20_000,
        "{blocks} allocations for two resizes of a 24-row grid"
    );
    assert!(after.max_bytes < 64 << 20, "peak {}", after.max_bytes);
}

/// Catches: a pull that decodes more blocks than the rows asked for.
fn a_pull_touches_only_the_blocks_it_needs() {
    let mut r = big_rig();
    let _p = dhat::Profiler::builder().testing().build();
    let before = dhat::HeapStats::get();
    r.resize(60, 80, true, true);
    let used = dhat::HeapStats::get().total_bytes - before.total_bytes;
    assert!(used < 8 << 20, "{used} bytes to thaw about 36 rows");
}

/// The harness itself allocates per line (`format!`, a chunk list), so the history path is measured
/// against the same run with history off.
fn allocations_for(mode_on: bool, n: usize) -> u64 {
    let mut r = Rig::new(4, 40).small_blocks(256);
    if mode_on {
        r.s.set_history_budget(HistoryBudget::new(Some(2_000), 1 << 30, 1 << 20).unwrap());
    } else {
        r.s.set_history_mode(HistoryMode::Off);
    }
    r.lines(n, "warm");
    let _p = dhat::Profiler::builder().testing().build();
    let before = dhat::HeapStats::get();
    r.lines(n, "warm");
    dhat::HeapStats::get().total_blocks - before.total_blocks
}

fn a_prune_per_freeze_allocates_nothing_per_line_in_steady_state() {
    let on = allocations_for(true, 10_000);
    let off = allocations_for(false, 10_000);
    let extra = on.saturating_sub(off);
    assert!(
        extra < 10_000,
        "{extra} allocations beyond the history-off run for 10k lines: the prune path allocates per line"
    );
}

fn history_and_resize_allocation_bounds() {
    resizing_allocates_in_proportion_to_the_grid_not_the_history();
    a_pull_touches_only_the_blocks_it_needs();
    a_prune_per_freeze_allocates_nothing_per_line_in_steady_state();
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    history_and_resize_allocation_bounds();
}
