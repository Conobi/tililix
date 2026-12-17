//! Peak heap of the freeze stage: its real capacity stays near its byte budget.

mod history_support;
use history_support::Rig;
use tililix_engine::storage::{FreezeLimits, HistoryBudget};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

const BUDGET: usize = 4 << 20;
const ROWS: usize = 200_000;
const LINE: &str =
    "some terminal output that is about eighty bytes long, give or take, fine ok yes";

/// Peak heap bytes of printing `ROWS` plain rows with a stage budget of `staged` bytes.
fn peak(staged: usize) -> usize {
    let mut rig = Rig::new(24, 80);
    let limits = FreezeLimits {
        max_staged_bytes: staged,
        compress_at_seal: true,
        ..*rig.s.frozen().limits()
    };
    rig.s.frozen_mut().set_limits(limits);
    let keep_all = HistoryBudget::new(None, 1 << 30, 1 << 20).expect("budget");
    rig.s.set_history_budget(keep_all);
    let _p = dhat::Profiler::builder().testing().build();
    for _ in 0..ROWS {
        rig.line(LINE);
    }
    dhat::HeapStats::get().max_bytes
}

/// The history holds the same blocks either way (text this repetitive compresses to almost nothing), so
/// the difference is the stage. Catches: a stage whose dead encoded prefix and `Vec` doubling make its
/// real capacity 2.0 to 2.7 times its budget (it is about 1.3 times with the prefix compacted at a
/// quarter of the budget and the growth capped).
fn the_stage_peak_stays_within_one_and_a_half_times_its_budget() {
    let without = peak(0);
    let with = peak(BUDGET);
    let extra = with.saturating_sub(without);
    println!("stage extra {extra} bytes for a budget of {BUDGET} (without {without})");
    assert!(
        extra <= BUDGET + BUDGET / 2,
        "the stage added {extra} bytes over a budget of {BUDGET}"
    );
}

/// Runs on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    the_stage_peak_stays_within_one_and_a_half_times_its_budget();
}
