//! Local speed gate: user-space instructions per frozen row under `perf stat`.
//!
//! Run:    cargo test --release -p tililix-engine --test storage_freeze_gate -- --ignored --nocapture
//! Record: the same command with TILILIX_PERF_RECORD=1 (needs `perf` and `perf_event_paranoid` <= 1:
//!         `sudo sysctl kernel.perf_event_paranoid=1`).

use std::fs;
use std::path::PathBuf;

#[path = "support/perf.rs"]
mod perf;

use tililix_engine::storage::{
    CellAttrs, Color, Fill, Region, Screen, ScreenKey, Size, Style, StyleId, TableBudgets, Tables,
};

const ROWS: u64 = 100_000;
const TEST: &str = "freeze_workload";

fn baseline_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/perf/storage-freeze-baseline.txt")
}

fn read_baseline(key: &str) -> Option<u64> {
    let text = fs::read_to_string(baseline_path()).ok()?;
    text.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        l.strip_prefix(&format!("{key}="))
            .and_then(|v| v.trim().parse().ok())
    })
}

fn mode() -> String {
    std::env::var("GATE_MODE").unwrap_or_default()
}

#[test]
#[ignore = "child of the instruction-count gate"]
fn freeze_workload() {
    let m = mode();
    let mut s = Screen::new(ScreenKey::Primary, Size { rows: 24, cols: 80 }).unwrap();
    let mut t = Tables::new(TableBudgets::default(), 1);
    let red = t.intern_style(Style {
        fg: Color::Palette(1),
        ..Style::default()
    });
    let full = Region::full(s.size());
    let line = [b'x'; 80];
    // The twins write and scroll but never freeze: history off discards the rows.
    s.set_history(!matches!(m.as_str(), "scroll" | "slowwrite"));
    for i in 0..ROWS {
        match m.as_str() {
            "simple" | "scroll" => {
                let _ = s
                    .grid_mut()
                    .put_ascii(0, 0, &line, StyleId::DEFAULT, CellAttrs::NONE);
            }
            "slow" | "slowwrite" => {
                for col in 0..80_u16 {
                    let style = if (i + u64::from(col)) % 7 < 3 {
                        red
                    } else {
                        StyleId::DEFAULT
                    };
                    let _ = s.grid_mut().put(0, col, 'x', 1, style, CellAttrs::NONE);
                }
            }
            _ => return, // "idle": the setup alone
        }
        let _ = std::hint::black_box(s.scroll_up(&t, full, 1, Fill::BLANK));
    }
}

fn counted(mode: &str) -> u64 {
    perf::instructions(TEST, mode).unwrap_or_else(|| {
        panic!(
            "no hardware counters: run `sudo sysctl kernel.perf_event_paranoid=1` and install perf \
             (`sudo pacman -S perf`), then rerun this gate"
        )
    })
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn freeze_instruction_budgets() {
    let (idle, scroll, simple) = (counted("idle"), counted("scroll"), counted("simple"));
    let (slowwrite, slow) = (counted("slowwrite"), counted("slow"));
    let measured = [
        (
            "freeze_simple_per_row",
            simple.saturating_sub(scroll) / ROWS,
        ),
        ("freeze_slow_per_row", slow.saturating_sub(slowwrite) / ROWS),
        ("scroll_per_row", scroll.saturating_sub(idle) / ROWS),
    ];
    for (key, cost) in measured {
        println!("{key}: {cost} instructions:u");
    }
    if std::env::var_os("TILILIX_PERF_RECORD").is_some() {
        let body: String = measured.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        let path = baseline_path();
        fs::create_dir_all(path.parent().expect("has a parent")).expect("create tests/perf");
        fs::write(
            &path,
            format!(
                "# instructions:u per row of the release test binary, recorded locally\n{body}"
            ),
        )
        .expect("write the baseline");
        return;
    }
    for (key, cost) in measured {
        let base = read_baseline(key)
            .unwrap_or_else(|| panic!("no baseline for {key}: record with TILILIX_PERF_RECORD=1"));
        assert!(
            cost <= base + base * 3 / 100,
            "{key}: {cost} instructions is more than 3% above the baseline {base}"
        );
    }
}
