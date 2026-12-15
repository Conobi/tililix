//! Local speed gate, never run in CI: user-space instructions per operation under `perf stat`.
//! Without counters (`perf_event_paranoid` > 1, or no `perf`) it prints "not run here" and passes.
//!
//! Run: cargo test --release -p tililix-engine --test storage_grid_gate -- --ignored --nocapture

#[path = "support/perf.rs"]
mod perf;

use tililix_engine::storage::{
    CellAttrs, Fill, Region, Screen, ScreenKey, Size, StyleId, TableBudgets, Tables,
};

const SCROLLS: u64 = 200_000;
const CELLS: u64 = 200_000;
/// 150 ns at roughly 3 instructions per cycle and 4 GHz.
const SCROLL_BUDGET: u64 = 1_800;
const CELL_BUDGET: u64 = 8;

fn mode() -> String {
    std::env::var("GATE_MODE").unwrap_or_default()
}

/// The child process: one workload per `GATE_MODE`.
#[test]
#[ignore = "child of the instruction-count gates"]
fn grid_workload() {
    let t = Tables::new(TableBudgets::default(), 1);
    let mut s = Screen::new(ScreenKey::Primary, Size { rows: 24, cols: 80 }).unwrap();
    s.set_history(false);
    let full = Region::full(s.size());
    let line = [b'x'; 80];
    match mode().as_str() {
        "scroll" => {
            for _ in 0..SCROLLS {
                std::hint::black_box(s.scroll_up(&t, full, 1, Fill::BLANK));
            }
        }
        "ascii" => {
            for i in 0..CELLS / 80 {
                let row = u16::try_from(i % 24).unwrap();
                std::hint::black_box(s.grid_mut().put_ascii(
                    row,
                    0,
                    &line,
                    StyleId::DEFAULT,
                    CellAttrs::NONE,
                ));
            }
        }
        "put" => {
            for i in 0..CELLS {
                let row = u16::try_from((i / 80) % 24).unwrap();
                let col = u16::try_from(i % 80).unwrap();
                let _ = std::hint::black_box(s.grid_mut().put(
                    row,
                    col,
                    'x',
                    1,
                    StyleId::DEFAULT,
                    CellAttrs::NONE,
                ));
            }
        }
        _ => {}
    }
}

fn counted(mode: &str) -> Option<u64> {
    perf::instructions("grid_workload", mode)
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn scroll_and_write_instruction_budgets() {
    let (Some(idle), Some(scroll), Some(ascii), Some(put)) = (
        counted("idle"),
        counted("scroll"),
        counted("ascii"),
        counted("put"),
    ) else {
        println!("not run here: no hardware counters (needs perf_event_paranoid <= 1 and perf)");
        return;
    };
    let per_scroll = scroll.saturating_sub(idle) / SCROLLS;
    let per_ascii = ascii.saturating_sub(idle) as f64 / (CELLS / 80 * 80) as f64;
    let per_put = put.saturating_sub(idle) as f64 / CELLS as f64;
    println!("scroll one line at 80x24: {per_scroll} instructions");
    println!("put_ascii: {per_ascii:.2} instructions per cell; put: {per_put:.2} per cell");
    assert!(
        per_scroll <= SCROLL_BUDGET,
        "a one-line scroll took {per_scroll} instructions"
    );
    assert!(
        per_ascii <= CELL_BUDGET as f64,
        "put_ascii took {per_ascii:.2} instructions per cell"
    );
    assert!(
        per_ascii <= per_put,
        "the ASCII run is no slower per cell than the generic writer"
    );
}
