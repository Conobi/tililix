//! Local speed gate, never run in CI: user-space instructions per selection operation under
//! `perf stat`. Without counters it prints "not run here" and passes.
//!
//! Run: cargo test --release -p tililix-engine --test readers_selection_gate -- --ignored --nocapture --test-threads=1

#[path = "support/perf.rs"]
mod perf;
mod selection_support;

use selection_support::*;
use tililix_engine::readers::selection::Granularity::{Char, Word};
use tililix_engine::storage::{AnchorPolicy, ScreenKey};

const SYNCS: u64 = 100_000;
const PRESSES: u64 = 20_000;
const DRAGS: u64 = 100_000;
const FLOOD_LINES: usize = 20_000;
const PLACEMENTS: usize = 24_000;
/// Operations on a pane whose unsealed tail holds about 7 MB of text.
const TAIL_OPS: u64 = 20;
const TAIL_LINES: usize = 350_000;

/// Instructions per operation: `(sync, press, drag_char)`, the measured value times 1.25, rounded
/// up. Measured on the 300x80 pane: sync 12,022, word press 503,140, char drag 15,540. The row
/// walks of `Screen::walk_all` and `walk_keys` carry the wrap-continuation check, which adds about
/// 2,800 instructions to sync and 3,500 to a char drag on 80 rows.
const BUDGETS: (u64, u64, u64) = (15_028, 625_300, 19_425);

/// A pane whose closed, unsealed tail holds about 7 MB, and a word press position in it.
fn tail_pane() -> (Pane, tililix_engine::storage::Pos) {
    let mut p = Pane::new(80, 300);
    p.feed(&"some text on every row\r\n".repeat(TAIL_LINES));
    let hs = p.screen().history_state();
    assert!(
        hs.sealed_end < hs.frozen_end,
        "the tail has closed lines that are not sealed"
    );
    let at = tililix_engine::storage::Pos {
        line: hs.sealed_end,
        off: 5,
    };
    (p, at)
}

/// Instructions per operation on a pane with a 7 MB unsealed tail: `(word press, word drag
/// step)`, the measured value times 1.25, rounded up. Measured: 6,534 and 5,314; before the unit
/// read one line instead of copying the tail they were 233,892,656 and 245,576,986.
const TAIL_BUDGETS: (u64, u64) = (8_168, 6_643);

fn mode() -> String {
    std::env::var("GATE_MODE").unwrap_or_default()
}

/// A 300x80 pane with 200 text lines and a word pressed on a live row.
fn pane(kind: &str) -> Pane {
    let mut p = Pane::new(80, 300);
    p.lines(200, "some text on every row ");
    if kind == "sync_registry" || kind == "setup_registry" {
        let at = p.cell(40, 10);
        let screen = p.rig.screens_mut().get_mut(ScreenKey::Primary);
        for _ in 0..PLACEMENTS {
            screen
                .track(at, AnchorPolicy::DropOnChange)
                .expect("a placement");
        }
    }
    let g = if kind == "drag_char" { Char } else { Word };
    if kind != "flood_plain" {
        p.press(p.hit(40, 10), g).expect("a press");
    }
    p
}

/// The 7 MB tail workloads: a word press or a drag step on a line of the unsealed tail.
fn tail_workload(kind: &str) {
    let (mut p, at) = tail_pane();
    if kind == "setup_tail" {
        return;
    }
    let k = at.line.get() - p.first_line().get();
    let hit = p.stored_hit(k, 5);
    if kind == "press_tail" {
        for _ in 0..TAIL_OPS {
            p.press(hit, Word).expect("a press");
            p.release();
        }
    } else {
        p.press(hit, Word).expect("a press");
        let other = p.stored_hit(k + 1, 5);
        for i in 0..TAIL_OPS {
            // Alternating lines keep the unit cache from answering.
            let _ = std::hint::black_box(p.extend(if i % 2 == 0 { other } else { hit }, Word));
        }
    }
}

