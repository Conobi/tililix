//! Allocation bounds of scrolled views: a bounded cache, an idle sealed view that allocates
//! nothing, a tail counter held to its cap, and a release that gives the memory back. One
//! profiler per process, so every phase lives in `main`.

mod view_support;

use tililix_engine::readers::frame::ViewRequest;
use tililix_engine::readers::view::{TailCount, TAIL_LINES_MAX, TAIL_STEP_LINES};
use view_support::*;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

/// Blocks allocated by one `begin` + `complete` of the view (the frame is taken out of the rig
/// first: `Frame::default` allocates two `Arc`s, which are not the capture's).
fn recapture(v: &mut VRig, a: tililix_engine::storage::Anchor, window: u16) -> u64 {
    let mut frame = std::mem::take(&mut v.frame);
    let start = dhat::HeapStats::get();
    let pending = frame
        .begin(v.inputs(), ViewRequest::at(a, window))
        .expect("begin");
    let _ = pending.complete();
    let end = dhat::HeapStats::get();
    v.frame = frame;
    end.total_blocks - start.total_blocks
}

/// Bytes the viewport cache may hold (the default cache size) plus slack for rows and locals.
const CACHE_AND_SLACK: usize = (4 << 20) + (1 << 20);

fn a_scrolled_capture_stays_inside_its_bounds() {
    let mut v = VRig::new(24, 200);
    v.lines(4_000, "row ");
    v.settle();
    let a = v.anchor_on_line(1_000);
    v.capture_at(a, 60);
    v.capture_at(a, 60); // the second capture takes the skip path: shells and scratch are final
    for _ in 0..50 {
        assert_eq!(
            recapture(&mut v, a, 60),
            0,
            "an idle sealed-only recapture allocated"
        );
    }
    assert!(
        v.frame.memory_bytes() <= CACHE_AND_SLACK,
        "{} bytes held by a 60 x 200 view",
        v.frame.memory_bytes()
    );
}

fn the_tail_counter_never_holds_more_than_its_cap() {
    let mut v = VRig::new(4, 20);
    let mut t = TailCount::default();
    for i in 0..(TAIL_LINES_MAX / TAIL_STEP_LINES + 2) {
        v.lines(TAIL_STEP_LINES, "r");
        let _ = i;
        t.advance(v.h.s.frozen(), 20, TAIL_STEP_LINES);
    }
    assert!(
        t.capacity_bytes() <= (1 << 20) + (64 << 10),
        "{} bytes",
        t.capacity_bytes()
    );
}

fn release_returns_what_the_view_held() {
    let mut v = VRig::new(24, 80);
    v.lines(2_000, "row ");
    v.settle();
    let a = v.anchor_on_line(10);
    let base = dhat::HeapStats::get().curr_bytes;
    v.capture_at(a, 40);
    let held = dhat::HeapStats::get().curr_bytes;
    assert!(held > base);
    v.frame.release();
    let after = dhat::HeapStats::get().curr_bytes;
    assert!(
        after.saturating_sub(base) < 64 << 10,
        "release kept {} bytes",
        after.saturating_sub(base)
    );
}

/// Runs the phases on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    let _profiler = dhat::Profiler::builder().testing().build();
    a_scrolled_capture_stays_inside_its_bounds();
    the_tail_counter_never_holds_more_than_its_cap();
    release_returns_what_the_view_held();
}
