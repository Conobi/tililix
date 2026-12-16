//! Freezing allocates a small, bounded amount per row, and memory follows the stored bytes.
//! One profiler per process: every phase lives in one test.

use tililix_engine::storage::{
    CellAttrs, Fill, Region, Screen, ScreenKey, Size, StyleId, TableBudgets, Tables,
};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

/// One window is 256 rows: about 20 KB of stored text, far below the seal threshold (the
/// default seal is 2,048 lines or 64 KiB of payload, whichever comes first), so most windows
/// contain no seal.
/// Blocks one window that holds a seal may allocate (the block, its payload, the compress
/// scratch, the regrown writer buffers, the `starts` entry). Measured maximum 69 in a debug
/// build, plus a margin of 8.
const SEAL_WINDOW_BLOCKS: u64 = 77;
const ROWS_PER_WINDOW: u64 = 256;
const WINDOWS: usize = 40;

fn flood(s: &mut Screen, t: &Tables, rows: u64, line: &[u8]) {
    let full = Region::full(s.size());
    for _ in 0..rows {
        let _ = s
            .grid_mut()
            .put_ascii(0, 0, line, StyleId::DEFAULT, CellAttrs::NONE);
        let _ = s.scroll_up(t, full, 1, Fill::BLANK);
    }
}

/// Axes varied: 40 consecutive windows of 256 one-row lines, after a warm-up of 3 seals' worth
/// of rows. Axes fixed: 80 default-style ASCII cells per row (the SIMPLE path; the slow path
/// allocates the same way per line, only slower), default limits, a 24-row grid. A window that
/// contains a seal (a block, a compress scratch, a regrown writer) allocates more than one that
/// does not; at 256 rows a window is shorter than a seal interval, so at least one window of
/// the 40 holds no seal and the minimum is the steady cost between seals. The seal cost is
/// bounded separately by the largest window, against a constant set from the measured value.
/// Allocation counts are deterministic; there is no timing in this test.
/// Catches: a per-row allocation (a `String` or `Vec` built per cell or per row).
fn freezing_allocates_per_line_and_per_seal_never_per_cell() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let mut s = Screen::new(ScreenKey::Primary, Size { rows: 24, cols: 80 }).unwrap();
    let t = Tables::new(TableBudgets::default(), 2);
    let line = [b'x'; 80];
    flood(&mut s, &t, 3 * 2_048, &line);
    let mut deltas = Vec::new();
    for _ in 0..WINDOWS {
        let before = dhat::HeapStats::get().total_blocks;
        flood(&mut s, &t, ROWS_PER_WINDOW, &line);
        deltas.push(dhat::HeapStats::get().total_blocks - before);
    }
    let (min, max) = (*deltas.iter().min().unwrap(), *deltas.iter().max().unwrap());
    assert!(
        min <= ROWS_PER_WINDOW / 16,
        "at most one allocation per 16 rows between seals, got {min} in {ROWS_PER_WINDOW} rows ({deltas:?})"
    );
    assert!(
        max <= SEAL_WINDOW_BLOCKS,
        "a window holding a seal allocated {max} blocks, more than the measured bound ({deltas:?})"
    );

    // The slow path: every cell goes through `append_cell`, which must not allocate either.
    let mut slow = Vec::new();
    for _ in 0..WINDOWS {
        let before = dhat::HeapStats::get().total_blocks;
        for _ in 0..ROWS_PER_WINDOW {
            for c in 0..40_u16 {
                let _ = s
                    .grid_mut()
                    .put(0, c, 'y', 1, StyleId::DEFAULT, CellAttrs::NONE);
            }
            let _ = s.scroll_up(&t, Region::full(s.size()), 1, Fill::BLANK);
        }
        slow.push(dhat::HeapStats::get().total_blocks - before);
    }
    let slow_min = *slow.iter().min().unwrap();
    assert!(
        slow_min <= ROWS_PER_WINDOW / 16,
        "slow-path rows allocate per line, never per cell, got {slow_min} ({slow:?})"
    );

    // Memory follows the stored bytes: 200,000 more rows add about what the store reports.
    let usage_of = |s: &Screen| s.frozen().stored_bytes() + s.frozen().open_tail_bytes();
    let (heap0, store0) = (dhat::HeapStats::get().curr_bytes as u64, usage_of(&s));
    flood(&mut s, &t, 200_000, &line);
    let (heap1, store1) = (dhat::HeapStats::get().curr_bytes as u64, usage_of(&s));
    let grown_heap = heap1.saturating_sub(heap0);
    let grown_store = store1.saturating_sub(store0);
    assert!(
        grown_heap <= grown_store + (1 << 20),
        "heap grew {grown_heap} bytes while the store grew {grown_store}"
    );
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    freezing_allocates_per_line_and_per_seal_never_per_cell();
}
