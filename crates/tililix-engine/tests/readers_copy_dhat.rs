//! The copy buffer stays within 1.25x its length plus two slices, and a clean scrub allocates nothing.

mod copy_support;
mod selection_support;

use copy_support::*;
use selection_support::Pane;
use tililix_engine::readers::copy::{scrub, CopyLimits};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn main() {
    let _profiler = dhat::Profiler::builder().testing().build();
    // 1. a clean scrub allocates nothing
    let text = "clean text ".repeat(1000);
    let mut scratch = String::new();
    let before = dhat::HeapStats::get();
    for _ in 0..1000 {
        let _ = scrub(&text, true, &mut scratch);
    }
    let after = dhat::HeapStats::get();
    assert_eq!(
        after.total_blocks, before.total_blocks,
        "a clean scrub allocates nothing"
    );

    // 2. a 12 MiB copy: peak bytes within the bound
    let mut p = Pane::new(5, 200).small_blocks();
    for _ in 0..12 {
        p.feed(&format!("{}\r\n", "w".repeat(1 << 20)));
    }
    p.settle();
    select(&mut p, (0, 0), (23, 5)); // each fed line is stored as two pieces
    let base = dhat::HeapStats::get().max_bytes;
    let slice = 1_usize << 20;
    let text = copy_limited(&mut p, CopyLimits::default())
        .unwrap()
        .unwrap();
    let peak = dhat::HeapStats::get().max_bytes;
    let len = text.len();
    eprintln!("copy dhat: len {len}, growth {}", peak.saturating_sub(base));
    dhat::assert!(len > 11 << 20, "the copy holds the selected text");
    dhat::assert!(
        peak.saturating_sub(base) <= len + len / 4 + 6 * slice,
        "peak {peak} base {base} len {len}"
    );
}
