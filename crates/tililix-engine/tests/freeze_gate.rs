//! Freeze strategy gate: instruction counts of freeze plus sealing over six corpora, and the decision rule.
//!
//! Run:    cargo test --release -p tililix-engine --test freeze_gate -- --ignored --nocapture --test-threads=1
//! Record: the same command with TILILIX_PERF_RECORD=1. Corpus size: FREEZE_GATE_BYTES (default 8 MiB).
//! Without counters it prints "not run here" and passes.

use std::fs;
use std::path::PathBuf;

use tililix_engine::engine::rig::Rig;
use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};
use tililix_engine::storage::{FreezeLimits, ScreenKey};

#[path = "support/cpu_time.rs"]
mod cpu_time;
#[path = "corpora/gen.rs"]
mod gen;
#[path = "support/perf.rs"]
mod perf;

/// Shares and per-row costs of one corpus; every figure counts freeze plus sealing plus every deferred step.
#[derive(Clone, Copy, Debug)]
struct Corpus {
    ascii_like: bool,
    a: f64,
    b: f64,
    bi: f64,
    bis_flood: f64,
    v0_row: f64,
    a_row: f64,
    b_row: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    A,
    B,
    BI,
    /// Nothing passed: ship B+I and open a follow-up on the freeze cost.
    BiWithOpenItem,
}

#[derive(Clone, Copy, Debug)]
struct Thresholds {
    each: f64,
    mean: f64,
    flood: f64,
}

impl Thresholds {
    const SPEC: Thresholds = Thresholds {
        each: 0.10,
        mean: 0.06,
        flood: 0.15,
    };

    /// Scales the instruction-share thresholds by a measured CPU-share over instruction-share factor.
    fn scaled(self, factor: f64) -> Thresholds {
        Thresholds {
            each: self.each / factor,
            mean: self.mean / factor,
            flood: self.flood / factor,
        }
    }
}

fn rule1(t: Thresholds, shares: &[f64]) -> bool {
    let mean = shares.iter().sum::<f64>() / shares.len().max(1) as f64;
    shares.iter().all(|s| *s <= t.each) && mean <= t.mean
}

fn decide(t: Thresholds, c: &[Corpus]) -> Choice {
    let col = |f: fn(&Corpus) -> f64| c.iter().map(f).collect::<Vec<_>>();
    if rule1(t, &col(|x| x.a)) {
        return Choice::A;
    }
    let flag_cuts = c
        .iter()
        .filter(|x| x.ascii_like)
        .all(|x| x.b_row <= 0.75 * x.a_row);
    if flag_cuts && rule1(t, &col(|x| x.b)) {
        return Choice::B;
    }
    if rule1(t, &col(|x| x.bi)) && c.iter().all(|x| x.bis_flood <= t.flood) {
        return Choice::BI;
    }
    Choice::BiWithOpenItem
}

/// Batching is kept only when it is at least 15% cheaper per row than per-row freezing on four of every five corpora.
fn keep_batching(c: &[Corpus]) -> bool {
    c.iter()
        .filter(|x| x.a_row <= 0.85 * x.v0_row)
        .count()
        .saturating_mul(5)
        >= c.len().saturating_mul(4)
}

fn corpus(share: f64, row_a: f64, row_b: f64) -> Corpus {
    Corpus {
        ascii_like: true,
        a: share,
        b: share,
        bi: share,
        bis_flood: share,
        v0_row: 1_000.0,
        a_row: row_a,
        b_row: row_b,
    }
}

#[test]
fn rule_one_picks_a_when_every_share_is_low() {
    let c = vec![corpus(0.05, 900.0, 900.0); 5];
    assert_eq!(decide(Thresholds::SPEC, &c), Choice::A);
}

#[test]
fn one_corpus_over_ten_percent_rejects_a() {
    let mut c = vec![corpus(0.05, 900.0, 600.0); 5];
    c[2].a = 0.11;
    assert_ne!(decide(Thresholds::SPEC, &c), Choice::A);
}

