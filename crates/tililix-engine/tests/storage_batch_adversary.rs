//! Floods and hostile shapes against the stage, the raw cap and the pending ring.

mod batch_support;
use batch_support::*;
use tililix_engine::storage::{
    Fill, FreezeLimits, Region, Screen, ScreenKey, Size, TableBudgets, Tables,
};

#[test]
fn pending_ring_backpressure_bounds_memory_under_a_yes_flood() {
    // 2,500 columns: a 64-row batch is 1.28 MB, so the byte cap binds before the row count.
    let mut s = Screen::new(
        ScreenKey::Primary,
        Size {
            rows: 4,
            cols: 2_500,
        },
    )
    .unwrap();
    let t = Tables::new(TableBudgets::default(), 1);
    for _ in 0..3_000 {
        s.grid_mut().put_ascii(0, 0, b"y", D, NONE);
        let full = Region::full(s.size());
        s.scroll_up(&t, full, 1, Fill::BLANK);
        assert!(
            s.pending_bytes() <= (1 << 20) + 2_500 * 8,
            "{}",
            s.pending_bytes()
        );
    }
    assert_eq!(s.stats().pending_dropped, 0);
}

#[test]
fn the_stage_stays_under_its_budget_in_a_one_byte_row_flood() {
    let (mut s, t) = world(3, 80);
    s.frozen_mut().set_limits(FreezeLimits {
        max_staged_bytes: 64 << 10,
        ..FreezeLimits::default()
    });
    for i in 0..200_000_u32 {
        s.grid_mut()
            .put_ascii(0, 0, if i % 2 == 0 { b"y" } else { b"n" }, D, NONE);
        scroll(&mut s, &t, 1);
        assert!(
            s.frozen().staged_bytes() <= (64 << 10) + 80 * 64,
            "{}",
            s.frozen().staged_bytes()
        );
    }
    assert_eq!(s.stats().pending_dropped, 0);
}

#[test]
fn a_styled_row_after_a_full_stage_flushes_a_bounded_count() {
    let (mut s, mut t) = world(3, 80);
    s.frozen_mut().set_limits(FreezeLimits {
        max_staged_bytes: 1 << 20,
        ..FreezeLimits::default()
    });
    for _ in 0..5_000 {
        put(&mut s, 0, "plain");
        scroll(&mut s, &t, 1);
    }
    let staged = s.frozen().staged_lines();
    let red = t.intern_style(tililix_engine::storage::Style {
        fg: tililix_engine::storage::Color::Palette(1),
        ..Default::default()
    });
    s.grid_mut().put_ascii(0, 0, b"red", red, NONE);
    scroll(&mut s, &t, 1);
    s.settle(&t);
    assert_eq!(s.frozen().staged_lines(), 0);
    assert!(
        staged <= 1 << 20,
        "the stage never exceeds its budget in lines of one byte"
    );
    assert_eq!(lines(&s).len() as u64, s.frozen().lines());
}

#[test]
fn a_raw_flood_without_maintain_stays_under_the_cap() {
    let (mut s, t) = world(3, 80);
    s.frozen_mut().set_limits(FreezeLimits {
        compress_at_seal: false,
        max_raw_sealed_bytes: 100_000,
        max_staged_bytes: 0,
        ..FreezeLimits::default()
    });
    let mut peak = 0;
    for i in 0..30_000 {
        put(&mut s, 0, &format!("{i:07} {}", "z".repeat(60)));
        scroll(&mut s, &t, 1);
        peak = peak.max(s.frozen().raw_pending_bytes());
    }
    assert!(peak <= 100_000 + 2 * 70_000, "peak {peak}");
}
