//! Cost of one Kitty animation tick under the terminal lock: 100 placed images
//! that all advance on every measured tick. CPU time, not wall-clock; printed
//! as evidence, no pass/fail gate on the cost.
//!
//! Run: `cargo test --release -p tililix-term --test tick_cost -- --ignored --nocapture --test-threads=1`

mod perf_common;

use perf_common::Usage;
use tililix_core::bench::LockSite;
use tililix_term::shared::TerminalShared;
use tililix_vt::{enable_kitty_graphics, Terminal};

const IMAGES: u32 = 100;
const ROUNDS: u32 = 200_000;
const GAP_MS: u64 = 30;

/// A terminal holding `IMAGES` looping two-frame 1x1 animations, each placed.
fn animated_terminal() -> Terminal {
    let mut term = Terminal::new(24, 80, 100).expect("terminal");
    // As the production creation path enables Kitty, then the vt storage-limit setter (tests only).
    enable_kitty_graphics(&mut term, 1 << 20).expect("kitty graphics");
    term.set_kitty_image_storage_limit(64 << 20)
        .expect("64 MiB");
    term.set_cell_size(10, 20);
    for id in 1..=IMAGES {
        let setup = format!(
            "\x1b_Ga=T,f=32,i={id},s=1,v=1,c=1,r=1,q=2;/wAA/w==\x1b\\\
             \x1b_Ga=f,f=32,i={id},s=1,v=1,z={GAP_MS},q=2;AAD//w==\x1b\\\
             \x1b_Ga=a,i={id},r=1,z={GAP_MS},q=2\x1b\\\
             \x1b_Ga=a,i={id},s=3,q=2\x1b\\"
        );
        term.feed(setup.as_bytes());
    }
    term
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn animation_tick_cost_with_100_advancing_images() {
    let shared = TerminalShared::new(animated_terminal());
    let mut now = 1_000u64;
    // The first tick only anchors every frame's timer.
    shared
        .with_terminal(LockSite::Other, |t| t.kitty_animation_tick(now))
        .expect("lock");
    // Every image moves on one tick: all 100 show the second (blue) frame.
    now += GAP_MS;
    shared
        .with_terminal(LockSite::Other, |t| t.kitty_animation_tick(now))
        .expect("lock");
    let blue = shared
        .with_terminal(LockSite::Other, |t| {
            let snap = t.snapshot();
            snap.kitty()
                .images
                .values()
                .filter(|p| p.rgba[..4] == [0, 0, 255, 255])
                .count()
        })
        .expect("lock");
    assert_eq!(blue, IMAGES as usize, "not every animation advanced");
    let before = Usage::this_thread();
    let mut advanced = 0u32;
    for _ in 0..ROUNDS {
        now += GAP_MS;
        let out = shared
            .with_terminal(LockSite::Other, |t| t.kitty_animation_tick(now))
            .expect("lock");
        advanced += u32::from(out.advanced);
    }
    let usage = Usage::this_thread().since(before);
    assert_eq!(advanced, ROUNDS, "the workload must advance on every tick");
    let per_tick_us = (usage.user + usage.sys) / f64::from(ROUNDS) * 1e6;
    println!("{IMAGES} images advancing, {ROUNDS} ticks: {usage}");
    println!("  = {per_tick_us:.2} us CPU per tick (user + sys)");
}

/// One placed looping animation of `frames` 1x1 frames, each shown for 1 ms.
fn long_animation_terminal(frames: u32) -> Terminal {
    let mut term = Terminal::new(24, 80, 100).expect("terminal");
    enable_kitty_graphics(&mut term, 1 << 20).expect("kitty graphics");
    term.set_kitty_image_storage_limit(320 << 20)
        .expect("320 MiB");
    term.set_cell_size(10, 20);
    // One transmission, then `frames - 1` appended frames, fed in 1 MiB chunks.
    term.feed(b"\x1b_Ga=T,f=32,i=1,s=1,v=1,c=1,r=1,q=2;/wAA/w==\x1b\\");
    let frame = b"\x1b_Ga=f,f=32,i=1,s=1,v=1,z=1,q=2;AAD//w==\x1b\\";
    let mut chunk = Vec::with_capacity(1 << 20);
    for _ in 1..frames {
        chunk.extend_from_slice(frame);
        if chunk.len() + frame.len() > 1 << 20 {
            term.feed(&chunk);
            chunk.clear();
        }
    }
    term.feed(&chunk);
    term.feed(b"\x1b_Ga=a,i=1,r=1,z=1,q=2\x1b\\\x1b_Ga=a,i=1,s=3,q=2\x1b\\");
    term
}

/// CPU time per tick for a single looping animation of `frames` frames.
fn long_animation_tick_us(frames: u32, ticks: u32) -> f64 {
    let shared = TerminalShared::new(long_animation_terminal(frames));
    let start = 1_000u64;
    // The first tick only anchors the frame timers.
    shared
        .with_terminal(LockSite::Other, |t| t.kitty_animation_tick(start))
        .expect("lock");
    let before = Usage::this_thread();
    let mut advanced = 0u32;
    for now in (start + 1..).take(ticks as usize) {
        let out = shared
            .with_terminal(LockSite::Other, |t| t.kitty_animation_tick(now))
            .expect("lock");
        advanced += u32::from(out.advanced);
    }
    let usage = Usage::this_thread().since(before);
    assert_eq!(advanced, ticks, "the animation must advance on every tick");
    (usage.user + usage.sys) / f64::from(ticks) * 1e6
}

/// The tick walks every frame of a running animation, so its cost grows with
/// the frame count, which only the pixel bytes bound.
///
/// Measured in release on the development machine (CPU clock, so only the
/// order of magnitude counts): about 155 us per tick for 100 000 frames and
/// 4 to 6 ms per tick for 1 000 000 frames, against about 1.5 us for a
/// two-frame animation.
#[test]
#[ignore = "measurement; run explicitly in release"]
fn animation_tick_cost_grows_with_the_frame_count() {
    for (frames, ticks) in [(100_000u32, 2_000u32), (1_000_000, 100)] {
        let per_tick_us = long_animation_tick_us(frames, ticks);
        println!("{frames} frames, {ticks} ticks: {per_tick_us:.1} us CPU per tick (user + sys)");
    }
}
