//! `resolve` tells the animation clock which images it lists, and shows the frame a catch-up picked.
mod anim_support;
mod display_support;
mod store_support;

use anim_support::{limits, solid};
use display_support::{DEnv, TestView};
use tililix_engine::graphics::resolve::{KittyFrame, NotReady};
use tililix_engine::graphics::store::port::ScreenPort;
use tililix_engine::graphics::store::rig::FakeScreen;
use tililix_engine::storage::ScreenKey;
use tililix_engine::sync::Arc;

const CELL: (u32, u32) = (10, 20);
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// Image 1, placed at row 10: a red root shown 30 ms, then a blue frame shown 40 ms, running.
fn animated() -> DEnv<FakeScreen> {
    let mut e = DEnv::with_limits(FakeScreen::new(24, 80, CELL), limits());
    e.apc(&format!("a=t,f=32,s=1,v=1,i=1,q=2;{}", solid(1, 1, RED)));
    e.apc(&format!(
        "a=f,f=32,s=1,v=1,i=1,X=1,z=40,q=2;{}",
        solid(1, 1, BLUE)
    ));
    e.scr.set_cursor(10, 0);
    e.apc("a=p,i=1,p=1,C=1,q=2");
    e.apc("a=a,i=1,r=1,z=30,s=3,q=2");
    e
}

fn list() -> Arc<KittyFrame> {
    Arc::new(KittyFrame::empty(ScreenKey::Primary))
}

/// `resolve` over a `rows` x 80 window at clock `now`. Row 10 is outside a 5-row window.
fn resolve_at(
    e: &mut DEnv<FakeScreen>,
    out: &mut Arc<KittyFrame>,
    rows: u16,
    now: u64,
) -> Result<bool, NotReady> {
    e.state.set_now_ms(now);
    let mut view = TestView::new(&mut e.scr, rows, 80, CELL);
    e.state.resolve(&mut view, out)
}

fn first_pixel(out: &KittyFrame) -> [u8; 4] {
    let b = &out.images[0].rgba.bytes;
    [b[0], b[1], b[2], b[3]]
}

#[test]
fn an_animation_that_returns_to_view_catches_up_inside_resolve() {
    let mut e = animated();
    let mut out = list();
    // First list: the clock anchors at 1000 and the red root frame shows.
    assert_eq!(resolve_at(&mut e, &mut out, 24, 1000), Ok(true));
    assert_eq!(first_pixel(&out), RED);
    let first_image = Arc::clone(&out.images[0]);
    // Scrolled out: an empty list, and the image leaves the visible set.
    assert_eq!(resolve_at(&mut e, &mut out, 5, 1010), Ok(true));
    assert!(out.placements.is_empty());
    let hidden_generation = out.generation;
    // Back in view 35 ms after the anchor: the 30 ms root frame is over, blue shows. The catch-up
    // changed the frame while `resolve` ran, so it reports a change with a new generation and the
    // new frame's `ImageData`.
    assert_eq!(resolve_at(&mut e, &mut out, 24, 1035), Ok(true));
    assert!(out.generation > hidden_generation);
    assert_eq!(first_pixel(&out), BLUE);
    assert!(!Arc::ptr_eq(&first_image, &out.images[0]));
    assert_ne!(first_image.generation, out.images[0].generation);
    assert_eq!(
        e.state.store().anim_stats().catch_ups,
        2,
        "once per entry into view"
    );
    // Nothing changed since: no rebuild at all (the key holds the counter read after the catch-up),
    // the same list and no placement located.
    e.state.set_now_ms(1035);
    let kept = Arc::clone(&out);
    let mut view = TestView::new(&mut e.scr, 24, 80, CELL);
    assert_eq!(e.state.resolve(&mut view, &mut out), Ok(false));
    assert_eq!(view.locates, 0, "a stale key would have rebuilt");
    assert!(Arc::ptr_eq(&kept, &out));
    e.check();
}

#[test]
fn a_tick_after_resolve_shows_up_in_the_next_resolve() {
    let mut e = animated();
    let mut out = list();
    assert_eq!(resolve_at(&mut e, &mut out, 24, 1000), Ok(true));
    // `resolve` fed the visible set, so the tick runs (and is the only thing that moves the frame).
    assert_eq!(e.state.tick(1000).next_ms, Some(1030));
    assert!(e.state.tick(1030).advanced);
    assert_eq!(resolve_at(&mut e, &mut out, 24, 1030), Ok(true));
    assert_eq!(first_pixel(&out), BLUE);
    assert_eq!(resolve_at(&mut e, &mut out, 24, 1030), Ok(false));
}

#[test]
fn an_image_resolve_no_longer_lists_stops_ticking() {
    let mut e = animated();
    let mut out = list();
    resolve_at(&mut e, &mut out, 24, 1000).unwrap();
    resolve_at(&mut e, &mut out, 5, 1010).unwrap();
    let t = e.state.tick(1030);
    assert!(
        !t.advanced && t.next_ms.is_none(),
        "an unlisted image must not tick"
    );
}
