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
