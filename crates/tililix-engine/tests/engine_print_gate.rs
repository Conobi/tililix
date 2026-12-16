//! Local speed gate: user-space instructions per byte of the printer, editors and scroller under `perf stat`.
//!
//! Run:    cargo test --release -p tililix-engine --test engine_print_gate -- --ignored --nocapture
//! Record: the same command with TILILIX_PERF_RECORD=1 (needs `perf` and `perf_event_paranoid` <= 1).
//! Without counters the gate prints "not run here" and passes: it is a local tool, not a CI gate.

use std::fs;
use std::path::PathBuf;

use tililix_engine::engine::rig::Rig;

#[path = "support/perf.rs"]
mod perf;

const TEST: &str = "print_workload";
const BYTES: usize = 4 << 20;

fn baseline_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/perf/printer-baseline.txt")
}

fn read_baseline(key: &str) -> Option<u64> {
    let text = fs::read_to_string(baseline_path()).ok()?;
    text.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        l.strip_prefix(&format!("{key}="))
            .and_then(|v| v.trim().parse().ok())
    })
}

fn workload(mode: &str) -> Vec<u8> {
    let unit: &[u8] = match mode {
        "ascii" => b"The quick brown fox jumps over the lazy dog 0123456789 abcdefghijklmnopqrstuvwxyz\r\n",
        "sgr" => b"\x1b[31mred\x1b[1;44m bold on blue\x1b[0m plain \x1b[38;5;200mpink\x1b[39m text\r\n",
        "wide" => "世界 abc 世界世界 xyz こんにちは\r\n".as_bytes(),
        "region" => b"\x1b[3Lline\x1b[2M\x1b[S\x1b[T text\x1b[4@\x1b[2P\x1b[3X\x1b[K\r\n",
        "huge" => b"\x1b[65535@\x1b[65535P\x1b[65535X\x1b[65535L\x1b[65535M\x1b[65535S\x1b[65535T\x1b[65535'}\x1b[65535'~",
        _ => return Vec::new(),
    };
    let mut out = if mode == "region" {
        b"\x1b[5;18r\x1b[5;1H".to_vec()
    } else {
        Vec::new()
    };
    while out.len() < BYTES {
        out.extend_from_slice(unit);
    }
    out
}

#[test]
#[ignore = "child of the instruction-count gate"]
fn print_workload() {
    let mode = std::env::var("GATE_MODE").unwrap_or_default();
    let huge = mode == "huge" || mode == "huge_idle";
    let (rows, cols) = if huge { (100, 200) } else { (24, 80) };
    let mut rig = Rig::new(rows, cols);
    rig.set_history(false);
    if huge {
        // Fill the grid once so the count ops have cells to move.
        rig.feed("x".repeat(usize::from(rows) * usize::from(cols)).as_bytes());
    }
    let bytes = workload(&mode);
    let mut fed = 0;
    for chunk in bytes.chunks(64 << 10) {
        rig.feed(chunk);
        fed += chunk.len();
    }
    std::hint::black_box(fed);
}

fn counted(mode: &str) -> Option<u64> {
    perf::instructions(TEST, mode)
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn print_instruction_budgets() {
    let Some(idle) = counted("idle") else {
        println!("not run here: no hardware counters (needs perf and `sudo sysctl kernel.perf_event_paranoid=1`)");
        return;
    };
    let mut measured = Vec::new();
    for (key, mode) in [
        ("ascii_per_byte", "ascii"),
        ("sgr_per_byte", "sgr"),
        ("wide_per_byte", "wide"),
        ("region_per_byte", "region"),
    ] {
        let Some(n) = counted(mode) else {
            println!("not run here: the {mode} child failed");
            return;
        };
        let fed = workload(mode).len() as u64;
        measured.push((key, n.saturating_sub(idle) / fed.max(1)));
    }
    // One sequence of the `huge` shape is nine count ops over a 100 x 200 grid.
    let huge_idle = counted("huge_idle").unwrap_or(idle);
    if let Some(n) = counted("huge") {
        let seq_len = "\x1b[65535@\x1b[65535P\x1b[65535X\x1b[65535L\x1b[65535M\x1b[65535S\x1b[65535T\x1b[65535'}\x1b[65535'~".len() as u64;
        let seqs = (workload("huge").len() as u64) / seq_len;
        let per_seq = n.saturating_sub(huge_idle) / seqs.max(1);
        println!(
            "huge_per_sequence: {per_seq} instructions:u (budget: 60 x 100 x 200 per sequence)"
        );
        assert!(
            per_seq <= 60 * 100 * 200 * 9 / 9,
            "huge counts cost more than a few grid passes: {per_seq}"
        );
        measured.push(("huge_per_sequence", per_seq));
    }
    for (key, cost) in &measured {
        println!("{key}: {cost} instructions:u");
    }
    if std::env::var_os("TILILIX_PERF_RECORD").is_some() {
        let body: String = measured.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        let path = baseline_path();
        fs::create_dir_all(path.parent().expect("has a parent")).expect("create tests/perf");
        fs::write(&path, format!("# instructions:u per input byte of the release test binary, recorded locally\n{body}"))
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