/// The child process: one workload per `GATE_MODE`.
#[test]
#[ignore = "child of the instruction-count gates"]
fn selection_workload() {
    let kind = mode();
    if kind.ends_with("_tail") {
        return tail_workload(&kind);
    }
    let mut p = pane(&kind);
    match kind.as_str() {
        "sync" | "sync_registry" => {
            for _ in 0..SYNCS {
                std::hint::black_box(p.sync());
            }
        }
        "press" => {
            for _ in 0..PRESSES {
                let h = p.hit(40, 10);
                p.press(h, Word).expect("a press");
                p.release();
            }
        }
        "drag_word" => {
            let h = p.hit(40, 12);
            for _ in 0..DRAGS {
                let _ = std::hint::black_box(p.extend(h, Word));
            }
        }
        "drag_char" => {
            let (a, b) = (p.hit(40, 20), p.hit(40, 21));
            for i in 0..DRAGS {
                let _ = std::hint::black_box(p.extend(if i % 2 == 0 { a } else { b }, Char));
            }
        }
        "flood_plain" | "flood_held" => p.lines(FLOOD_LINES, "flood "),
        _ => {}
    }
}

fn counted(kind: &str) -> Option<u64> {
    perf::instructions("selection_workload", kind)
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn selection_instruction_budgets() {
    let (Some(setup), Some(setup_reg), Some(sync), Some(sync_reg), Some(press)) = (
        counted("setup"),
        counted("setup_registry"),
        counted("sync"),
        counted("sync_registry"),
        counted("press"),
    ) else {
        println!("not run here: no hardware counters (needs perf_event_paranoid <= 1 and perf)");
        return;
    };
    let (Some(drag_word), Some(drag_char), Some(plain), Some(held)) = (
        counted("drag_word"),
        counted("drag_char"),
        counted("flood_plain"),
        counted("flood_held"),
    ) else {
        println!("not run here: no hardware counters");
        return;
    };
    let (Some(setup_tail), Some(press_tail), Some(drag_tail)) = (
        counted("setup_tail"),
        counted("press_tail"),
        counted("drag_tail"),
    ) else {
        println!("not run here: no hardware counters");
        return;
    };
    let per_press_tail = press_tail.saturating_sub(setup_tail) / TAIL_OPS;
    let per_drag_tail = drag_tail.saturating_sub(setup_tail) / TAIL_OPS;
    println!(
        "on a 7 MB unsealed tail: word press {per_press_tail}, word drag step {per_drag_tail}"
    );
    assert!(
        per_press_tail <= TAIL_BUDGETS.0,
        "word press on a 7 MB tail {per_press_tail} > {}",
        TAIL_BUDGETS.0
    );
    assert!(
        per_drag_tail <= TAIL_BUDGETS.1,
        "word drag step on a 7 MB tail {per_drag_tail} > {}",
        TAIL_BUDGETS.1
    );
    let per_sync = sync.saturating_sub(setup) / SYNCS;
    let per_sync_reg = sync_reg.saturating_sub(setup_reg) / SYNCS;
    let per_press = press.saturating_sub(setup) / PRESSES;
    let per_drag_word = drag_word.saturating_sub(setup) / DRAGS;
    let per_drag_char = drag_char.saturating_sub(setup) / DRAGS;
    println!("sync {per_sync}, sync with 24,000 placements {per_sync_reg}");
    println!("word press {per_press}, drag in one word {per_drag_word}, char drag {per_drag_char}");
    println!("flood of {FLOOD_LINES} lines: plain {plain}, selection held {held} instructions");
    assert!(
        per_sync_reg * 100 <= per_sync * 110,
        "sync grows with the registry"
    );
    assert!(
        per_drag_word * 2 <= per_drag_char * 3,
        "a unit cache hit reads the line"
    );
    assert!(per_sync <= BUDGETS.0, "sync {per_sync} > {}", BUDGETS.0);
    assert!(per_press <= BUDGETS.1, "press {per_press} > {}", BUDGETS.1);
    assert!(
        per_drag_char <= BUDGETS.2,
        "char drag {per_drag_char} > {}",
        BUDGETS.2
    );
}
