//! Whole front end: `Engine::feed` in instruction counts, against an absolute per-KiB baseline (parse plus decode alone is reported).
//!
//! Run:    cargo test --release -p tililix-engine --test engine_gate -- --ignored --nocapture
//! Record: the same command with TILILIX_PERF_RECORD=1 (needs perf_event_paranoid <= 1).
//! Without counters it prints "not run here: no hardware counters" and passes; never run in CI.
#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

mod support;

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, EngineConfig, ViewScroll};
use tililix_engine::parser::{Decoder, Event, Flow, Parser, Sink, ValidatedLimits};
use tililix_engine::storage::Size;

/// The fixed table hash seed of this file's engines.
const SEED: std::num::NonZeroU64 = std::num::NonZeroU64::MIN;

const GATE: &str = "wiring_gate";
const BASELINE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/perf/engine-feed-baseline.txt"
);

/// The integer value of `key=<n>` in a baseline file; comment lines are skipped.
fn baseline_value(text: &str, key: &str) -> Option<u64> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('=')?.trim().parse().ok())
}

/// Rewrites `key` in the baseline file, keeping the other keys.
fn record(key: &str, value: u64) {
    let old = std::fs::read_to_string(BASELINE).unwrap_or_default();
    let mut keys: Vec<(String, u64)> = [
        "engine_feed_instr_per_kib",
        "scroll_view_pages_instr_per_tick",
        "scroll_view_tail_instr_per_tick",
    ]
    .iter()
    .filter_map(|k| Some((k.to_string(), baseline_value(&old, k)?)))
    .filter(|(k, _)| k != key)
    .collect();
    keys.push((key.to_string(), value));
    keys.sort();
    let body: String = keys.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    std::fs::write(
        BASELINE,
        format!("# instructions:u per KiB of input and per wheel tick, recorded locally\n{body}"),
    )
    .expect("write the baseline");
}

/// Wheel ticks the `scroll_view_tail` gate measures.
const TAIL_TICKS: u64 = 1_000;

/// An engine holding about 4 MiB of closed, unsealed history lines.
fn big_tail_engine() -> Engine {
    let mut e =
        Engine::with_config(EngineConfig::new(Size { rows: 24, cols: 80 }, SEED)).expect("engine");
    let mut fx = Effects::new(DrainBudget::DEFAULT);
    let line = format!("{}\r\n", "t".repeat(46)).into_bytes();
    let chunk: Vec<u8> = line
        .iter()
        .copied()
        .cycle()
        .take(line.len() * 1024)
        .collect();
    for _ in 0..(4 << 20) / chunk.len() {
        e.feed(&chunk, &mut fx);
        fx.clear();
    }
    e
}

#[test]
fn the_baseline_parser_reads_integers_and_skips_comments() {
    let t =
        "# recorded locally\nengine_feed_instr_per_kib=4321\nscroll_view_tail_instr_per_tick=77\n";
    assert_eq!(baseline_value(t, "engine_feed_instr_per_kib"), Some(4321));
    assert_eq!(
        baseline_value(t, "scroll_view_tail_instr_per_tick"),
        Some(77)
    );
    assert_eq!(baseline_value(t, "absent"), None);
    assert_eq!(
        baseline_value("engine_feed_instr_per_kib=x", "engine_feed_instr_per_kib"),
        None
    );
}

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
            let mut e = Engine::with_config(EngineConfig::new(Size { rows: 24, cols: 80 }, SEED))
                .expect("engine");
            let mut fx = Effects::new(DrainBudget::DEFAULT);
            for chunk in data.chunks(16 * 1024) {
                e.feed(chunk, &mut fx);
                fx.clear();
            }
        }
        // The wheel in a big unsealed tail: `*_setup` builds it and ticks once (the tail counter
        // fills on the first tick); `*_ticks` adds `TAIL_TICKS` more, so the difference is the ticks.
        // `tail` scrolls by lines, `pages` by the window height.
        "tail_setup" | "tail_ticks" | "pages_setup" | "pages_ticks" => {
            let by = if mode.starts_with("pages") {
                ViewScroll::Pages(-1)
            } else {
                ViewScroll::Lines(-1)
            };
            let mut e = big_tail_engine();
            std::hint::black_box(e.scroll_view(by));
            if mode.ends_with("ticks") {
                for _ in 0..TAIL_TICKS {
                    std::hint::black_box(e.scroll_view(by));
                }
            }
        }
        _ => {}
    }
}

/// Instructions per wheel tick of `mode` (`<mode>_setup` and `<mode>_ticks`), against `key` in the baseline.
fn wheel_gate(mode: &str, key: &str) {
    let (Some(setup), Some(ticks)) = (
        support::perf::instructions(GATE, &format!("{mode}_setup")),
        support::perf::instructions(GATE, &format!("{mode}_ticks")),
    ) else {
        println!("not run here: no hardware counters");
        return;
    };
    let per_tick = ticks.saturating_sub(setup) / TAIL_TICKS;
    println!("scroll_view {mode}: {per_tick} instructions per tick");
    if std::env::var("TILILIX_PERF_RECORD").is_ok() {
        record(key, per_tick);
    } else {
        let text = std::fs::read_to_string(BASELINE)
            .expect("an absolute baseline is recorded: run with TILILIX_PERF_RECORD=1");
        let base = baseline_value(&text, key).expect("a recorded wheel baseline");
        assert!(
            per_tick <= base + base / 33,
            "scroll_view {mode} {per_tick} per tick over baseline {base} x 1.03"
        );
    }
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn scroll_view_tail_stays_within_its_recorded_baseline() {
    wheel_gate("tail", "scroll_view_tail_instr_per_tick");
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn scroll_view_pages_stays_within_its_recorded_baseline() {
    wheel_gate("pages", "scroll_view_pages_instr_per_tick");
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn engine_feed_stays_within_its_recorded_baseline() {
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
    println!("wiring: decode {decode} engine {engine} ratio {ratio:.3} (reported, not a bound)");
    let per_kib = engine.saturating_mul(1024) / corpus().len() as u64;
    println!("engine feed: {per_kib} instructions per KiB");
    if std::env::var("TILILIX_PERF_RECORD").is_ok() {
        record("engine_feed_instr_per_kib", per_kib);
    } else {
        let text = std::fs::read_to_string(BASELINE)
            .expect("an absolute baseline is recorded: run with TILILIX_PERF_RECORD=1");
        let base = baseline_value(&text, "engine_feed_instr_per_kib").expect("a recorded baseline");
        assert!(
            per_kib <= base + base / 33,
            "engine feed {per_kib} per KiB over baseline {base} x 1.03"
        );
    }
}

#[test]
fn fast_csi_share_through_the_engine() {
    let mut e =
        Engine::with_config(EngineConfig::new(Size { rows: 24, cols: 80 }, SEED)).expect("engine");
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
