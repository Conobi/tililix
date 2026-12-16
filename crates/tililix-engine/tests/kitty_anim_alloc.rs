//! `dhat`: a visible animation tick allocates nothing, and neither does a `resolve` that finds
//! nothing changed.

#![cfg(not(shuttle))]

mod anim_support;
mod display_support;
mod store_support;

use anim_support::{limits, solid};
use display_support::{DEnv, TestView};
use tililix_engine::graphics::placement::ImageId;
use tililix_engine::graphics::resolve::KittyFrame;
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::Arc;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

const CELL: (u32, u32) = (10, 20);

fn visible_ticks_and_idle_resolves_allocate_nothing() {
    let mut e = DEnv::with_limits(
        FakeScreen::new(24, 80, CELL),
        limits()
            .with_images(128)
            .with_placements(128)
            .with_pool_bytes(1 << 20)
            .with_screen_bytes(1 << 19)
            .with_work_burst(1 << 22)
            .with_work_cap(1 << 22),
    );
    for id in 1..=100u32 {
        e.apc(&format!(
            "a=t,f=32,s=1,v=1,i={id},q=2;{}",
            solid(1, 1, [1, 1, 1, 255])
        ));
        e.apc(&format!(
            "a=f,f=32,s=1,v=1,i={id},X=1,z=40,q=2;{}",
            solid(1, 1, [2, 2, 2, 255])
        ));
        e.scr.set_cursor((id % 24) as u16, (id / 24 * 3) as u16);
        e.apc(&format!("a=p,i={id},p=1,C=1,q=2"));
        e.apc(&format!("a=a,i={id},r=1,z=40,s=3,q=2"));
    }
    let ids: Vec<ImageId> = (1..=100).filter_map(ImageId::new).collect();
    e.state.note_visible(&ids, 0);
    e.state.tick(0); // anchors every clock
    let _profiler = dhat::Profiler::builder().testing().build();

    let before = dhat::HeapStats::get().total_blocks;
    for i in 1..=200u64 {
        assert!(e.state.tick(i * 40).advanced);
    }
    let after = dhat::HeapStats::get().total_blocks;
    assert_eq!(after, before, "a visible tick must not allocate");

    // Nobody holds the shown `ImageData` yet; the first `resolve` does (and may allocate).
    let mut out = Arc::new(KittyFrame::empty(ScreenKey::Primary));
    e.state.set_now_ms(10_000);
    {
        let mut view = TestView::new(&mut e.scr, 24, 80, CELL);
        assert_eq!(e.state.resolve(&mut view, &mut out), Ok(true));
    }
    let before = dhat::HeapStats::get().total_blocks;
    for _ in 0..100 {
        let mut view = TestView::new(&mut e.scr, 24, 80, CELL);
        assert_eq!(e.state.resolve(&mut view, &mut out), Ok(false));
    }
    let after = dhat::HeapStats::get().total_blocks;
    assert_eq!(
        after, before,
        "a resolve that finds nothing changed must not allocate"
    );
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    visible_ticks_and_idle_resolves_allocate_nothing();
}
