//! Local speed gates, never run in CI. The gate counts `instructions:u` of a child run of
//! the workload under `perf stat`; without counters it prints "not run here" and passes.
//!
//! Run:    cargo test --release -p tililix-engine --test input_perf -- --ignored --nocapture --test-threads=1
//! Record: the same command with TILILIX_PERF_RECORD=1 (needs `perf_event_paranoid` <= 1).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use tililix_engine::input::classify_typed_text;
use tililix_engine::input::paste;

const CHILD: &str = "TILILIX_PERF_CHILD";
const RECORD: &str = "TILILIX_PERF_RECORD";
const KEY: &str = "paste_encode_10_mib";

fn baseline_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/perf/input-baseline.txt")
}

/// 10 MiB of mixed text through both paste modes.
fn workload() {
    let unit = "ls -la \u{9b}31m\x1b[201~ héllo\n\t日本語\r\n";
    let text = unit.repeat((10 << 20) / unit.len());
    std::hint::black_box(paste::encode(&text, true));
    std::hint::black_box(paste::encode(&text, false));
}

fn counted_instructions() -> Option<u64> {
    let exe = std::env::current_exe().ok()?;
    let out = Command::new("perf")
        .args(["stat", "-x,", "-e", "instructions:u", "--"])
        .arg(exe)
        .args([
            "--exact",
            "paste_encode_instruction_count",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .find(|l| l.contains("instructions:u"))
        .and_then(|l| l.split(',').next())
        .and_then(|n| n.trim().parse().ok())
}

fn read_baseline() -> Option<u64> {
    let text = fs::read_to_string(baseline_path()).ok()?;
    text.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        l.strip_prefix(&format!("{KEY}="))
            .and_then(|v| v.trim().parse().ok())
    })
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn paste_encode_instruction_count() {
    if std::env::var_os(CHILD).is_some() {
        workload();
        return;
    }
    let Some(now) = counted_instructions() else {
        println!("not run here: no hardware counters");
        return;
    };
    println!("{KEY}: {now} instructions:u");
    if std::env::var_os(RECORD).is_some() {
        let path = baseline_path();
        fs::create_dir_all(path.parent().expect("has a parent")).expect("create tests/perf");
        let body =
            format!("# instructions:u of the release test binary, recorded locally\n{KEY}={now}\n");
        fs::write(path, body).expect("write the baseline");
        return;
    }
    let base = read_baseline().expect("no baseline: record one with TILILIX_PERF_RECORD=1");
    assert!(
        now <= base + base * 3 / 100,
        "{now} instructions is more than 3% above the baseline {base}"
    );
}

/// Reported, never gated (a wall-clock figure varies 20 to 25 % between runs).
#[test]
#[ignore = "reported only"]
fn classify_typed_text_one_kib_commit_time() {
    let commit = "日本語 commit \u{85}text ".repeat(40);
    let rounds = 100_000_u32;
    let start = Instant::now();
    for _ in 0..rounds {
        std::hint::black_box(classify_typed_text(std::hint::black_box(&commit)));
    }
    let ns = start.elapsed().as_nanos() / u128::from(rounds);
    println!(
        "classify_typed_text, {} bytes: {ns} ns per call (target under 1000)",
        commit.len()
    );
}
