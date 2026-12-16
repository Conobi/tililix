//! First speed measurement: the engine's parse-and-print path against libghostty on the harness's own shapes.
//!
//! Run: cargo test --release --manifest-path conformance/Cargo.toml --test speed_printer -- --ignored --nocapture
//! Needs `perf` and `perf_event_paranoid <= 1`; without counters it prints "not run here" and passes. The numbers
//! are for the report; the pass/fail limits are the harness's (1.0 for ascii-flood, 1.25 for the rest). The Rig
//! includes the parser and decoder, as the oracle includes its stream parser.

use std::process::Command;
use tililix_conformance::oracle::OracleSubject;
use tililix_conformance::shapes::generate;
use tililix_conformance::speed::{judge, parse_perf_csv, SpeedResult};
use tililix_conformance::subject::{Subject, SubjectNew};
use tililix_conformance::types::{Size, SubjectConfig};
use tililix_engine::engine::rig::Rig;

const SHAPES: [&str; 7] = [
    "ascii-flood",
    "sgr-heavy",
    "cup-heavy",
    "wide-heavy",
    "scroll-region-heavy",
    "combining-flood",
    "zwj-flood",
];
const LEN: usize = 4 << 20;

/// Mode 2027 on, then `base` followed by `unit` repeated `per_cell` times, again and again, until `len` bytes.
fn flood(base: &str, unit: &str, per_cell: usize, len: usize) -> Vec<u8> {
    let mut out = String::from("\x1b[?2027h");
    while out.len() < len {
        out.push_str(base);
        for _ in 0..per_cell {
            out.push_str(unit);
        }
    }
    out.into_bytes()
}

#[test]
#[ignore = "child of the speed comparison"]
fn speed_child() {
    let subject = std::env::var("SPEED_SUBJECT").unwrap_or_default();
    let shape = std::env::var("SPEED_SHAPE").unwrap_or_default();
    let reads_input = subject != "dump" && std::env::var("SPEED_INPUT").is_ok();
    let bytes = match shape.as_str() {
        "idle" => Vec::new(),
        _ if reads_input => Vec::new(),
        // One cell with a growing cluster (mode 2027 on), then a fresh cell every 200 scalars.
        "combining-flood" => flood("e", "\u{301}", 200, LEN),
        "zwj-flood" => flood("\u{1F468}", "\u{200D}\u{1F469}", 100, LEN),
        _ => generate(&shape, 1, LEN).expect("a known shape"),
    };
    // Profiling: `SPEED_INPUT=<file>` with subject `dump` writes the shape there, and any other subject reads it
    // back instead of generating, so a profile holds only the subject's own work.
    let bytes = match std::env::var("SPEED_INPUT") {
        Ok(path) if subject == "dump" => {
            std::fs::write(&path, &bytes).expect("a writable path");
            Vec::new()
        }
        Ok(path) => std::fs::read(path).expect("a readable file"),
        Err(_) => bytes,
    };
    match subject.as_str() {
        "generate" | "dump" => {}
        "oracle" => {
            let mut o = OracleSubject::new(Size::new(24, 80), &SubjectConfig::default());
            bytes.chunks(64 << 10).for_each(|c| o.feed(c));
        }
        _ => {
            let mut rig = Rig::new(24, 80);
            bytes.chunks(64 << 10).for_each(|c| rig.feed(c));
        }
    }
}

fn counted(subject: &str, shape: &str) -> Option<u64> {
    let exe = std::env::current_exe().ok()?;
    let out = Command::new("perf")
        .args(["stat", "-x,", "-e", "instructions:u", "--"])
        .arg(exe)
        .args(["--ignored", "--exact", "speed_child", "--nocapture", "--test-threads=1"])
        .env("SPEED_SUBJECT", subject)
        .env("SPEED_SHAPE", shape)
        .output()
        .ok()?;
    parse_perf_csv(&String::from_utf8_lossy(&out.stderr)).ok()
}

#[test]
#[ignore = "local speed comparison: needs perf and perf_event_paranoid <= 1"]
fn engine_against_libghostty_per_shape() {
    let (Some(idle_o), Some(idle_e)) = (counted("oracle", "idle"), counted("engine", "idle")) else {
        println!("not run here: no hardware counters (needs perf and `sudo sysctl kernel.perf_event_paranoid=1`)");
        return;
    };
    for shape in SHAPES {
        let (Some(o), Some(e)) = (counted("oracle", shape), counted("engine", shape)) else {
            println!("not run here: the {shape} child failed");
            return;
        };
        // Both children generate the shape first; that cost is counted once more here and subtracted.
        let Some(generated) = counted("generate", shape) else {
            println!("not run here: the {shape} generation child failed");
            return;
        };
        let _ = (idle_o, idle_e);
        let (o, e) = (o.saturating_sub(generated) as f64, e.saturating_sub(generated) as f64);
        let verdict = match judge(shape, o, e) {
            SpeedResult::Pass { .. } => "PASS",
            SpeedResult::Fail { .. } => "FAIL",
            _ => "not evaluated",
        };
        println!("{shape}: oracle {o:.0}, engine {e:.0}, ratio {:.2} -> {verdict}", e / o.max(1.0));
    }
    println!("skipped (OSC or alternate screen, not run by the test dispatcher): alt-screen-app, prompt-redraw, status-line");
}
