//! The printer's graphics seam, driven through real escape sequences.

use super::*;

const PLACE: &[u8] = b"\x1b_Ga=T,f=32,s=1,v=1,i=1,C=1,q=2;AAAAAA==\x1b\\";

fn feed(e: &mut Engine, bytes: &[u8]) {
    e.feed(bytes, &mut Effects::new(DrainBudget::DEFAULT));
}

/// The grid row of the primary screen that holds the first tracked anchor.
fn anchor_row(e: &Engine) -> Option<u16> {
    let screen = e.m.screens.get(ScreenKey::Primary);
    (0..e.size().rows).find(|&r| {
        let mut out = Vec::new();
        screen.anchors_in_rows(r..r + 1, &mut out);
        !out.is_empty()
    })
}

#[test]
fn a_region_scroll_moves_a_placement_inside_the_region() {
    let mut e = graphics_engine(24, 20);
    feed(&mut e, b"\x1b[6;16r\x1b[9;1H");
    feed(&mut e, PLACE);
    assert_eq!(anchor_row(&e), Some(8));
    feed(&mut e, b"\x1b[16;1H\n");
    assert_eq!(anchor_row(&e), Some(7), "the region scrolled up by one row");
    feed(&mut e, b"\x1b[6;1H\x1bM");
    assert_eq!(anchor_row(&e), Some(8), "and back down");
}

#[test]
fn insert_and_delete_lines_do_not_adjust_images() {
    for op in [&b"\x1b[M"[..], b"\x1b[L"] {
        let mut e = graphics_engine(24, 20);
        feed(&mut e, b"\x1b[6;16r\x1b[9;1H");
        feed(&mut e, PLACE);
        feed(&mut e, b"\x1b[7;1H");
        feed(&mut e, op);
        assert!(e.m.graphics.plan_is_none(), "no plan is kept for {op:?}");
    }
}

#[test]
fn leaving_the_alternate_screen_releases_its_images_only() {
    let mut e = graphics_engine(4, 10);
    feed(&mut e, PLACE);
    feed(&mut e, b"\x1b[?1049h");
    feed(&mut e, PLACE);
    assert_eq!((placements_on(&e, 0), placements_on(&e, 1)), (1, 1));
    feed(&mut e, b"\x1b[?1049l");
    assert_eq!((placements_on(&e, 0), placements_on(&e, 1)), (1, 0));
}

#[test]
fn erasing_the_display_drops_the_placements_of_that_screen_only() {
    let mut e = graphics_engine(4, 10);
    feed(&mut e, PLACE);
    feed(&mut e, b"\x1b[?1049h");
    feed(&mut e, PLACE);
    feed(&mut e, b"\x1b[2J");
    assert_eq!((placements_on(&e, 0), placements_on(&e, 1)), (1, 0));
}

#[test]
fn graphics_off_makes_every_hook_a_no_op() {
    let mut e = engine(4, 10);
    feed(
        &mut e,
        b"a\r\nb\r\nc\r\nd\r\ne\x1b[2J\x1b[?1049h\x1b[?1049l",
    );
    assert!(e.m.graphics.states.iter().all(Option::is_none));
    assert!(e.m.graphics.plan_is_none());
}

#[test]
fn no_hook_path_reaches_a_cursor_method() {
    let mut e = graphics_engine(24, 20);
    feed(&mut e, b"\x1b[6;16r\x1b[9;1H");
    feed(&mut e, PLACE);
    feed(&mut e, b"\x1b[16;1H\n\n\x1b[2J\x1b[?1049h\x1b[?1049l");
    assert_eq!(e.m.graphics.unreachable, 0);
}

fn two_placements() -> Engine {
    let mut e = graphics_engine(4, 10);
    feed(&mut e, PLACE);
    feed(&mut e, b"\x1b[?1049h");
    feed(&mut e, PLACE);
    assert_eq!((placements_on(&e, 0), placements_on(&e, 1)), (1, 1));
    e
}

fn anchor_of(e: &Engine, key: ScreenKey) -> crate::storage::Anchor {
    let mut out = Vec::new();
    e.m.screens.get(key).anchors_in_rows(0..4, &mut out);
    out.first().expect("a tracked anchor").0
}

#[test]
fn anchor_events_reach_only_their_own_screens_graphics() {
    use crate::storage::{AnchorEvent, AnchorState, DropReason};
    let mut e = two_placements();
    // Both screens' first anchors may carry the same slot and generation: only the screen decides the owner.
    let alt = anchor_of(&e, ScreenKey::Alternate);
    let mut buf = vec![AnchorEvent {
        anchor: alt,
        state: AnchorState::Dropped(DropReason::Cleared),
    }];
    let crate::engine::facade::Machine {
        graphics, screens, ..
    } = &mut e.m;
    graphics.route_anchor_events(
        ScreenKey::Alternate,
        &mut buf,
        screens.get_mut(ScreenKey::Alternate),
    );
    assert_eq!((placements_on(&e, 0), placements_on(&e, 1)), (1, 0));
}

#[test]
fn events_of_anchors_graphics_does_not_own_are_returned() {
    use crate::storage::{AnchorEvent, AnchorPolicy, AnchorState, DropReason};
    let mut e = two_placements();
    feed(&mut e, b"\x1b[?1049l");
    let pos =
        e.m.screens
            .get(ScreenKey::Primary)
            .pos_of_cell(0, 0)
            .expect("cell");
    let host =
        e.m.screens
            .get_mut(ScreenKey::Primary)
            .track_host(pos, AnchorPolicy::DropOnChange)
            .expect("anchor");
    let mut buf = vec![AnchorEvent {
        anchor: host,
        state: AnchorState::Dropped(DropReason::Cleared),
    }];
    let crate::engine::facade::Machine {
        graphics, screens, ..
    } = &mut e.m;
    graphics.route_anchor_events(
        ScreenKey::Primary,
        &mut buf,
        screens.get_mut(ScreenKey::Primary),
    );
    assert!(
        buf.iter().any(|ev| ev.anchor == host),
        "the host anchor's event stays in the list"
    );
    assert_eq!(
        placements_on(&e, 0),
        1,
        "an event graphics does not own touches nothing"
    );
}
