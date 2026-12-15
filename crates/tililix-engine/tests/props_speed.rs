//! Local speed gate for `props`: user-space instructions per `perf stat`, never run in CI.
//!
//! Run with `cargo test --release -p tililix-engine --test props_speed -- --ignored --nocapture`
//! (needs `perf_event_paranoid` of 2 or less for user-space counters). Without counters it
//! prints "not run here: no hardware counters". The first run on a machine with counters
//! writes the baseline (`RECORD_BASELINE=1` rewrites it); later runs fail above baseline x 1.03.

use std::fs;
use std::hint::black_box;
use std::process::Command;

use tililix_engine::unicode::props;

const CALLS: u64 = 4_000_000;
const MODES: [&str; 2] = ["bmp", "emoji"];
const CHILD_ENV: &str = "PROPS_GATE_CHILD";
const BASELINE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/data/props-instructions.baseline"
);

/// xorshift32: a fixed pseudo-random stream, so every run executes the same instructions.
fn next(state: &mut u32) -> u32 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

/// `calls` lookups: random BMP scalars, or random scalars of the emoji blocks.
fn workload(mode: &str, calls: u64) -> u32 {
    let (mut state, mut sum) = (0x9E37_79B9_u32, 0_u32);
    for _ in 0..calls {
        let r = next(&mut state);
        let cp = if mode == "bmp" {
            r & 0xFFFF
        } else {
            0x1F300 + (r & 0x3FF)
        };
        sum = sum.wrapping_add(u32::from(props(black_box(cp)).bits()));
    }
    sum
}

/// Instructions of one run of this test binary on `mode:calls`, or `None` without counters.
fn instructions(mode: &str, calls: u64) -> Option<u64> {
    let output = Command::new("perf")
        .args(["stat", "-x,", "-e", "instructions:u", "--"])
        .arg(std::env::current_exe().ok()?)
        .args([
            "--exact",
            "props_instruction_gate",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ENV, format!("{mode}:{calls}"))
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stderr);
    let line = text.lines().find(|l| l.contains("instructions:u"))?;
    line.split(',').next()?.trim().parse().ok()
}

#[test]
#[ignore = "local speed gate: needs perf and hardware counters"]
fn props_instruction_gate() {
    if let Ok(spec) = std::env::var(CHILD_ENV) {
        let (mode, calls) = spec.split_once(':').expect("mode:calls");
        black_box(workload(mode, calls.parse().expect("calls")));
        return;
    }
    let mut measured = Vec::new();
    for mode in MODES {
        let (Some(empty), Some(full)) = (instructions(mode, 0), instructions(mode, CALLS)) else {
            println!("not run here: no hardware counters");
            return;
        };
        let total = full.saturating_sub(empty);
        println!(
            "props_{mode}: {total} instructions for {CALLS} calls ({} per call)",
            total / CALLS
        );
        measured.push((mode, total));
    }
    let recorded = fs::read_to_string(BASELINE).ok();
    if recorded.is_none() || std::env::var_os("RECORD_BASELINE").is_some() {
        let text: String = measured
            .iter()
            .map(|(mode, total)| format!("{mode}={total}\n"))
            .collect();
        fs::write(BASELINE, text).expect("write the baseline");
        println!("recorded the baseline in {BASELINE}");
        return;
    }
    for (mode, total) in measured {
        let baseline: u64 = recorded
            .as_deref()
            .and_then(|text| {
                text.lines()
                    .find_map(|l| l.strip_prefix(&format!("{mode}=")))
            })
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no baseline for {mode}"));
        assert!(
            total <= baseline * 103 / 100,
            "props_{mode}: {total} instructions, baseline {baseline}"
        );
    }
}
