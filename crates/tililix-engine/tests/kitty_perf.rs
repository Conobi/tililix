//! Local speed report: base64 decode instructions per input byte (`perf stat -e instructions:u`).
//! Not run in CI; without hardware counters it says so and passes.
//!
//! Run: `cargo test --release -p tililix-engine --test kitty_perf -- --ignored --nocapture --test-threads=1`

use std::process::Command;

use tililix_engine::graphics::base64::B64Stream;

const MIB: usize = 1 << 20;

fn counters_available() -> bool {
    let paranoid = std::fs::read_to_string("/proc/sys/kernel/perf_event_paranoid")
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok());
    matches!(paranoid, Some(level) if level <= 1)
        && Command::new("perf").arg("--version").output().is_ok()
}

/// User-space instructions of one run of this test binary on `workload` with `rounds` rounds.
fn instructions(workload: &str, rounds: u32) -> Option<u64> {
    let exe = std::env::current_exe().ok()?;
    let out = Command::new("perf")
        .args(["stat", "-x,", "-e", "instructions:u", "--"])
        .arg(exe)
        .args(["--ignored", "--exact", workload, "--test-threads=1"])
        .env("KITTY_PERF_ROUNDS", rounds.to_string())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    let line = text.lines().find(|l| l.contains("instructions:u"))?;
    line.split(',').next()?.trim().parse().ok()
}

/// The child process: decodes 1 MiB of base64 text `KITTY_PERF_ROUNDS` times.
#[test]
#[ignore = "child of the instruction-count report"]
fn base64_decode_workload() {
    let rounds: u32 = std::env::var("KITTY_PERF_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let text: Vec<u8> = (0..MIB).map(|i| alphabet[(i * 7) % 64]).collect();
    let mut out = Vec::with_capacity(B64Stream::max_decoded(MIB));
    for _ in 0..rounds {
        out.clear();
        let mut stream = B64Stream::new();
        stream
            .feed(std::hint::black_box(&text), &mut out)
            .expect("valid base64");
        stream.finish(&mut out).expect("complete");
        std::hint::black_box(&out);
    }
}

#[test]
#[ignore = "local speed report: needs perf and perf_event_paranoid <= 1"]
fn base64_decode_instructions_per_byte() {
    if !counters_available() {
        println!("not run here: no hardware counters (perf missing or perf_event_paranoid > 1)");
        return;
    }
    let (Some(base), Some(full)) = (
        instructions("base64_decode_workload", 0),
        instructions("base64_decode_workload", 20),
    ) else {
        println!("not run here: perf stat produced no instruction count");
        return;
    };
    let per_byte = full.saturating_sub(base) as f64 / (20.0 * MIB as f64);
    println!("base64 decode: {per_byte:.2} instructions per input byte (baseline {base}, with 20 MiB {full})");
    assert!(
        per_byte <= 24.0,
        "{per_byte:.2} instructions per byte is far above the table-lookup decoder"
    );
}

/// The child process: decodes 1 MiB of whitespace-wrapped (`QUJD `) or all-blank payload
/// `KITTY_PERF_ROUNDS` times through the whitespace-skipping decoder.
fn skipping_workload(blank: bool) {
    let rounds: u32 = std::env::var("KITTY_PERF_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let text: Vec<u8> = if blank {
        vec![b' '; MIB]
    } else {
        b"QUJD ".repeat(MIB / 5)
    };
    let mut out = Vec::with_capacity(B64Stream::max_decoded(MIB));
    for _ in 0..rounds {
        out.clear();
        let mut stream = B64Stream::skipping_whitespace();
        stream
            .feed(std::hint::black_box(&text), &mut out)
            .expect("valid base64");
        stream.finish(&mut out).expect("complete");
        std::hint::black_box(&out);
    }
}

#[test]
#[ignore = "child of the instruction-count report"]
fn base64_spaced_workload() {
    skipping_workload(false);
}

#[test]
#[ignore = "child of the instruction-count report"]
fn base64_blank_workload() {
    skipping_workload(true);
}

/// Work counter for the whitespace-skipping decoder: a payload wrapped in spaces, or made of
/// them, must cost a bounded number of instructions per input byte, as a quadratic rescan of the
/// run after each stop would not.
#[test]
#[ignore = "local speed report: needs perf and perf_event_paranoid <= 1"]
fn whitespace_skipping_decode_is_linear_in_instructions() {
    if !counters_available() {
        println!("not run here: no hardware counters (perf missing or perf_event_paranoid > 1)");
        return;
    }
    for child in ["base64_spaced_workload", "base64_blank_workload"] {
        let (Some(base), Some(full)) = (instructions(child, 0), instructions(child, 20)) else {
            println!("not run here: perf stat produced no instruction count");
            return;
        };
        let per_byte = full.saturating_sub(base) as f64 / (20.0 * MIB as f64);
        println!("{child}: {per_byte:.2} instructions per input byte");
        assert!(
            per_byte <= 100.0,
            "{child}: {per_byte:.2} instructions per byte is not linear work"
        );
    }
}
