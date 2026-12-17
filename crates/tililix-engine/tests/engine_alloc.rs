//! Memory contract: after warm-up the front end allocates nothing for text, cursor moves, SGR,
//! mode changes and C0 controls, hostile bytes included.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, HostConfig, HostInfo};
use tililix_engine::parser::ValidatedLimits;
use tililix_engine::storage::{HistoryMode, Size};

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn feeding_allocates_nothing_after_warm_up() {
    let unit: &[u8] = b"hello \xC3\xA9\xE2\x82\xAC world\r\n\x1b[1;38;2;1;2;3mx\x1b[0m\x1b[12;40H\x1b[2J\x1b[?2026h\x1b[?2026l\x1b[?25l\x1b[?25h\x07\x08\t\x1b7\x1b8\x1b[99999;1;2;3;4;5;6;7;8;9;10;11;12;13;14;15;16;17;18;19;20;21;22;23;24;25;26;27;28;29;30;31;32;33m\x1b[?\x1b[;;;H\xFF\x1b[";
    let stream = unit.repeat(500);
    // History off: with it on, a scroll freezes rows and allocates (the storage gates measure that).
    let host = HostConfig {
        history: HistoryMode::Off,
        ..HostConfig::product_seeded(Size { rows: 24, cols: 80 }, SEED)
    };
    let mut e = Engine::new(HostInfo::new(host).expect("host"), ValidatedLimits::DEFAULT);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let _profiler = dhat::Profiler::builder().testing().build();
    e.feed(&stream, &mut fx); // warm-up: the effect list and the queue reach their sizes
    fx.clear();
    let before = dhat::HeapStats::get();
    for _ in 0..8 {
        e.feed(&stream, &mut fx);
        fx.clear();
    }
    let after = dhat::HeapStats::get();
    assert_eq!(after.total_blocks, before.total_blocks, "feeding allocated");
    assert_eq!(
        after.curr_bytes, before.curr_bytes,
        "feeding grew the live heap"
    );
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    feeding_allocates_nothing_after_warm_up();
}
