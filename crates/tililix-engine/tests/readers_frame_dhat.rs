//! Steady-state captures allocate nothing and the frame's memory stays flat. One profiler per
//! process, so every phase lives in one test. Only the capture itself is measured (the engine's
//! own writes and scrolls are not measured here); each phase takes the minimum over several windows
//! so an allocation by the test harness or another thread in one window cannot fail it, and no
//! assertion reads a clock.

mod frame_support;

use frame_support::*;
use tililix_engine::readers::frame::{Frame, ViewRequest};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

/// Blocks and bytes allocated inside `captures` captures, each preceded by `before`.
fn window(
    rig: &mut Rig,
    frame: &mut Frame,
    captures: usize,
    before: &mut dyn FnMut(&mut Rig),
) -> (u64, i64) {
    let (mut blocks, mut bytes) = (0_u64, 0_i64);
    for _ in 0..captures {
        before(rig);
        let request = ViewRequest::follow(rig.size.rows);
        let start = dhat::HeapStats::get();
        let pending = frame.begin(rig.inputs(), request).unwrap();
        let _ = pending.complete();
        let end = dhat::HeapStats::get();
        blocks += end.total_blocks - start.total_blocks;
        bytes += i64::try_from(end.curr_bytes).unwrap() - i64::try_from(start.curr_bytes).unwrap();
    }
    (blocks, bytes)
}

/// The least-allocating of `windows` windows.
fn best(
    rig: &mut Rig,
    frame: &mut Frame,
    windows: usize,
    before: &mut dyn FnMut(&mut Rig),
) -> (u64, i64) {
    (0..windows)
        .map(|_| window(rig, frame, 200, before))
        .min()
        .unwrap()
}

fn a_capture_allocates_nothing_in_steady_state() {
    let _profiler = dhat::Profiler::builder().testing().build();
    for (rows, cols) in [(24, 80), (80, 300)] {
        let mut rig = Rig::new(rows, cols);
        // History off: rows that scroll off are recycled, never frozen. Once the freeze codec has
        // merged, freezing may intern styles and bump the tables' version, which legitimately makes
        // the next capture retake its snapshot (one allocation); this test measures the capture's
        // own allocations, and the frame never reads frozen rows.
        rig.apply(&Op::History(false));
        for r in 0..rows {
            rig.write(r, 0, "text");
        }
        let mut frame = Frame::new();
        let mut line = 0_u16;
        // Warm up: every shell reaches its final capacity and the scratch vectors their size.
        for _ in 0..4 * usize::from(rows) {
            rig.write(line % rows, 0, "warm");
            line = line.wrapping_add(1);
            rig.scroll_up(1);
            rig.capture(&mut frame);
        }
        let (blocks, bytes) = best(&mut rig, &mut frame, 5, &mut |_| {});
        assert_eq!(
            (blocks, bytes),
            (0, 0),
            "{rows}x{cols}: an idle capture allocated"
        );
        let (blocks, bytes) = best(&mut rig, &mut frame, 5, &mut |rig| {
            rig.scroll_up(1);
            rig.write(rows - 1, 0, "new line");
        });
        assert_eq!(blocks, 0, "{rows}x{cols}: a scrolling capture allocated");
        assert_eq!(bytes, 0, "{rows}x{cols}: a scrolling capture grew memory");
        let before = frame.memory_bytes();
        for _ in 0..2_000 {
            rig.scroll_up(1);
            rig.write(rows - 1, 0, "more text");
            rig.capture(&mut frame);
        }
        assert_eq!(
            frame.memory_bytes(),
            before,
            "{rows}x{cols}: the frame's memory is not flat"
        );
    }
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    a_capture_allocates_nothing_in_steady_state();
}
