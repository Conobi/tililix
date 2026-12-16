//! Local speed gate: the freeze workload with 1,000 anchors on the rows that scroll must stay
//! within a few percent of the same workload without them.
//!
//! Run: cargo test --release -p tililix-engine --test storage_anchor_gate -- --ignored --nocapture
//! Needs `perf` and `perf_event_paranoid` <= 1.

#[path = "support/perf.rs"]
mod perf;

use tililix_engine::storage::{
    AnchorPolicy, CellAttrs, Fill, Pos, Region, Screen, ScreenKey, Size, StyleId, TableBudgets,
    Tables,
};

const ROWS: u64 = 100_000;
const ANCHORS: u64 = 1_000;
const TEST: &str = "anchored_freeze_workload";

fn mode() -> String {
    std::env::var("GATE_MODE").unwrap_or_default()
}

#[test]
#[ignore = "child of the instruction-count gate"]
fn anchored_freeze_workload() {
    let anchored = mode() == "anchored";
    let mut s = Screen::new(ScreenKey::Primary, Size { rows: 24, cols: 80 }).unwrap();
    let t = Tables::new(TableBudgets::default(), 1);
    let full = Region::full(s.size());
    let line = [b'x'; 80];
    for i in 0..ROWS {
        let _ = s
            .grid_mut()
            .put_ascii(0, 0, &line, StyleId::DEFAULT, CellAttrs::NONE);
        if anchored && i % (ROWS / ANCHORS) == 0 {
            if let Some(pos) = s.pos_of_cell(0, 0) {
                let _ = s.track(Pos { ..pos }, AnchorPolicy::DropOnChange);
            }
        }
        let _ = std::hint::black_box(s.scroll_up(&t, full, 1, Fill::BLANK));
    }
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn freeze_with_anchors_stays_within_the_gate() {
    let get = |m: &str| {
        perf::instructions(TEST, m).unwrap_or_else(|| {
            panic!(
                "no hardware counters: `sudo sysctl kernel.perf_event_paranoid=1` and install perf"
            )
        })
    };
    let (plain, anchored) = (get("plain"), get("anchored"));
    let per_row = anchored.saturating_sub(plain) / ROWS;
    println!("plain {plain}, anchored {anchored}: {per_row} extra instructions:u per row");
    assert!(
        anchored <= plain + plain * 3 / 100,
        "1,000 anchors cost more than 3% over the plain freeze workload"
    );
}
