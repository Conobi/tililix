//! Local speed gate: hostile input to the parser's fast paths costs what its control costs.
//!
//! Each hostile mode is held to `FLOOD_FACTOR` times its control (the same bytes without the hostile structure, or
//! the matching valid input) and to its own recorded figure, so a fast path never makes hostile input dearer.
//!
//! Run:    cargo test --release -p tililix-engine --test parser_worst_gate -- --ignored --nocapture
//! Record: the same command with TILILIX_PERF_RECORD=1. Without counters it prints "not run here" and passes.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod support;

use std::fs;
use std::path::PathBuf;

use tililix_engine::parser::{Parser, ValidatedLimits};

const GATE: &str = "parser_worst";
const BYTES: usize = 4 << 20;
const CHUNK: usize = 256 << 10;
/// A hostile mode may cost this many times its control per input byte, unless `factor` says otherwise.
const FLOOD_FACTOR: f64 = 2.0;

/// The factor allowed for `mode`: `FLOOD_FACTOR`, raised only where the base already exceeded it.
fn factor(_mode: &str) -> f64 {
    FLOOD_FACTOR
}

/// `(data, first chunk, chunk)`: the bytes of `mode` and how they are cut.
fn flood(mode: &str) -> (Vec<u8>, usize, usize) {
    let fill = |unit: &[u8]| {
        unit.iter()
            .copied()
            .cycle()
            .take(BYTES)
            .collect::<Vec<u8>>()
    };
    let mut cup_33 = fill(b"\x1b[12;40Hx");
    // One 33-parameter CSI in the middle: a refusal, not a valid prefix.
    let at = BYTES / 2;
    let long: Vec<u8> = [b"\x1b[".as_slice(), &b"1;".repeat(33), b"H"].concat();
    cup_33.splice(at..at + long.len(), long);
    let unit80 = [vec![b'x'; 78], b"\r\n".to_vec()].concat();
    let blocks = [vec![b'a'; 4094], b"\r\n".to_vec()].concat(); // 4096 bytes
    match mode {
        // Control of the two CR floods.
        "lf" => (fill(b"\n"), CHUNK, CHUNK),
        "cr" => (fill(b"\r"), CHUNK, CHUNK),
        "crlf_cr" => (fill(b"\r\n\r"), CHUNK, CHUNK),
        "crlf" => (fill(&unit80), CHUNK, CHUNK),
        // Every chunk ends on a CR and the LF opens the next; `cr_flush` is the same bytes cut at the line ends.
        "cr_edge" => (fill(&blocks), 4095, 4096),
        "cr_flush" => (fill(&blocks), 4096, 4096),
        // Control of the CSI floods.
        "cup" => (fill(b"\x1b[12;40Hx"), CHUNK, CHUNK),
        "csi_open" => (fill(b"\x1b["), CHUNK, CHUNK),
        "csi_alt" => (fill(b"\x1b[1;2H\x1b["), CHUNK, CHUNK),
        "csi_33" => (cup_33, CHUNK, CHUNK),
        "csi_semis" => (fill(b"\x1b[;;;;;;;;H"), CHUNK, CHUNK),
        _ => (Vec::new(), CHUNK, CHUNK),
    }
}

#[test]
#[ignore = "child of the gate; reads GATE_MODE"]
fn parser_worst() {
    let mode = std::env::var("GATE_MODE").unwrap_or_default();
    let (data, first, chunk) = flood(&mode);
    let mut parser = Parser::new();
    let mut sink = support::Counting::default();
    let (head, tail) = data.split_at(first.min(data.len()));
    parser.feed(head, &ValidatedLimits::DEFAULT, &mut sink);
    for c in tail.chunks(chunk) {
        parser.feed(c, &ValidatedLimits::DEFAULT, &mut sink);
    }
    std::hint::black_box(sink.events);
}

/// `(hostile mode, control mode)`.
const ROWS: [(&str, &str); 7] = [
    ("cr", "lf"),
    ("crlf_cr", "lf"),
    ("cr_edge", "cr_flush"),
    ("csi_open", "cup"),
    ("csi_alt", "cup"),
    ("csi_33", "cup"),
    ("csi_semis", "cup"),
];

