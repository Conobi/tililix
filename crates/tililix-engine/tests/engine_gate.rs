//! Whole front end: `Engine::feed` against parser plus decoder alone, in instruction counts.
//!
//! Run:    cargo test --release -p tililix-engine --test engine_gate -- --ignored --nocapture
//! Record: the same command with TILILIX_PERF_RECORD=1 (needs perf_event_paranoid <= 1).
//! Without counters it prints "not run here: no hardware counters" and passes; never run in CI.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod support;

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, EngineConfig};
use tililix_engine::parser::{Decoder, Event, Flow, Parser, Sink, ValidatedLimits};
use tililix_engine::storage::Size;

const GATE: &str = "wiring_gate";
const BASELINE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/perf/engine-wiring-baseline.txt"
);

fn corpus() -> Vec<u8> {
    support::mixed_corpus(24 << 20)
}

struct Decode<'d>(&'d mut Decoder);

impl Sink for Decode<'_> {
    fn event(&mut self, event: Event<'_>) -> Flow {
        std::hint::black_box(self.0.decode(event));
        Flow::Continue
    }
}

#[test]
#[ignore = "child of the gate; reads GATE_MODE"]
fn wiring_gate() {
    let mode = std::env::var("GATE_MODE").unwrap_or_default();
    let data = corpus();
    match mode.as_str() {
        "decode" => {
            let (mut parser, mut decoder) = (Parser::new(), Decoder::new());
            for chunk in data.chunks(16 * 1024) {
                parser.feed(chunk, &ValidatedLimits::DEFAULT, &mut Decode(&mut decoder));
            }
        }
        "engine" => {
            let mut e = Engine::with_config(EngineConfig::new(Size { rows: 24, cols: 80 }))
                .expect("engine");
            let mut fx = Effects::new(DrainBudget::DEFAULT);
            for chunk in data.chunks(16 * 1024) {
                e.feed(chunk, &mut fx);
                fx.clear();
            }
        }
        _ => {}
    }
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn engine_feed_stays_within_ten_percent_of_parse_and_decode() {
    let (Some(idle), Some(decode), Some(engine)) = (
        support::perf::instructions(GATE, "idle"),
        support::perf::instructions(GATE, "decode"),
        support::perf::instructions(GATE, "engine"),
    ) else {
        println!("not run here: no hardware counters");
        return;
    };
    let (decode, engine) = (decode.saturating_sub(idle), engine.saturating_sub(idle));
    let ratio = engine as f64 / decode as f64;
    println!("wiring: decode {decode} engine {engine} ratio {ratio:.3}");
    assert!(
        ratio < 1.10,
        "the wiring costs {:.1} percent over parse and decode",
        (ratio - 1.0) * 100.0
    );
    if std::env::var("TILILIX_PERF_RECORD").is_ok() {
        std::fs::write(
            BASELINE,
            format!("# instructions:u of the release test binary, recorded locally\nengine_feed_24_mib={engine}\n"),
        )
        .expect("write the baseline");
    } else if let Ok(text) = std::fs::read_to_string(BASELINE) {
        let base: u64 = text
            .lines()
            .find_map(|l| l.strip_prefix("engine_feed_24_mib=")?.trim().parse().ok())
            .expect("a recorded baseline");
        assert!(
            engine as f64 <= base as f64 * 1.03,
            "engine feed {engine} over baseline {base} x 1.03"
        );
    }
}

#[test]
fn fast_csi_share_through_the_engine() {
    let mut e =
        Engine::with_config(EngineConfig::new(Size { rows: 24, cols: 80 })).expect("engine");
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let sgr = b"\x1b[1;38;2;12;34;56mtext\x1b[0m\x1b[12;40H".repeat(200_000);
    for chunk in sgr.chunks(16 * 1024) {
        e.feed(chunk, &mut fx);
        fx.clear();
    }
    let s = e.parser_stats();
    let share = s.fast_csi as f64 / (s.fast_csi + s.slow_csi) as f64;
    assert!(share > 0.99, "fast CSI share {share}");
}
