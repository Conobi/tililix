//! `dhat`'s testing mode counts allocations, the base of the engine's allocation assertions.

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[test]
fn dhat_counts_a_kept_allocation() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let before = dhat::HeapStats::get().total_blocks;
    let kept = std::hint::black_box(vec![0_u8; 1024]);
    let after = dhat::HeapStats::get().total_blocks;
    assert!(after > before, "{after} blocks after, {before} before");
    drop(kept);
}
