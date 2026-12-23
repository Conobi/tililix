//! `maintain`: idle work, busy work, convergence, bounds.

mod batch_support;
use batch_support::*;
use tililix_engine::storage::batch::{MaintainBudget, WorkRemaining};
use tililix_engine::storage::{FreezeLimits, ScreenKey, ScreenSet, Size, TableBudgets};

fn limits() -> FreezeLimits {
    FreezeLimits {
        compress_at_seal: false,
        seal_lines: 8,
        batch_rows: 4,
        ..FreezeLimits::default()
    }
}

fn flooded(n: usize) -> ScreenSet {
    flooded_with(n, limits())
}

fn flooded_with(n: usize, limits: FreezeLimits) -> ScreenSet {
    flood(n, limits, false)
}

/// Rows with a wide cell: their widths need the scan, which lines with none skip.
fn flooded_wide(n: usize) -> ScreenSet {
    flood(n, limits(), true)
}

fn flood(n: usize, limits: FreezeLimits, wide: bool) -> ScreenSet {
    let mut set = ScreenSet::new(Size { rows: 3, cols: 80 }, TableBudgets::default(), 1).unwrap();
    set.get_mut(ScreenKey::Primary)
        .frozen_mut()
        .set_limits(limits);
    for i in 0..n {
        let (s, t) = set.split_active();
        s.grid_mut().put_ascii(
            0,
            0,
            format!("row {i} {}", "y".repeat(70)).as_bytes(),
            D,
            NONE,
        );
        if wide {
            let _ = s.grid_mut().put(0, 0, '\u{4e2d}', 2, D, NONE);
        }
        let full = tililix_engine::storage::Region::full(s.size());
        s.scroll_up(t, full, 1, tililix_engine::storage::Fill::BLANK);
    }
    set
}

#[test]
fn an_idle_maintain_converges_without_new_output() {
    let mut set = flooded(2_000);
    let mut calls = 0;
    loop {
        let r = set.maintain(MaintainBudget {
            compress_bytes: 16 << 10,
            ..MaintainBudget::IDLE
        });
        calls += 1;
        assert!(calls < 200, "must converge");
        if r.work_remaining.is_empty() {
            break;
        }
    }
    let p = set.get(ScreenKey::Primary);
    assert_eq!(p.frozen().staged_lines(), 0);
    assert_eq!(p.frozen().raw_pending_bytes(), 0);
    assert!(p.frozen().check().is_ok() && p.check_history().is_ok());
}

#[test]
fn a_busy_maintain_compresses_nothing_under_the_cap() {
    let mut set = flooded_with(
        300,
        FreezeLimits {
            max_staged_bytes: 0,
            ..limits()
        },
    );
    let raw = set.get(ScreenKey::Primary).frozen().raw_pending_bytes();
    assert!(raw > 0, "the flood sealed raw blocks");
    let r = set.maintain(MaintainBudget {
        fed_bytes: 1_000,
        ..MaintainBudget::IDLE
    });
    assert_eq!(r.blocks_compressed, 0);
    assert_eq!(
        set.get(ScreenKey::Primary).frozen().raw_pending_bytes(),
        raw,
        "nothing was compressed"
    );
    assert!(r.work_remaining.contains(WorkRemaining::COMPRESS));
}

#[test]
fn a_busy_maintain_leaves_the_stage_alone_under_its_budget() {
    let mut set = flooded(300);
    let r = set.maintain(MaintainBudget {
        fed_bytes: 1_000,
        ..MaintainBudget::IDLE
    });
    assert_eq!(
        r.lines_encoded, 0,
        "busy calls leave the stage alone under its budget"
    );
    assert!(r.work_remaining.contains(WorkRemaining::STAGE));
}

