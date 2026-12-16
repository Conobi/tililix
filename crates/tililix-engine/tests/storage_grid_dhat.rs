//! A steady scroll flood allocates nothing and holds memory flat.

use tililix_engine::storage::{
    CellAttrs, Fill, Region, Screen, ScreenKey, Size, StyleId, TableBudgets, Tables,
};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn a_scroll_flood_allocates_nothing_in_steady_state_and_holds_memory_flat() {
    // One profiler per process: both phases live in one test.
    let _profiler = dhat::Profiler::builder().testing().build();
    {
        let t = Tables::new(TableBudgets::default(), 1);
        let mut s = Screen::new(ScreenKey::Primary, Size { rows: 24, cols: 80 }).unwrap();
        s.set_history(false);
        let full = Region::full(s.size());
        for _ in 0..4_000 {
            let _ = s.scroll_up(&t, full, 1, Fill::BLANK);
        }
        let warm = dhat::HeapStats::get();
        for _ in 0..10_000 {
            let _ = s.scroll_up(&t, full, 1, Fill::BLANK);
        }
        let after = dhat::HeapStats::get();
        assert_eq!(after.total_blocks, warm.total_blocks, "a scroll allocated");
        assert_eq!(after.curr_bytes, warm.curr_bytes);
        assert!(s.pending_bytes() <= 1 << 20);
        assert!(
            after.max_bytes < 3 << 20,
            "peak {} bytes for a 24x80 screen with a 1 MiB ring",
            after.max_bytes
        );
    }
    let t = Tables::new(TableBudgets::default(), 1);
    let mut s = Screen::new(
        ScreenKey::Primary,
        Size {
            rows: 50,
            cols: 400,
        },
    )
    .unwrap();
    s.set_history(false);
    let full = Region::full(s.size());
    for _ in 0..3_000 {
        let _ = s.scroll_up(&t, full, 7, Fill::BLANK);
    }
    let first = dhat::HeapStats::get().max_bytes;
    for _ in 0..30_000 {
        let _ = s.scroll_up(&t, full, 7, Fill::BLANK);
        let _ = s
            .grid_mut()
            .put_ascii(10, 0, b"flood", StyleId::DEFAULT, CellAttrs::NONE);
    }
    let last = dhat::HeapStats::get().max_bytes;
    assert!(last <= first + 4096, "peak grew from {first} to {last}");
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    a_scroll_flood_allocates_nothing_in_steady_state_and_holds_memory_flat();
}