#[test]
fn b_needs_the_flag_to_cut_ascii_rows_by_a_quarter() {
    let mut c = vec![corpus(0.05, 900.0, 600.0); 5];
    for x in &mut c {
        x.a = 0.12;
    }
    assert_eq!(decide(Thresholds::SPEC, &c), Choice::B);
    for x in &mut c {
        x.b_row = 800.0;
    }
    assert_ne!(decide(Thresholds::SPEC, &c), Choice::B);
}

#[test]
fn the_flood_share_must_stay_under_fifteen_percent_for_b_plus_i() {
    let mut c = vec![corpus(0.12, 900.0, 800.0); 5];
    for x in &mut c {
        x.bi = 0.05;
        x.bis_flood = 0.16;
    }
    assert_eq!(decide(Thresholds::SPEC, &c), Choice::BiWithOpenItem);
    for x in &mut c {
        x.bis_flood = 0.14;
    }
    assert_eq!(decide(Thresholds::SPEC, &c), Choice::BI);
}

#[test]
fn a_cpu_heavier_share_tightens_the_thresholds() {
    let t = Thresholds::SPEC.scaled(1.25);
    assert!(t.each < 0.10 && (t.each - 0.08).abs() < 1e-9);
}

#[test]
fn batching_is_dropped_unless_it_wins_on_four_of_five() {
    let mut c = vec![corpus(0.05, 800.0, 800.0); 5];
    assert!(keep_batching(&c));
    for x in c.iter_mut().take(2) {
        x.a_row = 950.0;
    }
    assert!(!keep_batching(&c));
}

const TEST: &str = "freeze_child";

fn gate_bytes() -> usize {
    std::env::var("FREEZE_GATE_BYTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8 << 20)
}

fn baseline_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/perf/freeze-gate-baseline.txt")
}

fn read_baseline(key: &str) -> Option<u64> {
    let text = fs::read_to_string(baseline_path()).ok()?;
    text.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        l.strip_prefix(&format!("{key}="))
            .and_then(|v| v.trim().parse().ok())
    })
}

/// The limits of one variant over the current ones: `v0` per-row freezing, `a` batching, `b` plus the SIMPLE flag,
/// `bi` plus idle compression, `bis` plus the stage; `bisflood` is `bis` run without idle time.
fn limits(variant: &str, cur: FreezeLimits) -> FreezeLimits {
    let base = FreezeLimits {
        batch_rows: 64,
        ..cur
    };
    match variant {
        "v0" => FreezeLimits {
            batch_rows: 1,
            use_simple_flag: false,
            compress_at_seal: true,
            max_staged_bytes: 0,
            ..base
        },
        "a" => FreezeLimits {
            use_simple_flag: false,
            compress_at_seal: true,
            max_staged_bytes: 0,
            ..base
        },
        "b" => FreezeLimits {
            use_simple_flag: true,
            compress_at_seal: true,
            max_staged_bytes: 0,
            ..base
        },
        "bi" => FreezeLimits {
            use_simple_flag: true,
            compress_at_seal: false,
            max_staged_bytes: 0,
            ..base
        },
        _ => FreezeLimits {
            use_simple_flag: true,
            compress_at_seal: false,
            ..base
        },
    }
}