#[test]
fn compression_per_call_is_the_budget_plus_one_block() {
    let mut set = flooded(2_000);
    let _ = set.maintain(MaintainBudget {
        compress_bytes: 0,
        ..MaintainBudget::IDLE
    }); // encodes the stage
    let r = set.maintain(MaintainBudget {
        compress_bytes: 1,
        ..MaintainBudget::IDLE
    });
    assert_eq!(
        r.blocks_compressed, 1,
        "the smallest budget still makes progress, once: {r:?}"
    );
    assert!(
        r.bytes_compressed < 4_000,
        "one block of about 8 lines: {r:?}"
    );
}

/// Catches: a caller that asks for sealing alone paying for the compression of a 1 MiB block under the pane lock.
#[test]
fn a_zero_compression_budget_seals_and_compresses_nothing() {
    let mut set = flooded(2_000);
    let r = set.maintain(MaintainBudget {
        compress_bytes: 0,
        ..MaintainBudget::IDLE
    });
    assert!(r.blocks_sealed > 0, "{r:?}");
    let r = set.maintain(MaintainBudget {
        compress_bytes: 0,
        ..MaintainBudget::IDLE
    });
    assert_eq!((r.blocks_compressed, r.bytes_compressed), (0, 0), "{r:?}");
    assert!(
        r.work_remaining.contains(WorkRemaining::COMPRESS),
        "the raw blocks are still reported: {r:?}"
    );
}

#[test]
fn a_huge_budget_is_clamped_to_the_ceiling() {
    let mut set = flooded(5_000);
    let r = set.maintain(MaintainBudget {
        compress_bytes: u32::MAX,
        width_scan_bytes: u32::MAX,
        ..MaintainBudget::IDLE
    });
    assert!(r.bytes_compressed > 0, "{r:?}");
    assert!(
        r.bytes_compressed <= (256 << 10) + (4 << 10),
        "ceiling 256 KiB plus one small block: {r:?}"
    );
}

#[test]
fn maintain_with_no_work_costs_nothing_and_reports_clear() {
    let mut set = ScreenSet::new(Size { rows: 3, cols: 80 }, TableBudgets::default(), 1).unwrap();
    for _ in 0..1_000 {
        let r = set.maintain(MaintainBudget::IDLE);
        assert!(r.work_remaining.is_empty() && r.rows_frozen == 0);
    }
}

#[test]
fn maintain_freezes_pending_rows_without_closing_a_wrapped_line() {
    let mut set = flooded(0);
    {
        let (s, t) = set.split_active();
        s.grid_mut().put_ascii(0, 0, &[b'w'; 80], D, NONE);
        s.grid_mut()
            .set_row_flags(0, tililix_engine::storage::RowFlags::EMPTY.with_wrap(true));
        let full = tililix_engine::storage::Region::full(s.size());
        s.scroll_up(t, full, 1, tililix_engine::storage::Fill::BLANK);
    }
    let r = set.maintain(MaintainBudget::IDLE);
    assert_eq!(r.rows_frozen, 1);
    assert!(
        set.get(ScreenKey::Primary).frozen().has_open_line(),
        "the wrapped line stays open"
    );
}

/// Catches: a zero width budget that still scans (or reports `WIDTHS`), and a real budget that never
/// advances the scan to the end.
#[test]
fn the_width_scan_runs_on_its_budget_and_a_zero_budget_skips_it() {
    let mut set = flooded_wide(3_000);
    let none = MaintainBudget {
        width_scan_bytes: 0,
        ..MaintainBudget::IDLE
    };
    for _ in 0..50 {
        let r = set.maintain(none);
        assert!(!r.work_remaining.contains(WorkRemaining::WIDTHS));
    }
    let tiny = MaintainBudget {
        width_scan_bytes: 1,
        ..MaintainBudget::IDLE
    };
    let mut calls = 0;
    while set
        .maintain(tiny)
        .work_remaining
        .contains(WorkRemaining::WIDTHS)
    {
        calls += 1;
        assert!(calls < 10_000, "the scan never finishes");
    }
    assert!(calls > 0, "a one-byte step takes several calls");
}
