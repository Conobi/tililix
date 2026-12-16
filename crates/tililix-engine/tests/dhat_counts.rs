//! `dhat`'s testing mode counts allocations, the base of the engine's allocation assertions.

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn dhat_counts_a_kept_allocation() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let before = dhat::HeapStats::get().total_blocks;
    let kept = std::hint::black_box(vec![0_u8; 1024]);
    let after = dhat::HeapStats::get().total_blocks;
    assert!(after > before, "{after} blocks after, {before} before");
    drop(kept);
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    dhat_counts_a_kept_allocation();
}
