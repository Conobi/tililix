//! Local speed gate, never run in CI: user-space instructions per capture under `perf stat`.
//! Without counters it prints "not run here" and passes.
//!
//! Run: cargo test --release -p tililix-engine --test readers_frame_gate -- --ignored --nocapture

mod frame_support;
#[path = "support/perf.rs"]
mod perf;

use frame_support::*;
use tililix_engine::readers::frame::Frame;

const CAPTURES: u64 = 20_000;
const FULL_CAPTURES: u64 = 2_000;

/// Budgets per size: the measured instructions per capture times 1.25, rounded up.
/// `(rows, cols, idle, scroll, full)`; measured 2026-12-16: 24x80 idle 6134, scroll 6618, full
/// 20459; 80x300 idle 19185, scroll 20228, full 91609.
const BUDGETS: [(u16, u16, u64, u64, u64); 2] = [
    (24, 80, 7_700, 8_300, 25_600),
    (80, 300, 24_000, 25_300, 114_600),
];

/// `GATE_MODE` is `kind:rows:cols`.
fn mode() -> (String, u16, u16) {
    let mode = std::env::var("GATE_MODE").unwrap_or_default();
    let mut parts = mode.split(':');
    let kind = parts.next().unwrap_or("").to_owned();
    let rows = parts.next().and_then(|v| v.parse().ok()).unwrap_or(24);
    let cols = parts.next().and_then(|v| v.parse().ok()).unwrap_or(80);
    (kind, rows, cols)
}

/// The child process: one workload per `GATE_MODE`.
#[test]
#[ignore = "child of the instruction-count gates"]
fn frame_workload() {
    let (kind, rows, cols) = mode();
    let mut rig = Rig::new(rows, cols);
    rig.apply(&Op::History(false)); // the gate measures the capture, not what the freeze does to the tables
    for r in 0..rows {
        rig.write(r, 0, "some text on every row");
    }
    let mut frame = Frame::new();
    rig.capture(&mut frame);
    match kind.as_str() {
        "idle" => {
            for _ in 0..CAPTURES {
                std::hint::black_box(rig.capture(&mut frame));
            }
        }
        "scroll" => {
            for _ in 0..CAPTURES {
                rig.scroll_up(1);
                std::hint::black_box(rig.capture(&mut frame));
            }
        }
        "scrollonly" => {
            for _ in 0..CAPTURES {
                rig.scroll_up(1);
            }
        }
        "full" => {
            for _ in 0..FULL_CAPTURES {
                frame.release();
                std::hint::black_box(rig.capture(&mut frame));
            }
        }
        _ => {}
    }
}

fn counted(kind: &str, rows: u16, cols: u16) -> Option<u64> {
    perf::instructions("frame_workload", &format!("{kind}:{rows}:{cols}"))
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn capture_instruction_budgets() {
    for (rows, cols, idle_budget, scroll_budget, full_budget) in BUDGETS {
        let (Some(setup), Some(idle), Some(scroll), Some(scrollonly), Some(full)) = (
            counted("setup", rows, cols),
            counted("idle", rows, cols),
            counted("scroll", rows, cols),
            counted("scrollonly", rows, cols),
            counted("full", rows, cols),
        ) else {
            println!(
                "not run here: no hardware counters (needs perf_event_paranoid <= 1 and perf)"
            );
            return;
        };
        let per_idle = idle.saturating_sub(setup) / CAPTURES;
        let per_scroll = scroll.saturating_sub(scrollonly) / CAPTURES;
        let per_full = full.saturating_sub(setup) / FULL_CAPTURES;
        println!(
            "{rows}x{cols}: idle {per_idle}, scroll {per_scroll}, full {per_full} instructions"
        );
        assert!(per_idle <= idle_budget, "idle {per_idle} > {idle_budget}");
        assert!(
            per_scroll <= scroll_budget,
            "scroll {per_scroll} > {scroll_budget}"
        );
        assert!(per_full <= full_budget, "full {per_full} > {full_budget}");
    }
}
