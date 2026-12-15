//! Local speed gates for the text layer, never run in CI. Each metric is the user-space
//! instruction count of a child run of the workload under `perf stat`, minus the same child
//! doing only the setup; without counters the gate prints "not run here" and passes.
//!
//! Run:    cargo test --release -p tililix-engine --test unicode_perf -- --ignored --nocapture
//! Record: the same command with TILILIX_PERF_RECORD=1 (needs `perf_event_paranoid` <= 1).

use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

use tililix_engine::unicode::{clusters, str_width, ClusterLimits, WidthMode};

#[path = "support/mini_printer.rs"]
mod mini_printer;
#[path = "support/perf.rs"]
mod perf;

const STORAGE: ClusterLimits = ClusterLimits {
    max_scalars: 65,
    max_bytes: 260,
};
const TEST: &str = "unicode_instruction_gate";
const MODES: [&str; 4] = [
    "clusters_grapheme",
    "clusters_legacy",
    "str_width",
    "replay_zwj",
];

fn baseline_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/perf/unicode-baseline.txt")
}

/// xorshift32: a fixed pseudo-random stream, so every run executes the same instructions.
fn next(state: &mut u32) -> u32 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

/// About 1 MiB of mixed text: words, accents, CJK, emoji with selectors, ZWJ sequences, flags,
/// keycaps and combining marks.
fn mixed_text() -> String {
    let pieces = [
        "hello ",
        "wörld ",
        "e\u{301}",
        "日本語",
        "\u{2764}\u{FE0F}",
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
        "\u{1F1EB}\u{1F1F7}",
        "#\u{FE0F}\u{20E3}",
        "\u{915}\u{94D}\u{924}",
        "\u{1100}\u{1161}\u{11A8}",
        " ",
        "\u{1F44B}\u{1F3FB}",
    ];
    let (mut text, mut rng) = (String::with_capacity(1 << 20), 0x9E37_79B9_u32);
    while text.len() < 1 << 20 {
        text.push_str(pieces[(next(&mut rng) as usize) % pieces.len()]);
    }
    text
}

/// About 256 KiB of ZWJ-heavy text: long family chains, flags, keycaps.
fn zwj_text() -> String {
    let pieces = [
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}",
        "\u{1F1EB}\u{1F1F7}\u{1F1E9}\u{1F1EA}",
        "#\u{FE0F}\u{20E3}",
        "\u{1F9D1}\u{1F3FB}\u{200D}\u{1F680}",
        "\u{1F3F4}\u{200D}\u{2620}\u{FE0F}",
    ];
    let (mut text, mut rng) = (String::with_capacity(1 << 18), 0x1234_5678_u32);
    while text.len() < 1 << 18 {
        text.push_str(pieces[(next(&mut rng) as usize) % pieces.len()]);
    }
    text
}

/// The stored cluster strings of `text`, the input of the `str_width` metric.
fn cluster_strings(text: &str) -> Vec<&str> {
    clusters(text, WidthMode::Grapheme, STORAGE)
        .map(|(s, _)| s)
        .collect()
}

/// Builds the inputs (the setup) and, unless `mode` is "setup", runs the measured loop.
fn run(mode: &str) -> u64 {
    let (mixed, zwj) = (mixed_text(), zwj_text());
    let strings = cluster_strings(&mixed);
    match mode {
        "clusters_grapheme" => clusters(&mixed, WidthMode::Grapheme, STORAGE)
            .map(|(s, w)| s.len() as u64 + u64::from(w))
            .sum(),
        "clusters_legacy" => clusters(&mixed, WidthMode::Legacy, STORAGE)
            .map(|(s, w)| s.len() as u64 + u64::from(w))
            .sum(),
        "str_width" => strings
            .iter()
            .map(|s| u64::from(str_width(s, WidthMode::Grapheme)))
            .sum(),
        "replay_zwj" => mini_printer::print(&zwj, WidthMode::Grapheme, STORAGE).len() as u64,
        _ => 0,
    }
}

fn read_baseline(key: &str) -> Option<u64> {
    let text = fs::read_to_string(baseline_path()).ok()?;
    text.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        l.strip_prefix(&format!("{key}="))
            .and_then(|v| v.trim().parse().ok())
    })
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn unicode_instruction_gate() {
    if let Ok(mode) = std::env::var("GATE_MODE") {
        black_box(run(&mode));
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
        println!("{mode}: {cost} instructions:u (setup {setup})");
        measured.push((mode, cost));
    }
    let scalars = mixed_text().chars().count() as u64;
    let per_scalar = |mode: &str| {
        measured
            .iter()
            .find(|m| m.0 == mode)
            .map_or(0, |m| m.1 / scalars)
    };
    println!(
        "per scalar of the mixed text: grapheme {}, legacy {}",
        per_scalar("clusters_grapheme"),
        per_scalar("clusters_legacy")
    );
    if std::env::var_os("TILILIX_PERF_RECORD").is_some() {
        let body: String = measured
            .iter()
            .map(|(mode, cost)| format!("{mode}={cost}\n"))
            .collect();
        let path = baseline_path();
        fs::create_dir_all(path.parent().expect("has a parent")).expect("create tests/perf");
        fs::write(
            &path,
            format!("# instructions:u of the release test binary, recorded locally\n{body}"),
        )
        .expect("write the baseline");
        return;
    }
    for (mode, cost) in measured {
        let base = read_baseline(mode)
            .unwrap_or_else(|| panic!("no baseline for {mode}: record with TILILIX_PERF_RECORD=1"));
        assert!(
            cost <= base + base * 3 / 100,
            "{mode}: {cost} instructions is more than 3% above the baseline {base}"
        );
    }
}

/// Reported, never gated: nanoseconds per scalar (target under 5 for `clusters` in release).
#[test]
#[ignore = "reported only"]
fn clusters_time_per_scalar() {
    let text = mixed_text();
    let scalars = text.chars().count() as u128;
    for mode in [WidthMode::Grapheme, WidthMode::Legacy] {
        let start = Instant::now();
        let mut sum = 0_u64;
        for _ in 0..20 {
            sum += clusters(black_box(&text), mode, STORAGE)
                .map(|(_, w)| u64::from(w))
                .sum::<u64>();
        }
        black_box(sum);
        println!(
            "clusters {mode:?}: {} ns per scalar",
            start.elapsed().as_nanos() / (20 * scalars)
        );
    }
}
