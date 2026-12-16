//! Local speed gates (not run in CI): instructions per blended and copied pixel against the
//! work-meter unit, and the per-image cost of a tick against the frame count.
//!
//! Run: `cargo test --release -p tililix-engine --test kitty_anim_perf -- --ignored --nocapture`

mod anim_support;
mod store_support;
mod support;

use std::process::Command;

use anim_support::*;
use store_support::Env;
use support::perf::instructions;
use tililix_engine::graphics::budget::cost;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::placement::ImageId;
use tililix_engine::graphics::store::port::ScreenPort;

/// Instructions one work-meter unit stands for (the loader gate's calibration).
const INSTRUCTIONS_PER_UNIT: f64 = 25.0;
const SIDE: (u32, u32) = (1024, 256);
const ROUNDS: u64 = 8;
const TICKS: u64 = 2_000;

fn counters_available() -> bool {
    let paranoid = std::fs::read_to_string("/proc/sys/kernel/perf_event_paranoid")
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok());
    matches!(paranoid, Some(level) if level <= 1)
        && Command::new("perf").arg("--version").output().is_ok()
}

/// `rounds` whole-image composes of frame 1 onto the hidden frame 2 (in place, no copy).
fn compose_rounds(rounds: u64, mode: &str) {
    let limits = GraphicsLimits::default()
        .with_work_burst(1 << 36)
        .with_work_cap(1 << 36);
    let mut env = Env::new(limits);
    image(&mut env, 1, SIDE.0, SIDE.1, [10, 20, 30, 200]);
    frame(&mut env, 1, SIDE.0, SIDE.1, [200, 100, 50, 128], "X=1,q=2");
    for _ in 0..rounds {
        env.apc(&format!("a=c,i=1,r=1,c=2{mode},q=1"));
        assert!(env.last.is_empty(), "{}", env.last);
    }
    std::hint::black_box(env.state.store().len());
}

/// `images` placed, running images of `frames` frames each, then `rounds` ticks that all advance.
fn tick_rounds(images: u32, frames: u32, rounds: u64) {
    let mut env = Env::new(GraphicsLimits::default());
    for id in 1..=images {
        image(&mut env, id, 1, 1, [1, 1, 1, 255]);
        for _ in 1..frames {
            frame(&mut env, id, 1, 1, [2, 2, 2, 255], "X=1,z=40,q=2");
        }
        env.scr.set_cursor((id % 24) as u16, 0);
        env.apc(&format!("a=p,i={id},p=1,C=1,q=2"));
        env.apc(&format!("a=a,i={id},r=1,z=40,s=3,q=2"));
    }
    let ids: Vec<ImageId> = (1..=images).filter_map(ImageId::new).collect();
    env.state.note_visible(&ids, 0);
    env.state.tick(0);
    for i in 1..=rounds {
        std::hint::black_box(env.state.tick(40 * i));
    }
}

/// One image of `frames` frames, then `rounds` gap edits (`a=a` with `r=`, `z=`).
fn gap_rounds(frames: u32, rounds: u64) {
    let limits = GraphicsLimits::default()
        .with_work_burst(1 << 36)
        .with_work_cap(1 << 36);
    let mut env = Env::new(limits);
    image(&mut env, 1, 1, 1, [1, 1, 1, 255]);
    for _ in 1..frames {
        frame(&mut env, 1, 1, 1, [2, 2, 2, 255], "X=1,z=40,q=2");
    }
    for i in 0..rounds {
        env.apc(&format!("a=a,i=1,r=2,z={},q=2", 10 + i % 7));
    }
    std::hint::black_box(env.state.store().len());
}

/// The child process of the instruction counts; `GATE_MODE` is `kind:rounds`.
#[test]
#[ignore = "child of the speed gates"]
fn anim_workload() {
    let mode = std::env::var("GATE_MODE").unwrap_or_default();
    let Some((kind, rounds)) = mode.split_once(':') else {
        return;
    };
    let rounds: u64 = rounds.parse().unwrap_or(0);
    match kind {
        "blend" => compose_rounds(rounds, ""),
        "copy" => compose_rounds(rounds, ",C=1"),
        "tick100" => tick_rounds(100, 2, rounds),
        "tick1" => tick_rounds(1, 1_000, rounds),
        "gap1000" => gap_rounds(1_000, rounds),
        "gap2" => gap_rounds(2, rounds),
        _ => {}
    }
}

