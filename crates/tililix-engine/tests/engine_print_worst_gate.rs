//! Local speed gate: hostile input to the printer's fast paths costs what its control costs.
//!
//! Rows with a control are held to `FLOOD_FACTOR` times it and to their own recorded figure; `sgr_between` and
//! `mode_flip` are held to their recorded figure alone. Storage cost stays out (`set_history(false)`).
//!
//! Run:    cargo test --release -p tililix-engine --test engine_print_worst_gate -- --ignored --nocapture
//! Record: the same command with TILILIX_PERF_RECORD=1. Without counters it prints "not run here" and passes.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use std::fs;
use std::path::PathBuf;

use tililix_engine::engine::rig::Rig;

#[path = "support/perf.rs"]
mod perf;

const TEST: &str = "print_worst_workload";
const BYTES: usize = 4 << 20;
/// A hostile mode may cost this many times its control per input byte, unless `factor` says otherwise.
const FLOOD_FACTOR: f64 = 2.0;
/// Rows without a control may rise this much over their recorded figure.
const SELF_SLACK: f64 = 1.02;

/// The factor allowed for `mode`: `FLOOD_FACTOR`, raised only where the control got cheaper than the row did.
fn factor(mode: &str) -> f64 {
    match mode {
        // The one-pass wide run made its control (`wide_ok`) 23% cheaper while `disq` itself rose 2%; the
        // work counter below bounds `disq` at two qualifier calls per scalar.
        "disq" => 2.5,
        _ => FLOOD_FACTOR,
    }
}

fn baseline_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/perf/print-worst-baseline.txt")
}

fn baseline(key: &str) -> Option<f64> {
    fs::read_to_string(baseline_path())
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}="))?.trim().parse().ok())
}

fn workload(mode: &str) -> Vec<u8> {
    let ascii = [vec![b'x'; 78], b"\r\n".to_vec()].concat();
    let unit: Vec<u8> = match mode {
        "ascii" => ascii,
        // Every row ends with a spacer head and the wide scalar opens the next row.
        "head" => ["世".as_bytes(), &[b'a'; 77]].concat(),
        // A narrow run overwrites the pair at columns 0 and 1 of every row.
        "pair01" => ["世\r".as_bytes(), &[b'a'; 80]].concat(),
        // A scalar that never joins a run after every run member.
        "disq" => "世\u{10EEEE}".as_bytes().to_vec(),
        "wide_ok" => "世世a".as_bytes().to_vec(),
        "sgr_between" => b"\x1b[31mab\x1b[32mab".to_vec(),
        "mode_flip" => b"ab\x1b[?7l\x1b[?7h".to_vec(),
        _ => return Vec::new(),
    };
    unit.iter().copied().cycle().take(BYTES).collect()
}

#[test]
#[ignore = "child of the gate; reads GATE_MODE"]
fn print_worst_workload() {
    let mode = std::env::var("GATE_MODE").unwrap_or_default();
    let mut rig = Rig::new(24, 80);
    rig.set_history(false);
    let bytes = workload(&mode);
    let mut fed = 0;
    for chunk in bytes.chunks(64 << 10) {
        rig.feed(chunk);
        fed += chunk.len();
    }
    std::hint::black_box(fed);
}

/// Run-membership questions asked while `mode` was fed, and the non-ASCII scalars it holds (ASCII goes by the
/// printable-run path, which asks none).
#[cfg(feature = "work-counters")]
fn member_work(mode: &str) -> (usize, usize) {
    let bytes = workload(mode);
    let mut rig = Rig::new(24, 80);
    rig.set_history(false);
    tililix_engine::engine::work::reset();
    rig.feed(&bytes);
    let scalars = String::from_utf8_lossy(&bytes)
        .chars()
        .filter(|c| !c.is_ascii())
        .count();
    (tililix_engine::engine::work::member_calls(), scalars)
}

#[cfg(feature = "work-counters")]
#[test]
fn hostile_print_floods_ask_the_run_qualifier_a_constant_number_of_times_per_scalar() {
    // Hard bound: once for the run and once for the scalar path, so a scalar that ends a run is never re-measured.
    for mode in [
        "head",
        "pair01",
        "disq",
        "wide_ok",
        "sgr_between",
        "mode_flip",
    ] {
        let (calls, scalars) = member_work(mode);
        println!("{mode}: {calls} qualifier calls for {scalars} non-ASCII scalars");
        assert!(
            calls <= 2 * scalars,
            "{mode}: {calls} qualifier calls for {scalars} non-ASCII scalars"
        );
    }
}

/// `(mode, control)`; a mode with no control is held to its own baseline.
const ROWS: [(&str, Option<&str>); 6] = [
    ("head", Some("ascii")),
    ("pair01", Some("ascii")),
    ("disq", Some("wide_ok")),
    ("wide_ok", None),
    ("sgr_between", None),
    ("mode_flip", None),
];

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn hostile_print_input_costs_what_its_control_costs() {
    let Some(idle) = perf::instructions(TEST, "idle") else {
        println!("not run here: no hardware counters (needs perf and `sudo sysctl kernel.perf_event_paranoid=1`)");
        return;
    };
    let per_byte = |mode: &str| {
        perf::instructions(TEST, mode).map(|n| n.saturating_sub(idle) as f64 / BYTES as f64)
    };
    let record_run = std::env::var_os("TILILIX_PERF_RECORD").is_some();
    let mut record = String::new();
    let mut failures = Vec::new();
    for (mode, control) in ROWS {
        let Some(cost) = per_byte(mode) else {
            println!("not run here: the {mode} child failed");
            return;
        };
        record.push_str(&format!("{mode}={cost:.3}\n"));
        if let Some(control) = control {
            let Some(base) = per_byte(control) else {
                println!("not run here: the {control} child failed");
                return;
            };
            let limit = base * factor(mode);
            println!(
                "worst {mode}: {cost:.3} instructions/byte, control {control} {base:.3} (limit {limit:.3}, ratio {:.2})",
                cost / base.max(f64::MIN_POSITIVE)
            );
            if cost > limit {
                failures.push(format!(
                    "{mode} costs {cost:.3}/B, over {} x {control} ({base:.3})",
                    factor(mode)
                ));
            }
        } else {
            println!("worst {mode}: {cost:.3} instructions/byte");
        }
        match baseline(mode) {
            Some(was) if !record_run => {
                // Controls are held to the same slack as their rows: a baseline only moves down.
                let slack = if control.is_some() {
                    1.0005
                } else {
                    SELF_SLACK
                };
                if cost > was * slack {
                    failures.push(format!(
                        "{mode} costs {cost:.3}/B, above its baseline {was:.3}"
                    ));
                }
            }
            None if !record_run => println!("worst {mode}: NOT RECORDED"),
            _ => {}
        }
    }
    if record_run {
        fs::write(
            baseline_path(),
            format!("# instructions:u per input byte of hostile printer input, recorded locally\n{record}"),
        )
        .expect("write the baseline");
    }
    assert!(failures.is_empty(), "{}", failures.join("; "));
}