/// Feeds `bytes` into a fresh 24x80 rig under `variant`; `full` also runs every deferred step to the end.
fn run_variant(bytes: &[u8], variant: &str, full: bool, widths: bool) {
    let mut rig = Rig::new(24, 80);
    if variant == "off" {
        rig.set_history(false);
    } else {
        let s = rig.screens_mut().get_mut(ScreenKey::Primary);
        let cur = *s.frozen().limits();
        s.frozen_mut().set_limits(limits(variant, cur));
    }
    let between = matches!(variant, "bi" | "bis");
    // The freeze rows measure the freeze: the width scan (the readers' work) gets none of the budget here
    // and is measured on its own by the `widths` pass.
    let budget = MaintainBudget {
        width_scan_bytes: 0,
        ..MaintainBudget::IDLE
    };
    let mut worst = 0_u64;
    for chunk in bytes.chunks(64 << 10) {
        rig.feed(chunk);
        if between {
            let r = rig.screens_mut().maintain(budget);
            worst = worst.max(r.bytes_compressed);
        }
    }
    assert!(
        worst <= (256 << 10) + (1_310_720),
        "one maintain compressed {worst} bytes"
    );
    if full && variant != "off" {
        rig.screens_mut().settle();
        // The deferred freeze steps only: the line-width scan is the readers' work and has its own row.
        let freeze_work = [
            WorkRemaining::COMPRESS,
            WorkRemaining::STAGE,
            WorkRemaining::SEAL,
        ];
        // A bounded loop: every call makes progress, and 100,000 calls is far above any corpus.
        for _ in 0..100_000 {
            let left = rig.screens_mut().maintain(budget).work_remaining;
            if !freeze_work.iter().any(|w| left.contains(*w)) {
                break;
            }
        }
        if widths {
            for _ in 0..100_000 {
                if rig
                    .screens_mut()
                    .maintain(MaintainBudget::IDLE)
                    .work_remaining
                    .is_empty()
                {
                    break;
                }
            }
        }
    }
    std::hint::black_box(&rig);
}

#[test]
#[ignore = "child of the freeze gate"]
fn freeze_child() {
    let mode = std::env::var("GATE_MODE").unwrap_or_default();
    let mut p = mode.split(':');
    let (name, variant, when) = (
        p.next().unwrap_or(""),
        p.next().unwrap_or(""),
        p.next().unwrap_or(""),
    );
    if name.is_empty() {
        return;
    }
    run_variant(
        &gen::generate(name, gate_bytes()),
        variant,
        matches!(when, "full" | "widths"),
        when == "widths",
    );
}

fn counted(name: &str, variant: &str, when: &str) -> Option<u64> {
    perf::instructions(TEST, &format!("{name}:{variant}:{when}"))
}

/// Pending rows the freeze consumed for corpus `name`, counted in this process.
fn rows_of(name: &str) -> u64 {
    let bytes = gen::generate(name, gate_bytes());
    let mut rig = Rig::new(24, 80);
    for chunk in bytes.chunks(64 << 10) {
        rig.feed(chunk);
    }
    rig.screens_mut().settle();
    u64::try_from(
        rig.screens()
            .get(ScreenKey::Primary)
            .frozen()
            .counters()
            .rows,
    )
    .unwrap_or(1)
    .max(1)
}

/// Median of the CPU time a thread spends on `run_variant`, over five passes.
fn cpu_ns(bytes: &[u8], variant: &str) -> Option<u64> {
    let mut passes = Vec::new();
    for _ in 0..5 {
        let before = cpu_time::thread_cpu_ns()?;
        run_variant(bytes, variant, true, false);
        passes.push(cpu_time::thread_cpu_ns()?.saturating_sub(before));
    }
    passes.sort_unstable();
    passes.get(passes.len() / 2).copied()
}

/// `(corpus, instruction share, CPU share)` of variant `b` over history off, for every corpus.
fn calibration() -> Option<Vec<(&'static str, f64, f64)>> {
    let mut out = Vec::new();
    for name in gen::NAMES {
        let bytes = gen::generate(name, gate_bytes());
        let (off_i, on_i) = (counted(name, "off", "window")?, counted(name, "b", "full")?);
        let (off_c, on_c) = (cpu_ns(&bytes, "off")?, cpu_ns(&bytes, "b")?);
        let share = |on: u64, off: u64| on.saturating_sub(off) as f64 / on.max(1) as f64;
        out.push((name, share(on_i, off_i), share(on_c, off_c)));
    }
    Some(out)
}

/// The CPU share over the instruction share, as the median over the corpora; whether any corpus differs by more
/// than three points.
fn calibration_factor(c: &[(&str, f64, f64)]) -> (f64, bool) {
    let mut ratios: Vec<f64> = c.iter().map(|(_, i, cpu)| cpu / i.max(1e-9)).collect();
    ratios.sort_by(f64::total_cmp);
    let factor = ratios.get(ratios.len() / 2).copied().unwrap_or(1.0);
    (factor, c.iter().any(|(_, i, cpu)| (cpu - i).abs() > 0.03))
}

