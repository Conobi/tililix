//! Counter-based checks of the parse paths that need no clock: one text event per line, the fast CSI share.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod support;

use tililix_engine::parser::{Parser, ValidatedLimits};

#[test]
fn an_ascii_flood_makes_at_most_one_text_event_per_line() {
    let lines = support::ascii_lines(10_000);
    let mut parser = Parser::new();
    let mut sink = support::Counting::default();
    for chunk in lines.chunks(64 * 1024) {
        parser.feed(chunk, &ValidatedLimits::DEFAULT, &mut sink);
    }
    assert!(
        sink.text_events <= 10_000 + (lines.len() / (64 * 1024)) as u64 + 1,
        "{} text events",
        sink.text_events
    );
}

#[test]
fn sgr_in_large_chunks_takes_the_fast_path() {
    let mut input = Vec::new();
    for n in 0..50_000u32 {
        input.extend_from_slice(format!("\x1b[38;5;{};1m x", n % 256).as_bytes());
    }
    let mut parser = Parser::new();
    let mut sink = support::Counting::default();
    for chunk in input.chunks(16 * 1024) {
        parser.feed(chunk, &ValidatedLimits::DEFAULT, &mut sink);
    }
    let stats = parser.stats();
    let total = stats.fast_csi + stats.slow_csi;
    assert_eq!(total, 50_000);
    assert!(
        stats.fast_csi * 100 >= total * 99,
        "fast {} of {}",
        stats.fast_csi,
        total
    );
}
