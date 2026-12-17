//! Local speed gate, never run in CI: user-space instructions per capture under `perf stat`.
//! Without counters it prints "not run here" and passes.
//!
//! Run: cargo test --release -p tililix-engine --test readers_view_gate -- --ignored --nocapture --test-threads=1

#[path = "support/perf.rs"]
mod perf;
mod view_support;

use tililix_engine::readers::frame::ViewRequest;
use tililix_engine::readers::view::TailCount;
use view_support::*;

const CAPTURES: u64 = 5_000;
const TAIL_LINES: usize = 100_000;
const LONG_CAPTURES: u64 = 20;

/// `(row, instructions per unit)`; every budget is the first measured value times 1.25, rounded
/// up to 100 (measured 2026-12-17).
const BUDGETS: [(&str, u64); 7] = [
    ("follow_history_scroll", 25900),
    ("view_idle_sealed", 15800),
    ("view_refill_sealed", 243400),
    ("view_refill_with_live", 236200),
    ("tail_per_line", 100),
    ("locate_long_line_near", 2_566_600),
    ("locate_long_line_far", 10_966_100),
];

fn kind() -> (String, bool) {
    let mode = std::env::var("GATE_MODE").unwrap_or_default();
    let (kind, bare) = mode.split_once(':').unwrap_or((mode.as_str(), ""));
    (kind.to_owned(), bare == "setup")
}

/// A rig with history on: 20,000 sealed lines under a 24 x 80 screen.
fn rig() -> VRig {
    let mut v = VRig::new(24, 80);
    v.lines(20_000, "row ");
    v.settle();
    v
}

/// The child process: one workload per `GATE_MODE` (`kind` or `kind:setup`, the same work
/// without the measured capture).
#[test]
#[ignore = "child of the instruction-count gate"]
fn view_workload() {
    let (kind, setup) = kind();
    let mut v = rig();
    let a = v.anchor_on_line(5_000);
    match kind.as_str() {
        "follow_history_scroll" => {
            v.capture();
            for _ in 0..CAPTURES {
                v.h.line("scrolling line");
                if !setup {
                    std::hint::black_box(v.capture());
                }
            }
        }
        "view_idle_sealed" => {
            v.capture_at(a, 40);
            for _ in 0..CAPTURES {
                if !setup {
                    std::hint::black_box(v.capture_at(a, 40));
                }
            }
        }
        "view_refill_sealed" => {
            for i in 0..CAPTURES {
                let top = v.anchor_on_line(5_000 + i % 1_000);
                if !setup {
                    std::hint::black_box(v.capture_at(top, 40));
                }
                v.h.s.untrack(top);
            }
        }
        "view_refill_with_live" => {
            let n = v.h.s.history_state().lines;
            let top = v.anchor_on_line(n - 10);
            for _ in 0..CAPTURES {
                v.h.line("changing");
                if !setup {
                    std::hint::black_box(v.capture_at(top, 40));
                }
            }
        }
        "tail_per_line" => {
            let mut p = VRig::new(24, 80);
            p.lines(TAIL_LINES, "t");
            let mut t = TailCount::default();
            if !setup {
                while !t.is_complete() {
                    t.advance(p.h.s.frozen(), 80, 2_048);
                }
            }
        }
        "locate_long_line_near" | "locate_long_line_far" => {
            // 4,096 placements on one 1,000,000-cell line, at its start or at its far end: the
            // lookups walk the line once, as far as the furthest of them
            let mut k = KRig::new(6, 20);
            let far = kind == "locate_long_line_far";
            if !far {
                for p in 1..=4_096_u32 {
                    k.place(p, 5);
                }
            }
            k.line(&"w".repeat(1_000_000));
            if far {
                k.rig().cur = 4;
                for p in 1..=4_096_u32 {
                    k.place(p, 5);
                }
                k.rig().cur = 5;
            }
            if far {
                // only the last row of the line stays in the grid; with more lines below it,
                // the placements could no longer reach the window and would cost no walk
                k.lines(5, "post ");
            }
            k.settle();
            for _ in 0..LONG_CAPTURES {
                if !setup {
                    std::hint::black_box(k.capture(ViewRequest::follow(6)));
                }
            }
        }
        _ => {}
    }
}

fn per_unit(row: &str) -> Option<u64> {
    let with = perf::instructions("view_workload", row)?;
    let setup = perf::instructions("view_workload", &format!("{row}:setup"))?;
    let units = match row {
        "tail_per_line" => TAIL_LINES as u64,
        "locate_long_line_near" | "locate_long_line_far" => LONG_CAPTURES,
        _ => CAPTURES,
    };
    Some(with.saturating_sub(setup) / units)
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn view_instruction_budgets() {
    for (row, budget) in BUDGETS {
        let Some(got) = per_unit(row) else {
            println!(
                "not run here: no hardware counters (needs perf_event_paranoid <= 1 and perf)"
            );
            return;
        };
        println!("{row}: {got} instructions");
        assert!(got <= budget, "{row}: {got} > {budget}");
    }
}
