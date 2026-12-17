//! A checksum read allocates nothing: its cost is the rectangle, never the request.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{ChecksumFlags, Engine, EngineConfig, Rect};
use tililix_engine::storage::Size;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn rect_checksum_cost_is_the_rect_not_the_request() {
    let mut e = Engine::with_config(EngineConfig::new(
        Size { rows: 24, cols: 80 },
        std::num::NonZeroU64::MIN,
    ))
    .expect("grid");
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    e.feed(
        "plain \x1b[1;31mbold\x1b[0m e\u{301} \u{4E2D}\u{6587}\r\nsecond\r\n".as_bytes(),
        &mut fx,
    );
    let full = Rect {
        top: 0,
        left: 0,
        bottom: 23,
        right: 79,
    };
    let _profiler = dhat::Profiler::builder().testing().build();
    let before = dhat::HeapStats::get().total_blocks;
    for bits in 0..32 {
        for _ in 0..8 {
            let _ = e.rect_checksum(full, ChecksumFlags::from_bits(bits));
        }
    }
    let n = dhat::HeapStats::get().total_blocks - before;
    println!("rect_checksum over the grid: {n} blocks");
    assert_eq!(n, 0, "a checksum read allocated {n} blocks");
}

fn main() {
    rect_checksum_cost_is_the_rect_not_the_request();
}
