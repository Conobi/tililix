//! The freeze palette under a flood of distinct styles: bounded blocks, bounded work, exact read-back.

use crate::storage::grid::{CellAttrs, Fill, Region, Size};
use crate::storage::style::{Color, Style};
use crate::storage::tables::Tables;
use crate::storage::work;
use crate::storage::{Screen, ScreenKey, TableBudgets};

fn rgb(i: u32) -> Style {
    Style {
        fg: Color::Rgb(
            (i & 255) as u8,
            ((i >> 8) & 255) as u8,
            ((i >> 16) & 255) as u8,
        ),
        ..Style::default()
    }
}

/// 60,000 distinct styles in rows of 80: blocks seal at the palette cap, nothing is lost.
#[test]
fn a_flood_of_distinct_styles_seals_blocks_at_the_palette_cap_and_reads_back_exact() {
    let size = Size { rows: 24, cols: 80 };
    let mut s = Screen::new(ScreenKey::Primary, size).expect("screen");
    let mut t = Tables::new(TableBudgets::default(), 5);
    let ids: Vec<_> = (1..=60_000_u32).map(|i| t.intern_style(rgb(i))).collect();
    let full = Region::full(size);
    work::reset();
    for chunk in ids.chunks(80) {
        for (c, id) in chunk.iter().enumerate() {
            s.grid_mut()
                .put_ascii(23, c as u16, b"x", *id, CellAttrs::NONE);
        }
        s.scroll_up(&t, full, 1, Fill::BLANK);
    }
    s.scroll_up(&t, full, 24, Fill::BLANK); // the last styled rows leave the grid too
    s.settle(&t);
    let w = work::take();
    let blocks = s.frozen().blocks().count();
    assert!(
        blocks >= 14,
        "60,000 distinct palette entries need at least 14 blocks of 4,096, got {blocks}"
    );
    assert!(
        w.palette_appends <= 60_000 + 4_096,
        "{} appends",
        w.palette_appends
    );
    let f = s.frozen();
    let mut got = Vec::new();
    let mut id = f.first_line();
    while id < f.frozen_end() {
        let line = f.line(id).expect("in range").expect("decodes");
        got.extend(line.runs.iter().map(|r| r.style));
        id = id.saturating_add(1);
    }
    assert_eq!(got.len(), 60_000);
    assert!(got.iter().zip(1..).all(|(g, i)| *g == rgb(i)));
}
