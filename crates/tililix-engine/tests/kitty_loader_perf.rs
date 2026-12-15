//! Local speed report (not run in CI): instructions per widened pixel against the work-meter
//! unit, and the cost of `finish_decode` under the lock for a small and a large image.
//!
//! Run: `cargo test --release -p tililix-engine --test kitty_loader_perf -- --ignored --nocapture`

use std::process::Command;

use tililix_engine::effects::Request;
use tililix_engine::graphics::budget::cost;
use tililix_engine::graphics::budget::PixelBuf;
use tililix_engine::graphics::decode::{DecodeAnswer, DecodeKind};
use tililix_engine::graphics::kernels::widen_in_place;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::Step;
use tililix_engine::graphics::rig::fakes::{b64, Loader};
use tililix_engine::graphics::rig::png::{file, Spec};

/// Instructions one work-meter unit stands for. Set once from the first run on the reference
/// machine (the printed `instructions per widened pixel` divided by `WIDEN_PIXEL`).
const INSTRUCTIONS_PER_UNIT: f64 = 25.0;

fn counters_available() -> bool {
    let paranoid = std::fs::read_to_string("/proc/sys/kernel/perf_event_paranoid")
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok());
    matches!(paranoid, Some(level) if level <= 1)
        && Command::new("perf").arg("--version").output().is_ok()
}

/// User-space instructions of one run of this binary on `workload` with `rounds` rounds.
fn instructions(workload: &str, rounds: u32) -> Option<u64> {
    let exe = std::env::current_exe().ok()?;
    let out = Command::new("perf")
        .args(["stat", "-x,", "-e", "instructions:u", "--"])
        .arg(exe)
        .args([
            "--ignored",
            "--exact",
            "loader_workload",
            "--test-threads=1",
        ])
        .env("LOADER_WORKLOAD", workload)
        .env("LOADER_ROUNDS", rounds.to_string())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    let line = text.lines().find(|l| l.contains("instructions:u"))?;
    line.split(',').next()?.trim().parse().ok()
}

const WIDEN_PIXELS: usize = 1 << 20;

/// A pending PNG answer of `side` x `side`, fabricated: only the lock-side work is measured.
fn finish_png(side: u32, run_it: bool) {
    let mut l = Loader::new(&GraphicsLimits::default());
    let header = file(&Spec::new(side, side, 8, 0), &[], &[]);
    let Step::Suspended(id) = l.send("a=t,f=100,i=1", &b64(&header)) else {
        panic!("not suspended");
    };
    let (_, Request::Decode(job)) = l.requests.take().expect("a request") else {
        panic!("not a decode");
    };
    assert_eq!(job.kind, DecodeKind::Png);
    let bytes = vec![0_u8; side as usize * side as usize * 4];
    let buf = PixelBuf::new(bytes.into_boxed_slice(), job.output_lease).expect("fits");
    if run_it {
        let answer = DecodeAnswer::Pixels {
            width: side,
            height: side,
            buf,
        };
        std::hint::black_box(l.answer_decode(id, answer));
    } else {
        std::hint::black_box(&buf);
    }
}

/// The child process of the instruction counts.
#[test]
#[ignore = "child of the loader report"]
fn loader_workload() {
    let rounds: u32 = std::env::var("LOADER_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    match std::env::var("LOADER_WORKLOAD").as_deref() {
        Ok("widen") => {
            for _ in 0..rounds {
                let mut buf = vec![7_u8; WIDEN_PIXELS * 4];
                assert!(widen_in_place(
                    std::hint::black_box(&mut buf),
                    WIDEN_PIXELS,
                    3
                ));
                std::hint::black_box(&buf);
            }
        }
        Ok("alloc-only") => {
            for _ in 0..rounds {
                std::hint::black_box(vec![7_u8; WIDEN_PIXELS * 4]);
            }
        }
        Ok("finish-small") => (0..rounds).for_each(|_| finish_png(1_000, true)),
        Ok("finish-large") => (0..rounds).for_each(|_| finish_png(4_000, true)),
        Ok("setup-small") => (0..rounds).for_each(|_| finish_png(1_000, false)),
        Ok("setup-large") => (0..rounds).for_each(|_| finish_png(4_000, false)),
        _ => {}
    }
}

#[test]
#[ignore = "local speed report: needs perf and perf_event_paranoid <= 1"]
fn work_meter_units_match_measured_instructions() {
    if !counters_available() {
        println!("not run here: no hardware counters (perf missing or perf_event_paranoid > 1)");
        return;
    }
    let (Some(alloc), Some(widen)) = (instructions("alloc-only", 8), instructions("widen", 8))
    else {
        println!("not run here: perf stat produced no instruction count");
        return;
    };
    let per_pixel = widen.saturating_sub(alloc) as f64 / (8.0 * WIDEN_PIXELS as f64);
    let per_unit = per_pixel / cost::WIDEN_PIXEL as f64;
    println!("widen: {per_pixel:.2} instructions per pixel, {per_unit:.2} per work unit (table says {INSTRUCTIONS_PER_UNIT})");
    assert!(
        (INSTRUCTIONS_PER_UNIT / 2.0..=INSTRUCTIONS_PER_UNIT * 2.0).contains(&per_unit),
        "{per_unit:.2} instructions per unit is outside a factor of two of {INSTRUCTIONS_PER_UNIT}: \
         set INSTRUCTIONS_PER_UNIT to the nearest integer once, then rerun"
    );
}

#[test]
#[ignore = "local speed report: needs perf and perf_event_paranoid <= 1"]
fn decode_answer_under_the_lock_does_not_grow_with_the_image() {
    if !counters_available() {
        println!("not run here: no hardware counters (perf missing or perf_event_paranoid > 1)");
        return;
    }
    let (Some(s0), Some(s1), Some(l0), Some(l1)) = (
        instructions("setup-small", 0),
        instructions("setup-small", 4),
        instructions("finish-small", 4),
        instructions("finish-large", 4),
    ) else {
        println!("not run here: perf stat produced no instruction count");
        return;
    };
    let Some(sl) = instructions("setup-large", 4) else {
        println!("not run here: perf stat produced no instruction count");
        return;
    };
    let small = l0.saturating_sub(s1) as f64 / 4.0;
    let large = l1.saturating_sub(sl) as f64 / 4.0;
    println!(
        "finish_decode: {small:.0} instructions for 1 Mpx, {large:.0} for 16 Mpx (baseline {s0})"
    );
    assert!(
        large <= small * 1.2 + 30_000.0,
        "the answer under the lock grew with the image: {small:.0} -> {large:.0} instructions"
    );
}

#[test]
#[ignore = "local speed report"]
fn a_stream_of_small_pngs_pays_the_worker_hop_per_image() {
    use std::time::Instant;
    let png = tililix_engine::graphics::rig::png::solid(64, 64, [1, 2, 3, 4]);
    let text = b64(&png);
    let mut l = Loader::new(&GraphicsLimits::default());
    let start = Instant::now();
    let rounds = 500;
    for i in 0..rounds {
        l.store.images.clear();
        let Step::Suspended(id) = l.send(&format!("a=t,f=100,i={}", i + 1), &text) else {
            panic!("not suspended");
        };
        let (_, Request::Decode(job)) = l.requests.take().expect("a request") else {
            panic!("not a decode");
        };
        let answer = tililix_engine::graphics::decode::run(job);
        l.answer_decode(id, answer);
    }
    let per = start.elapsed().as_secs_f64() * 1e6 / f64::from(rounds);
    println!("one 64x64 PNG through send, decode and answer: {per:.1} us (report only)");
}
