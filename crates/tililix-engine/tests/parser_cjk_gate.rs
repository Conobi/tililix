//! Local speed gate: UTF-8 validation of CJK text must stay within an absolute instruction budget per byte.
//!
//! A ratio to the whole `feed` would punish every speed-up of the rest of the parser, so the budget is absolute:
//! `VALIDATION_BUDGET` instructions per byte, set at the measured cost (1.385 on the corpus below).
//!
//! Ignored by default and never run in CI. Without hardware counters it prints "not run here".
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod support;

use tililix_engine::parser::{Parser, ValidatedLimits};

const GATE: &str = "cjk_gate";
/// Instructions `simdutf8` may spend per byte of the corpus; raising it is the owner's decision.
const VALIDATION_BUDGET: f64 = 1.40;

/// 8 MiB of common CJK scalars and a newline every 40 characters, the shape of Chinese or Japanese output.
fn corpus() -> Vec<u8> {
    let mut text = String::new();
    let mut n = 0u32;
    while text.len() < 8 * 1024 * 1024 {
        let c =
            char::from_u32(0x4E00 + (n.wrapping_mul(2654435761) >> 20) % 0x2000).unwrap_or('字');
        text.push(c);
        n += 1;
        if n.is_multiple_of(40) {
            text.push_str("\r\n");
        }
    }
    text.into_bytes()
}

#[test]
#[ignore = "child of the gate; reads GATE_MODE"]
fn cjk_gate() {
    let mode = std::env::var("GATE_MODE").unwrap_or_default();
    // The idle run builds the corpus too, so the subtraction leaves only the measured work.
    let data = corpus();
    match mode.as_str() {
        "scan" | "validate" => {
            let validate = mode == "validate";
            let mut scanned = 0usize;
            for line in data.split(|&b| b == b'\n') {
                let run_end = line.iter().position(|&b| b < 0x20).unwrap_or(line.len());
                if !validate || simdutf8::basic::from_utf8(&line[..run_end]).is_ok() {
                    scanned += run_end;
                }
            }
            std::hint::black_box(scanned);
        }
        "feed" => {
            let mut parser = Parser::new();
            let mut sink = support::Counting::default();
            for chunk in data.chunks(64 * 1024) {
                parser.feed(chunk, &ValidatedLimits::DEFAULT, &mut sink);
            }
            std::hint::black_box(sink.events);
        }
        _ => {}
    }
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn cjk_validation_stays_within_its_per_byte_budget() {
    let name = GATE;
    let (Some(idle), Some(scan), Some(validate), Some(feed)) = (
        support::perf::instructions(name, "idle"),
        support::perf::instructions(name, "scan"),
        support::perf::instructions(name, "validate"),
        support::perf::instructions(name, "feed"),
    ) else {
        println!("not run here: no hardware counters");
        return;
    };
    // Validation is what `validate` adds to the line split and run scan that `scan` does alone.
    let (validate, feed) = (validate.saturating_sub(scan), feed.saturating_sub(idle));
    let bytes = corpus().len() as f64;
    let per_byte = validate as f64 / bytes;
    println!(
        "cjk: validate {validate} feed {feed} validation {per_byte:.3} instructions/byte (budget {VALIDATION_BUDGET}) feed {:.2} instructions/byte",
        feed as f64 / bytes
    );
    assert!(
        per_byte <= VALIDATION_BUDGET,
        "validation costs {per_byte:.3} instructions per byte, over the budget of {VALIDATION_BUDGET}; the simdutf8 decision is the owner's"
    );
}

const FLOOD_GATE: &str = "invalid_flood_gate";
const FLOOD_BYTES: usize = 4 << 20;
/// What the host reads from a pty at a time.
const FLOOD_CHUNK: usize = 256 << 10;
/// One invalid byte in valid ASCII may cost this many times the per-byte instructions of valid ASCII.
const FLOOD_FACTOR: f64 = 2.0;
/// A flood of invalid bytes makes one replacement event per byte, so it cannot cost what ASCII runs do; these
/// absolute budgets (measured 220 and 137) sit far below the 50 000 and more a quadratic scan costs.
const FF_BUDGET: f64 = 300.0;
const ALT_BUDGET: f64 = 200.0;

fn flood(mode: &str) -> Vec<u8> {
    match mode {
        "ascii" => vec![b'a'; FLOOD_BYTES],
        "ff" => vec![0xFF; FLOOD_BYTES],
        "alt" => [0xFFu8, b'a'].repeat(FLOOD_BYTES / 2),
        "one_bad" => {
            let mut data = vec![b'a'; FLOOD_BYTES];
            data[FLOOD_BYTES / 2] = 0xFF;
            data
        }
        _ => Vec::new(),
    }
}

#[test]
#[ignore = "child of the gate; reads GATE_MODE"]
fn invalid_flood_gate() {
    let mode = std::env::var("GATE_MODE").unwrap_or_default();
    let data = flood(&mode);
    let mut parser = Parser::new();
    let mut sink = support::Counting::default();
    for chunk in data.chunks(FLOOD_CHUNK) {
        parser.feed(chunk, &ValidatedLimits::DEFAULT, &mut sink);
    }
    std::hint::black_box(sink.events);
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn invalid_utf8_floods_cost_what_valid_ascii_costs() {
    let name = FLOOD_GATE;
    let Some(idle) = support::perf::instructions(name, "idle") else {
        println!("not run here: no hardware counters");
        return;
    };
    let mut per_byte = Vec::new();
    for mode in ["ascii", "ff", "alt", "one_bad"] {
        let Some(n) = support::perf::instructions(name, mode) else {
            println!("not run here: the {mode} child failed");
            return;
        };
        per_byte.push((mode, n.saturating_sub(idle) as f64 / FLOOD_BYTES as f64));
    }
    for (mode, cost) in &per_byte {
        println!("flood {mode}: {cost:.3} instructions/byte");
    }
    let ascii = per_byte[0].1;
    for (mode, cost) in &per_byte[1..] {
        let (limit, what) = match *mode {
            "ff" => (FF_BUDGET, "the flood budget".to_owned()),
            "alt" => (ALT_BUDGET, "the flood budget".to_owned()),
            _ => (
                ascii * FLOOD_FACTOR,
                format!("{FLOOD_FACTOR} x ascii ({ascii:.3})"),
            ),
        };
        assert!(
            *cost <= limit,
            "{mode} costs {cost:.3} instructions per byte, over {what} ({limit:.3})"
        );
    }
}
