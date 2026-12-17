use super::loading::{feed, loading, FIRST_CHUNK};
use super::*;
use crate::graphics::response::{InvalWhat, NoSpaceWhat};

fn reply_for(id: u32, message: KittyMessage) -> Vec<u8> {
    let mut out = Vec::new();
    KittyResponse::new(id, 0, 0, 0, message).encode(&mut out);
    out
}

/// `a=t,t=f` of a raw RGBA file `side` pixels square, image 1.
fn rgba_file(side: u32) -> Vec<u8> {
    format!("\x1b_Ga=t,t=f,f=32,s={side},v={side},i=1;L3RtcC94\x1b\\").into_bytes()
}

#[test]
fn a_raw_file_above_the_transfer_cap_is_refused_like_a_direct_upload() {
    // 7000 x 7000 x 4 = 196 MB: under the 250 MB in-flight cap, over the 160 MB transfer cap.
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let fed = e.feed(&rgba_file(7000), &mut fx);
    assert!(fed.suspended.is_none(), "no file read was issued");
    assert_eq!(
        reply_bytes(&e),
        reply_for(1, KittyMessage::NoSpace(NoSpaceWhat::Memory))
    );
}

#[test]
fn a_raw_file_under_the_transfer_cap_is_read() {
    // 5000 x 5000 x 4 = 100 MB.
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    assert!(e.feed(&rgba_file(5000), &mut fx).suspended.is_some());
}

/// A control section of `len` bytes ending in `tail`, as one APC `G` followed by `after`.
fn long_control(tail: &str, after: &str) -> Vec<u8> {
    let mut control = "z".repeat(1024 - tail.len());
    control.push_str(tail);
    format!("\x1b_G{control}{after}\x1b\\").into_bytes()
}

#[test]
fn a_cut_id_is_not_named_in_the_too_long_reply() {
    // The prefix of 1,024 bytes ends in `,i=7` and the program's number goes on: `i=79`.
    let mut e = graphics_engine(4, 10);
    feed(&mut e, &long_control(",i=7", "9"));
    assert_eq!(reply_bytes(&e), b"", "the reply would name image 7, not 79");
}

#[test]
fn a_whole_id_is_named_in_the_too_long_reply() {
    let mut e = graphics_engine(4, 10);
    feed(&mut e, &long_control(",i=7", ",x=1"));
    assert_eq!(
        reply_bytes(&e),
        reply_for(7, KittyMessage::Inval(InvalWhat::ControlTooLong))
    );
}

#[test]
fn a_zero_limit_releases_the_loading_transfer() {
    let mut e = graphics_engine(4, 10);
    let pool = e.m.graphics.config.as_ref().expect("on").pool.clone();
    feed(&mut e, FIRST_CHUNK);
    assert!(loading(&e, 0) && pool.used() > 0);
    e.set_graphics_limit(0);
    assert!(!loading(&e, 0));
    assert_eq!(pool.used(), 0);
}

#[test]
fn a_zero_limit_leaves_a_pending_request_to_the_host_which_can_still_cancel_it() {
    let mut e = graphics_engine(4, 10);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let id = e.feed(READ, &mut fx).suspended.expect("suspended");
    e.set_graphics_limit(0);
    assert_eq!(e.outstanding().count(), 1);
    e.cancel(id, &mut fx);
    assert_eq!(e.outstanding().count(), 0);
    assert_eq!(reply_bytes(&e), kitty_reply(KittyMessage::Cancelled));
}

fn png_command(side: u32) -> Vec<u8> {
    let png = crate::graphics::rig::png::solid(side, side, [1, 2, 3, 255]);
    let mut out = b"\x1b_Ga=t,f=100,i=1;".to_vec();
    out.extend(crate::graphics::rig::fakes::b64(&png));
    out.extend(b"\x1b\\");
    out
}

#[test]
fn a_png_over_the_configured_side_is_refused_by_its_header() {
    let limits = GraphicsLimits::default().with_image_side(64);
    let mut e = graphics_engine_with_limits(4, 10, limits);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    assert!(e.feed(&png_command(65), &mut fx).suspended.is_none());
    assert_eq!(
        reply_bytes(&e),
        reply_for(1, KittyMessage::Inval(InvalWhat::DimensionsTooLarge))
    );
    e.consume_replies(reply_bytes(&e).len());
    assert!(
        e.feed(&png_command(64), &mut fx).suspended.is_some(),
        "64 is the limit, and is decoded"
    );
}

#[test]
fn a_png_over_the_configured_pixel_count_is_refused_by_its_header() {
    let limits = GraphicsLimits::default().with_image_pixels(1_000);
    let mut e = graphics_engine_with_limits(4, 10, limits);
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    assert!(e.feed(&png_command(32), &mut fx).suspended.is_none());
    assert_eq!(
        reply_bytes(&e),
        reply_for(1, KittyMessage::Inval(InvalWhat::DimensionsTooLarge))
    );
}