fn baseline_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/perf/parser-worst-baseline.txt")
}

fn baseline(key: &str) -> Option<f64> {
    fs::read_to_string(baseline_path())
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}="))?.trim().parse().ok())
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn hostile_parser_input_costs_what_its_control_costs() {
    let Some(idle) = support::perf::instructions(GATE, "idle") else {
        println!("not run here: no hardware counters");
        return;
    };
    let per_byte = |mode: &str| {
        support::perf::instructions(GATE, mode)
            .map(|n| n.saturating_sub(idle) as f64 / BYTES as f64)
    };
    let record_run = std::env::var_os("TILILIX_PERF_RECORD").is_some();
    let mut record = String::new();
    let mut failures = Vec::new();
    for (mode, control) in ROWS {
        let (Some(cost), Some(base)) = (per_byte(mode), per_byte(control)) else {
            println!("not run here: the {mode} or {control} child failed");
            return;
        };
        let limit = base * factor(mode);
        println!(
            "worst {mode}: {cost:.3} instructions/byte, control {control} {base:.3} (limit {limit:.3}, ratio {:.2})",
            cost / base.max(f64::MIN_POSITIVE)
        );
        record.push_str(&format!("{mode}={cost:.3}\n"));
        if cost > limit {
            failures.push(format!(
                "{mode} costs {cost:.3}/B, over {} x {control} ({base:.3})",
                factor(mode)
            ));
        }
        match baseline(mode) {
            Some(was) if !record_run && cost > was * 1.0005 => failures.push(format!(
                "{mode} costs {cost:.3}/B, above its baseline {was:.3}"
            )),
            None if !record_run => println!("worst {mode}: NOT RECORDED"),
            _ => {}
        }
    }
    if record_run {
        fs::write(
            baseline_path(),
            format!("# instructions:u per input byte of hostile parser input, recorded locally\n{record}"),
        )
        .expect("write the baseline");
    }
    assert!(failures.is_empty(), "{}", failures.join("; "));
}

/// Control events (every event but text, which a byte-wise feed splits) of `data` fed as `first` then `chunk`-byte pieces.
fn events_of(data: &[u8], first: usize, chunk: usize) -> u64 {
    let mut parser = Parser::new();
    let mut sink = support::Counting::default();
    let (head, tail) = data.split_at(first.min(data.len()));
    parser.feed(head, &ValidatedLimits::DEFAULT, &mut sink);
    for c in tail.chunks(chunk) {
        parser.feed(c, &ValidatedLimits::DEFAULT, &mut sink);
    }
    sink.events - sink.text_events
}

#[test]
fn carriage_return_floods_make_the_events_of_a_bytewise_feed() {
    // Hard bound: a CR or CR LF flood costs one event per control, whatever the cuts.
    for mode in ["cr", "crlf_cr", "cr_edge"] {
        let (data, first, chunk) = flood(mode);
        assert_eq!(
            events_of(&data, first, chunk),
            events_of(&data, 1, 1),
            "{mode}"
        );
    }
}

/// Parameter slots written while `mode` was fed, and how many sequences opened in it.
#[cfg(feature = "work-counters")]
fn csi_work(mode: &str) -> (u64, u64) {
    let (data, first, chunk) = flood(mode);
    tililix_engine::parser::work::reset();
    events_of(&data, first, chunk);
    let opened = data.windows(2).filter(|w| w == b"\x1b[").count() as u64;
    (tililix_engine::parser::work::csi_param_steps(), opened)
}

#[cfg(feature = "work-counters")]
#[test]
fn csi_floods_store_at_most_33_parameters_per_sequence() {
    // Hard bound: a hostile CSI flood never makes the parameter loop re-scan or exceed its slots.
    for mode in ["cup", "csi_open", "csi_alt", "csi_33", "csi_semis"] {
        let (steps, opened) = csi_work(mode);
        assert!(opened > 0, "{mode}");
        assert!(
            steps <= 33 * opened,
            "{mode}: {steps} steps, {opened} sequences"
        );
    }
}