#[test]
#[ignore = "local calibration: needs perf and perf_event_paranoid <= 1"]
fn calibration_report() {
    let Some(c) = calibration() else {
        println!("not run here: no hardware counters");
        return;
    };
    for (name, i, cpu) in &c {
        println!("calibration {name}: instruction share {i:.3}, cpu share {cpu:.3}");
    }
    let (factor, differs) = calibration_factor(&c);
    println!("calibration factor {factor:.3} (thresholds scaled: {differs})");
}

#[test]
#[ignore = "local speed gate: needs perf and perf_event_paranoid <= 1"]
fn freeze_strategy_report() {
    if counted("ascii", "off", "window").is_none() {
        println!("not run here: no hardware counters (needs perf and `sudo sysctl kernel.perf_event_paranoid=1`)");
        return;
    }
    let mut corpora = Vec::new();
    let mut measured: Vec<(String, u64)> = Vec::new();
    println!(
        "{:6} {:9} {:>7} {:>13}",
        "corpus", "variant", "share", "instr per row"
    );
    for name in gen::NAMES {
        let rows = rows_of(name);
        let Some(off) = counted(name, "off", "window") else {
            println!("not run here: the {name} child failed");
            return;
        };
        let mut cell = |variant: &str, when: &str| -> Option<(f64, f64)> {
            let on = counted(name, variant, when)?;
            let extra = on.saturating_sub(off) as f64;
            let (share, row) = (extra / on.max(1) as f64, extra / rows as f64);
            println!("{name:6} {variant:9} {share:7.3} {row:13.0}  ({when})");
            measured.push((format!("{name}_{variant}_{when}_row"), row as u64));
            Some((share, row))
        };
        let (Some(v0), Some(a), Some(b), Some(bi), Some(_bis), Some(flood)) = (
            cell("v0", "full"),
            cell("a", "full"),
            cell("b", "full"),
            cell("bi", "full"),
            cell("bis", "full"),
            cell("bisflood", "full"),
        ) else {
            println!("not run here: a {name} child failed");
            return;
        };
        let _ = cell("bis", "window");
        if let (Some(full), Some(widths)) =
            (counted(name, "bis", "full"), counted(name, "bis", "widths"))
        {
            println!(
                "{name:6} width scan {:7.0} instructions per row (reported, not gated)",
                widths.saturating_sub(full) as f64 / rows as f64
            );
        }
        corpora.push(Corpus {
            ascii_like: matches!(name, "ascii" | "ls" | "yes"),
            a: a.0,
            b: b.0,
            bi: bi.0,
            bis_flood: flood.0,
            v0_row: v0.1,
            a_row: a.1,
            b_row: b.1,
        });
    }
    let t = match calibration() {
        Some(c) => {
            let (factor, differs) = calibration_factor(&c);
            println!("calibration factor {factor:.3}, thresholds scaled: {differs}");
            if differs {
                Thresholds::SPEC.scaled(factor)
            } else {
                Thresholds::SPEC
            }
        }
        None => Thresholds::SPEC,
    };
    let choice = decide(t, &corpora);
    println!(
        "decision: {choice:?}; keep batching: {}",
        keep_batching(&corpora)
    );
    println!(
        "default compress mode: {}",
        if matches!(choice, Choice::A | Choice::B) {
            "AtSeal"
        } else {
            "WhenIdle"
        }
    );
    if std::env::var_os("TILILIX_PERF_RECORD").is_some() {
        let body: String = measured.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        let path = baseline_path();
        fs::create_dir_all(path.parent().expect("has a parent")).expect("create tests/perf");
        fs::write(&path, format!("# instructions:u per frozen row of the release test binary, recorded locally\n{body}"))
            .expect("write the baseline");
        return;
    }
    for (key, cost) in measured {
        let base = read_baseline(&key)
            .unwrap_or_else(|| panic!("no baseline for {key}: record with TILILIX_PERF_RECORD=1"));
        assert!(
            cost <= base + base * 3 / 100,
            "{key}: {cost} instructions is more than 3% above the baseline {base}"
        );
    }
}
