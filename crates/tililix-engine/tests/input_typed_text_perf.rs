//! Local speed gate for `classify_typed_text`, never run in CI. Each metric is the user-space
//! instruction count of a child run of 20,000 calls on a 1 KiB commit under `perf stat`, minus
//! the same child doing only the setup; without counters the gate prints "not run here" and
//! passes.
//!
//! Run:    cargo test --release -p tililix-engine --test input_typed_text_perf -- --ignored --nocapture
//! Record: the same command with TILILIX_PERF_RECORD=1 (the `dirty` and `clean` figures) or
//!         TILILIX_PERF_RECORD=before (also the `before_*` figures of the code before the byte
//!         scan). Needs `perf_event_paranoid` <= 1.

use std::fs;
use std::hint::black_box;
use std::path::PathBuf;

use tililix_engine::input::classify_typed_text;

#[path = "support/perf.rs"]
mod perf;

const TEST: &str = "typed_text_instruction_gate";
const MODES: [&str; 2] = ["dirty", "clean"];
const ROUNDS: u32 = 20_000;

fn baseline_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/perf/typed-text-baseline.txt")
}

/// Builds the inputs (the setup) and, unless `mode` is "setup", runs the measured loop.
fn run(mode: &str) {
    let dirty = "日本語 commit \u{85}text ".repeat(40);
    let clean = "日本語 commit text ".repeat(40);
    let text = match mode {
        "dirty" => &dirty,
        "clean" => &clean,
        _ => return,
    };
    for _ in 0..ROUNDS {
        black_box(classify_typed_text(black_box(text)));
    }
}

fn read_baseline(key: &str) -> Option<u64> {
    let text = fs::read_to_string(baseline_path()).ok()?;
    text.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        l.strip_prefix(&format!("{key}="))
            .and_then(|v| v.trim().parse().ok())
    })
}

/// Sets the given keys and keeps every other line.
fn write_baseline(entries: &[(String, u64)]) {
    let path = baseline_path();
    let mut lines: Vec<String> = fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .filter(|l| !entries.iter().any(|(k, _)| l.starts_with(&format!("{k}="))))
        .map(str::to_owned)
        .collect();
    lines.extend(entries.iter().map(|(k, v)| format!("{k}={v}")));
    lines.sort();
    fs::create_dir_all(path.parent().expect("has a parent")).expect("create tests/perf");
    let body = format!(
        "# instructions:u of {ROUNDS} classify_typed_text calls on a 1 KiB commit, release test binary, recorded locally\n\
         # before_* is the code before the byte scan: recorded once, kept by every later record\n{}\n",
        lines.join("\n")
    );
    fs::write(path, body).expect("write the baseline");
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn typed_text_instruction_gate() {
    if let Ok(mode) = std::env::var("GATE_MODE") {
        run(&mode);
        return;
    }
    let Some(setup) = perf::instructions(TEST, "setup") else {
        println!("not run here: no hardware counters");
        return;
    };
    let mut measured = Vec::new();
    for mode in MODES {
        let total = perf::instructions(TEST, mode).expect("counters worked for the setup run");
        let cost = total.saturating_sub(setup);
        println!(
            "{mode}: {cost} instructions:u for {ROUNDS} calls ({} per call, setup {setup})",
            cost / u64::from(ROUNDS)
        );
        measured.push((mode, cost));
    }
    match std::env::var("TILILIX_PERF_RECORD").as_deref() {
        Ok("before") => {
            let mut entries = Vec::new();
            for (mode, cost) in &measured {
                entries.push(((*mode).to_owned(), *cost));
                entries.push((format!("before_{mode}"), *cost));
            }
            write_baseline(&entries);
            return;
        }
        Ok(_) => {
            let entries: Vec<(String, u64)> = measured
                .iter()
                .map(|(m, c)| ((*m).to_owned(), *c))
                .collect();
            write_baseline(&entries);
            return;
        }
        Err(_) => {}
    }
    for (mode, cost) in measured {
        let base = read_baseline(mode).unwrap_or_else(|| {
            panic!("no baseline for {mode}: record with TILILIX_PERF_RECORD=before on the old code")
        });
        let before = read_baseline(&format!("before_{mode}")).unwrap_or_else(|| {
            panic!("no `before_{mode}` figure: record it with TILILIX_PERF_RECORD=before on the old code")
        });
        assert!(
            cost <= base + base * 3 / 100,
            "{mode}: {cost} instructions is more than 3% above the baseline {base}"
        );
        if mode == "dirty" {
            assert!(
                cost * 100 <= before * 60,
                "the byte scan must remove at least 40% of the dirty-commit instructions: {cost} against {before}"
            );
        } else {
            assert!(
                cost <= before + before / 100,
                "the byte scan must not add instructions to a clean commit: {cost} against {before}"
            );
        }
    }
}
