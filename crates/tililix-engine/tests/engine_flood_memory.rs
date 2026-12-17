//! The live heap stays bounded by the caps whatever the flood and however rarely the host drains.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::clipboard::{ClipboardPolicy, ReadPolicy};
use tililix_engine::effects::{DrainBudget, Effects, REPLY_QUEUE_CAP};
use tililix_engine::engine::{Engine, EngineConfig};
use tililix_engine::storage::Size;

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn effects_memory_constant_under_flood() {
    let mut cfg = EngineConfig::new(Size { rows: 24, cols: 80 }, SEED);
    cfg.clipboard = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Ask,
    };
    let mut e = Engine::with_config(cfg).expect("engine");
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let _profiler = dhat::Profiler::builder().testing().build();
    let flood = [
        &b"\x1b[c"[..],
        b"\x1b]52;c;?\x07",
        b"\x1b]2;a longish window title\x07",
        b"\x1b]9;a notification body\x07",
        b"\x1b[?2026h",
        b"\x07",
    ]
    .concat();
    for _ in 0..2000 {
        e.feed(&flood.repeat(100), &mut fx); // never drained
    }
    let heap = dhat::HeapStats::get();
    // Queue (256 KiB) + 16 notifications + one title + the 8 requests + the test's own buffers.
    let limit = REPLY_QUEUE_CAP * 2 + 16 * 8192 + (1 << 20);
    assert!(
        heap.curr_bytes < limit,
        "live heap {} over {limit}",
        heap.curr_bytes
    );
}

/// A read request and a RIS that cancels it free the request slot over and over, so the table does not bound the
/// effects of an undrained feed; the reply queue does, because every cycle reserves a `Pending` entry in it.
fn read_then_reset_cycles_are_bounded_by_the_reply_queue() {
    let mut cfg = EngineConfig::new(Size { rows: 24, cols: 80 }, SEED);
    cfg.clipboard = ClipboardPolicy {
        write: true,
        read: ReadPolicy::Ask,
    };
    let mut e = Engine::with_config(cfg).expect("engine");
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let _profiler = dhat::Profiler::builder().testing().build();
    let cycle = b"\x1b]52;c;?\x07\x1bc";
    e.feed(&cycle.repeat(100_000), &mut fx); // 1.1 MB in one feed, never drained
    let effects = fx.iter().count();
    // About 13,000 effects (a request and its cancellation per cycle) at the 256 KiB reply cap.
    assert!(
        (1_000..=REPLY_QUEUE_CAP / 16).contains(&effects),
        "{effects} effects from one undrained feed"
    );
    let heap = dhat::HeapStats::get();
    let limit = REPLY_QUEUE_CAP * 2 + (4 << 20);
    assert!(
        heap.curr_bytes < limit,
        "live heap {} over {limit}",
        heap.curr_bytes
    );
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    effects_memory_constant_under_flood();
    read_then_reset_cycles_are_bounded_by_the_reply_queue();
}
