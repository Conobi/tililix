//! Helpers for animation tests, on top of the store test environment.
#![allow(dead_code, clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use tililix_engine::graphics::animation::TickOutcome;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::placement::ImageId;
use tililix_engine::graphics::rig::fakes::b64;

use crate::store_support::Env;

/// Small limits with enough work credit for a few 16x16 compositions.
pub fn limits() -> GraphicsLimits {
    GraphicsLimits::tiny().with_work_burst(4_000)
}

/// Roomy limits for tests that need hundreds of frames: 1,000 frames of 1x1 pixels in a 4 MiB
/// pool (screen 2 MiB, in flight 2 MiB, loading 1 MiB, work burst and cap 4 Mi units). They pass
/// `validated` (screen <= pool, loading <= in flight <= pool, burst <= cap).
pub fn big() -> GraphicsLimits {
    GraphicsLimits::tiny()
        .with_pool_bytes(1 << 22)
        .with_screen_bytes(1 << 21)
        .with_in_flight_bytes(1 << 21)
        .with_loading_bytes(1 << 20)
        .with_frames(1_000)
        .with_work_burst(1 << 22)
        .with_work_cap(1 << 22)
}

/// Base64 of a solid `w`x`h` RGBA image.
pub fn solid(w: u32, h: u32, rgba: [u8; 4]) -> String {
    String::from_utf8(b64(&rgba.repeat((w * h) as usize))).expect("ascii")
}

/// Transmits image `id` as a solid colour.
pub fn image(env: &mut Env, id: u32, w: u32, h: u32, rgba: [u8; 4]) {
    env.apc(&format!(
        "a=t,f=32,s={w},v={h},i={id},q=2;{}",
        solid(w, h, rgba)
    ));
}

/// Sends `a=f` with a solid payload; `extra` is appended to the keys. Returns the reply text.
pub fn frame(env: &mut Env, id: u32, w: u32, h: u32, rgba: [u8; 4], extra: &str) -> String {
    env.apc(&format!(
        "a=f,f=32,s={w},v={h},i={id},{extra};{}",
        solid(w, h, rgba)
    ));
    env.last.clone()
}

/// The displayed pixels of image `id`.
pub fn shown(env: &Env, id: u32) -> Vec<u8> {
    let image = env
        .state
        .store()
        .image(ImageId::new(id).expect("id"))
        .expect("image");
    image.data().rgba.bytes.to_vec()
}

/// Pixel (x, y) of the displayed frame of an image `w` wide.
pub fn shown_px(env: &Env, id: u32, w: u32, x: u32, y: u32) -> [u8; 4] {
    let b = shown(env, id);
    let i = ((y * w + x) * 4) as usize;
    [b[i], b[i + 1], b[i + 2], b[i + 3]]
}

/// A placement, so the image counts as placed.
pub fn place(env: &mut Env, id: u32) {
    env.apc(&format!("a=p,i={id},p=1,q=2"));
}

/// A hash of everything an animation command may change on `id` (every frame's pixels, gaps,
/// shown generation, byte totals), for the refusal-changes-nothing property.
pub fn state_hash(env: &Env, id: u32) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |b: u8| {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100_0000_01b3);
    };
    let store = env.state.store();
    for b in store.mutations().to_le_bytes() {
        eat(b);
    }
    for b in env.cfg.pool.used().to_le_bytes() {
        eat(b);
    }
    if let Some(image) = ImageId::new(id).and_then(|i| store.image(i)) {
        for g in image.frame_gaps() {
            for b in g.to_le_bytes() {
                eat(b);
            }
        }
        for i in 0..image.frame_count() {
            for b in image.frame_pixels(i).unwrap_or_default() {
                eat(*b);
            }
        }
        for b in image.data().generation.to_le_bytes() {
            eat(b);
        }
    }
    h
}

/// Feeds `id` as the only visible image at `now`, then ticks.
pub fn tick(env: &mut Env, id: u32, now: u64) -> TickOutcome {
    env.state
        .note_visible(&[ImageId::new(id).expect("id")], now);
    env.state.tick(now)
}
