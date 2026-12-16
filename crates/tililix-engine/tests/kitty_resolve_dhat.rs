//! An unchanged Kitty frame allocates nothing. One profiler per process, so one test; the
//! least-allocating of several windows is asserted, and no assertion reads a clock.

mod display_support;

use display_support::{DEnv, TestView};
use tililix_engine::graphics::resolve::KittyFrame;
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::Arc;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn an_unchanged_kitty_frame_allocates_nothing() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let mut e = DEnv::new(FakeScreen::new(24, 80, (10, 20)));
    e.px(1, 100, 50);
    for p in 1..=100 {
        e.scr.set_cursor(0, 0);
        e.p(&format!("i=1,p={p},C=1,q=2"));
    }
    let mut out = Arc::new(KittyFrame::empty(ScreenKey::Primary));
    let mut view = TestView::new(&mut e.scr, 24, 80, (10, 20));
    assert_eq!(e.state.resolve(&mut view, &mut out), Ok(true));
    let best = (0..5)
        .map(|_| {
            let start = dhat::HeapStats::get();
            for _ in 0..200 {
                assert_eq!(e.state.resolve(&mut view, &mut out), Ok(false));
            }
            dhat::HeapStats::get().total_blocks - start.total_blocks
        })
        .min()
        .unwrap();
    assert_eq!(best, 0, "blocks allocated by 200 unchanged resolves");
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    an_unchanged_kitty_frame_allocates_nothing();
}
