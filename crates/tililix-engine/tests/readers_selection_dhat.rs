//! A held selection costs nothing in steady state, and press and release leak nothing. One
//! profiler per process, so every phase lives in `main`; each phase takes the minimum over
//! several windows so another thread's allocation in one window cannot fail it.

mod selection_support;
use selection_support::*;
use tililix_engine::readers::selection::Granularity::{Char, Word};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn window(f: &mut dyn FnMut()) -> (u64, i64) {
    let start = dhat::HeapStats::get();
    for _ in 0..1_000 {
        f();
    }
    let end = dhat::HeapStats::get();
    (
        end.total_blocks - start.total_blocks,
        i64::try_from(end.curr_bytes).unwrap() - i64::try_from(start.curr_bytes).unwrap(),
    )
}

fn best(f: &mut dyn FnMut()) -> (u64, i64) {
    (0..5).map(|_| window(f)).min().unwrap()
}

fn main() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let mut p = Pane::new(80, 300);
    p.lines(200, "some text on every row ");
    p.press(p.hit(40, 10), Word).unwrap();
    let hit = p.hit(40, 12);
    // warm: every buffer reaches its final capacity
    for _ in 0..10 {
        let _ = p.sync();
        let _ = p.extend(hit, Word);
    }
    // 1. a sync that finds nothing new allocates nothing
    let (blocks, bytes) = best(&mut || {
        std::hint::black_box(p.sync());
    });
    assert_eq!((blocks, bytes), (0, 0), "sync");
    // 2. a drag step inside the same word (unit cache hit, equal range) allocates nothing
    let (blocks, bytes) = best(&mut || {
        let _ = std::hint::black_box(p.extend(hit, Word));
    });
    assert_eq!((blocks, bytes), (0, 0), "same-word step");
    // 3. a char drag step that moves one end allocates nothing (retarget reuses the slot)
    p.press(p.hit(10, 3), Char).unwrap();
    let (a, b) = (p.hit(10, 20), p.hit(10, 21));
    let mut flip = false;
    let (blocks, bytes) = best(&mut || {
        flip = !flip;
        let _ = p.extend(if flip { a } else { b }, Char);
    });
    assert_eq!((blocks, bytes), (0, 0), "char step");
    // 4. press and release leak nothing
    let (_, bytes) = best(&mut || {
        let h = p.hit(5, 5);
        p.press(h, Word).unwrap();
        p.release();
    });
    assert!(bytes <= 0, "press and release leak {bytes} bytes");
    assert_eq!(p.anchors(), 0);
    // 5. one word press on an 80x300 pane allocates a bounded amount (its line read and window)
    let before = dhat::HeapStats::get().total_bytes;
    p.press(p.hit(40, 10), Word).unwrap();
    let spent = dhat::HeapStats::get().total_bytes - before;
    eprintln!("word press allocated {spent} bytes");
    assert!(spent < 128 * 1024, "word press allocated {spent} bytes");
    p.release();
}
