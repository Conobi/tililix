//! Local speed gate, never run in CI: user-space instructions of the copy under `perf stat`.
//! Without counters it prints "not run here" and passes.
//!
//! Run: cargo test --release -p tililix-engine --test readers_copy_gate -- --ignored --nocapture --test-threads=1

mod copy_support;
#[path = "support/perf.rs"]
mod perf;
mod selection_support;

use copy_support::*;
use selection_support::Pane;
use tililix_engine::readers::copy::{scrub, CopyLimits};

const TAKES: u64 = 2_000;
const TAIL_TAKES: u64 = 20;
const TAIL_LINES: usize = 350_000;
const SEALED_LINES: usize = 200_000;
const SEALED_WIDTH: usize = 79;
const SCRUBS: u64 = 50;
const SCRUB_BYTES: usize = 1 << 20;

/// Instructions, the measured value times 1.25 rounded up: `(take on live rows, take with a 7 MB
/// unsealed tail, finish per output byte, clean scrub per byte, scrub per byte with a C1 scalar
/// every 64 bytes)`. Measured: 496,626; 18,696,827 (one cut of 1.25 MiB of closed lines under the
/// lock, whatever the tail); 102; 12; 14.
const BUDGETS: (u64, u64, u64, u64, u64) = (620_783, 23_371_034, 128, 15, 18);

fn mode() -> String {
    std::env::var("GATE_MODE").unwrap_or_default()
}

/// A 300x80 pane with 200 text lines and a 40-row selection.
fn live_pane() -> Pane {
    let mut p = Pane::new(80, 300);
    p.lines(200, "some text on every row ");
    select_live(&mut p, (10, 0), (49, 40));
    p
}

/// A pane whose closed, unsealed tail holds about 7 MB, with a selection that starts in it.
fn tail_pane() -> Pane {
    let mut p = Pane::new(80, 300);
    p.feed(&"some text on every row\r\n".repeat(TAIL_LINES));
    let hs = p.screen().history_state();
    assert!(
        hs.sealed_end < hs.frozen_end,
        "the tail has closed lines that are not sealed"
    );
    let k = hs.sealed_end.get() - p.first_line().get();
    select(&mut p, (k, 0), (k + 100, 5));
    p
}

/// 16 MiB of sealed history in small blocks, selected whole.
fn sealed_pane() -> Pane {
    let mut p = Pane::new(5, 200).small_blocks();
    let line = format!("{}\r\n", "r".repeat(SEALED_WIDTH));
    p.feed(&line.repeat(SEALED_LINES));
    p.settle();
    select(&mut p, (0, 0), (SEALED_LINES as u64 - 1, u32::MAX));
    p
}

/// The child process: one workload per `GATE_MODE`.
#[test]
#[ignore = "child of the instruction-count gates"]
fn copy_workload() {
    let kind = mode();
    match kind.as_str() {
        "setup_live" => {
            live_pane();
        }
        "take_live" => {
            let mut p = live_pane();
            for _ in 0..TAKES {
                std::hint::black_box(take(&mut p, CopyLimits::default()).ok());
            }
        }
        "setup_tail" => {
            tail_pane();
        }
        "take_tail" => {
            let mut p = tail_pane();
            for _ in 0..TAIL_TAKES {
                std::hint::black_box(take(&mut p, CopyLimits::default()).ok());
            }
        }
        "setup_sealed" => {
            sealed_pane();
        }
        "finish_sealed" => {
            let mut p = sealed_pane();
            let text = copy_text(&mut p).expect("a copy").expect("text");
            assert_eq!(text.len(), SEALED_LINES * SEALED_WIDTH + SEALED_LINES - 1);
        }
        "scrub_clean" | "scrub_dirty" => {
            let mut text = "abcdefghijklmnopqrstuvwxyz0123456789 ".repeat(SCRUB_BYTES / 37 + 1);
            text.truncate(SCRUB_BYTES);
            if kind == "scrub_dirty" {
                text = text
                    .as_bytes()
                    .chunks(63)
                    .map(|c| format!("{}\u{9b}", String::from_utf8_lossy(c)))
                    .collect();
            }
            let mut scratch = String::new();
            for _ in 0..SCRUBS {
                std::hint::black_box(scrub(&text, true, &mut scratch).len());
            }
        }
        _ => {}
    }
}

fn counted(kind: &str) -> Option<u64> {
    perf::instructions("copy_workload", kind)
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn copy_instruction_budgets() {
    let kinds = [
        "setup_live",
        "take_live",
        "setup_tail",
        "take_tail",
        "setup_sealed",
        "finish_sealed",
        "scrub_clean",
        "scrub_dirty",
    ];
    let counts: Vec<Option<u64>> = kinds.iter().map(|k| counted(k)).collect();
    let [Some(setup_live), Some(take_live), Some(setup_tail), Some(take_tail), Some(setup_sealed), Some(finish), Some(clean), Some(dirty)] =
        counts[..]
    else {
        println!("not run here: no hardware counters (needs perf_event_paranoid <= 1 and perf)");
        return;
    };
    let per_take_live = take_live.saturating_sub(setup_live) / TAKES;
    let per_take_tail = take_tail.saturating_sub(setup_tail) / TAIL_TAKES;
    let out_bytes = (SEALED_LINES * (SEALED_WIDTH + 1)) as u64;
    let per_finish_byte = finish.saturating_sub(setup_sealed) / out_bytes;
    // the scrub children share one allocation and loop setup; both are measured against a bare run
    let bytes = SCRUBS * SCRUB_BYTES as u64;
    let per_clean_byte = clean / bytes;
    let per_dirty_byte = dirty / bytes;
    println!("take on live rows: {per_take_live} instructions");
    println!("take with a 7 MB unsealed tail: {per_take_tail} instructions");
    println!(
        "finish over 16 MiB of sealed history: {per_finish_byte} instructions per output byte"
    );
    println!(
        "scrub: clean {per_clean_byte}, with a C1 scalar every 64 bytes {per_dirty_byte} per byte"
    );
    assert!(
        per_take_live <= BUDGETS.0,
        "take {per_take_live} > {}",
        BUDGETS.0
    );
    assert!(
        per_take_tail <= BUDGETS.1,
        "take with a tail {per_take_tail} > {}",
        BUDGETS.1
    );
    assert!(
        per_finish_byte <= BUDGETS.2,
        "finish {per_finish_byte} > {}",
        BUDGETS.2
    );
    assert!(
        per_clean_byte <= BUDGETS.3,
        "clean scrub {per_clean_byte} > {}",
        BUDGETS.3
    );
    assert!(
        per_dirty_byte <= BUDGETS.4,
        "dirty scrub {per_dirty_byte} > {}",
        BUDGETS.4
    );
}