/// Instructions per pixel of `kind` (setup subtracted with a zero-round run), in work units.
fn per_unit(kind: &str, unit: u64) -> Option<(f64, f64)> {
    let base = instructions("anim_workload", &format!("{kind}:0"))?;
    let more = instructions("anim_workload", &format!("{kind}:{ROUNDS}"))?;
    let pixels = f64::from(SIDE.0 * SIDE.1) * ROUNDS as f64;
    let per_pixel = more.saturating_sub(base) as f64 / pixels;
    Some((per_pixel, per_pixel / unit as f64))
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn blend_stays_within_its_work_meter_charge() {
    if !counters_available() {
        println!("not run here (needs perf counters)");
        return;
    }
    let Some((per_pixel, units)) = per_unit("blend", cost::BLEND_PIXEL) else {
        println!("not run here (needs perf counters)");
        return;
    };
    println!("blend: {per_pixel:.1} instructions per pixel, {units:.1} per work unit (table says {INSTRUCTIONS_PER_UNIT})");
    assert!(
        units <= INSTRUCTIONS_PER_UNIT,
        "{per_pixel:.1} instructions per blended pixel is over {INSTRUCTIONS_PER_UNIT} per unit of cost::BLEND_PIXEL: \
         add #[inline] to the callers of `row` and `blend_pixel` first"
    );
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn copy_stays_within_its_work_meter_charge() {
    if !counters_available() {
        println!("not run here (needs perf counters)");
        return;
    }
    let Some((per_pixel, units)) = per_unit("copy", cost::COPY_PIXEL) else {
        println!("not run here (needs perf counters)");
        return;
    };
    println!("copy: {per_pixel:.1} instructions per pixel, {units:.1} per work unit (table says {INSTRUCTIONS_PER_UNIT})");
    assert!(
        units <= INSTRUCTIONS_PER_UNIT,
        "{per_pixel:.1} instructions per copied pixel is over its charge"
    );
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn a_tick_costs_the_same_per_image_whatever_the_frame_count() {
    if !counters_available() {
        println!("not run here (needs perf counters)");
        return;
    }
    let (Some(a0), Some(a1), Some(b0), Some(b1)) = (
        instructions("anim_workload", "tick100:0"),
        instructions("anim_workload", &format!("tick100:{TICKS}")),
        instructions("anim_workload", "tick1:0"),
        instructions("anim_workload", &format!("tick1:{TICKS}")),
    ) else {
        println!("not run here (needs perf counters)");
        return;
    };
    let many = a1.saturating_sub(a0) as f64 / TICKS as f64 / 100.0; // per image, 2 frames each
    let deep = b1.saturating_sub(b0) as f64 / TICKS as f64; // one image, 1000 frames
    println!("tick: {many:.0} instructions per 2-frame image, {deep:.0} for a 1000-frame image");
    assert!(
        deep <= many * 1.2 + 100.0,
        "a tick grew with the frame count: {many:.0} -> {deep:.0} instructions"
    );
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn a_gap_edit_costs_the_same_whatever_the_frame_count() {
    if !counters_available() {
        println!("not run here (needs perf counters)");
        return;
    }
    let (Some(a0), Some(a1), Some(b0), Some(b1)) = (
        instructions("anim_workload", "gap2:0"),
        instructions("anim_workload", &format!("gap2:{TICKS}")),
        instructions("anim_workload", "gap1000:0"),
        instructions("anim_workload", &format!("gap1000:{TICKS}")),
    ) else {
        println!("not run here (needs perf counters)");
        return;
    };
    let few = a1.saturating_sub(a0) as f64 / TICKS as f64;
    let many = b1.saturating_sub(b0) as f64 / TICKS as f64;
    println!("gap edit: {few:.0} instructions with 2 frames, {many:.0} with 1000");
    assert!(
        many <= few * 1.5 + 200.0,
        "a gap edit grew with the frame count: {few:.0} -> {many:.0} instructions"
    );
}
