//! The tables' peak memory stops growing once the budgets are full, however much more is thrown at them.

use std::ops::Range;

use tililix_engine::storage::{Color, Style, TableBudgets, Tables};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn flood(tables: &mut Tables, range: Range<u32>) {
    for i in range {
        let fg = Color::Rgb(
            (i & 0xff) as u8,
            ((i >> 8) & 0xff) as u8,
            ((i >> 16) & 0xff) as u8,
        );
        let _ = tables.intern_style(Style {
            fg,
            ..Style::default()
        });
        let _ = tables.intern_cluster(&format!("c{i}\u{301}"));
        let _ = tables.intern_link(None, &format!("https://example.test/{i}"));
    }
}

fn budgets_hold_under_hostile_input() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let mut t = Tables::new(TableBudgets::default(), 5);
    flood(&mut t, 0..300_000);
    let full = dhat::HeapStats::get().max_bytes;
    let usage = t.usage();
    assert_eq!(usage.style_entries, 65_536);
    assert_eq!(usage.cluster_entries, 262_144);
    assert_eq!(usage.link_entries, 65_536);
    assert!(usage.cluster_bytes <= 8 * 1024 * 1024 && usage.link_bytes <= 8 * 1024 * 1024);

    flood(&mut t, 300_000..1_000_000);
    let after = dhat::HeapStats::get().max_bytes;
    assert!(
        after.saturating_sub(full) < 2 * 1024 * 1024,
        "peak grew from {full} to {after} bytes while every table was full"
    );
    assert!(
        full < 160 * 1024 * 1024,
        "peak with every table full was {full} bytes"
    );
    let usage = t.usage();
    assert_eq!(usage.style_entries, 65_536);
    assert!(
        usage.style_degraded > 600_000
            && usage.cluster_degraded > 600_000
            && usage.link_degraded > 600_000
    );
}

/// Runs the test on the main thread: nothing else in the process allocates while dhat counts.
fn main() {
    budgets_hold_under_hostile_input();
}
