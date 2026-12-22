//! The search readers' heap stays within their limits (peaks are process-wide, so the checks
//! run smallest first).

mod copy_support;
mod search_support;
mod selection_support;

use copy_support::{cache, copy_limited, select};
use search_support::ERig;
use selection_support::Pane;
use tililix_engine::readers::copy::{CopyLimits, COPY_MAX_BYTES, COPY_SLICE_BYTES};
use tililix_engine::readers::search::{FeedLimits, LineMarks, ResolveLimits, ResolveStep};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn main() {
    let _profiler = dhat::Profiler::builder().testing().build();
    finish_with_peak_heap_is_bounded_by_the_copy_cap();
    marks_peak_heap_is_bounded_with_a_million_offsets_on_one_line();
    feed_peak_heap_is_bounded_by_the_limits_over_a_long_history();
}

fn marks_peak_heap_is_bounded_with_a_million_offsets_on_one_line() {
    let mut v = ERig::numbered_lines(24, 80, 200);
    v.scroll_to_line(100);
    let line = v.line_id(105);
    let matches: Vec<(u32, u32)> = (0..1_000_000_u32).map(|k| (k % 8, k % 8 + 1)).collect();
    let marks = vec![LineMarks { line, matches }];
    let mut c = cache();
    let mut r = v.resolver(marks, None, ResolveLimits::DEFAULT);
    let before = dhat::HeapStats::get();
    loop {
        let hs = v.engine.history_snapshot();
        match r.step(&v.frame, &hs, &mut c) {
            ResolveStep::More => {}
            ResolveStep::Done(_) => break,
            ResolveStep::Stale => panic!("stale"),
        }
    }
    let after = dhat::HeapStats::get();
    let growth = after.max_bytes.saturating_sub(before.curr_bytes);
    dhat::assert!(
        growth < (1 << 20),
        "resolver-owned peak {growth} over 1 MiB"
    );
}

/// Heap the feed holds above its starting point while walking `lines` lines of history.
fn feed_growth(lines: usize) -> usize {
    let mut v = ERig::numbered_lines(24, 80, lines);
    let limits = FeedLimits {
        step_lines: 512,
        step_bytes: 256 << 10,
        line_cap: 1 << 20,
    };
    // sampled at each delivered line, while the step's text and the line buffer are alive
    let (before, peak) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    search_support::run_feed_to_the_end(
        &mut v,
        limits,
        &mut || before.set(dhat::HeapStats::get().curr_bytes),
        &mut || peak.set(peak.get().max(dhat::HeapStats::get().curr_bytes)),
    );
    peak.get().saturating_sub(before.get())
}

fn feed_peak_heap_is_bounded_by_the_limits_over_a_long_history() {
    // the cache fills to its budget over the first ~200k lines; past that growth must stop
    let small = feed_growth(200_000);
    let big = feed_growth(400_000);
    // the block cache (4 MiB budget, decoded entries cost more than their text) and one step
    let bound = 3 * usize::try_from(tililix_engine::storage::DEFAULT_CACHE_BYTES).unwrap_or(0);
    dhat::assert!(big < bound, "feed growth {big} over its bound {bound}");
    dhat::assert!(
        big <= small + (2 << 20),
        "feed growth must not follow the history: {small} for 200k lines, {big} for 400k"
    );
}

fn finish_with_peak_heap_is_bounded_by_the_copy_cap() {
    let mut p = Pane::new(24, 80).small_blocks();
    p.lines(40_000, "row ");
    p.settle();
    select(&mut p, (0, 0), (39_990, 3));
    let before = dhat::HeapStats::get();
    let text = copy_limited(&mut p, CopyLimits::default())
        .expect("copy")
        .expect("text");
    let after = dhat::HeapStats::get();
    let growth = after.max_bytes.saturating_sub(before.curr_bytes);
    dhat::assert!(growth <= COPY_MAX_BYTES, "growth {growth} over the cap");
    dhat::assert!(
        growth <= text.len() + text.len() / 4 + 3 * COPY_SLICE_BYTES,
        "growth {growth} for {} bytes of text",
        text.len()
    );
}
