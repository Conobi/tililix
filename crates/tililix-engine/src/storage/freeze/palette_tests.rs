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

/// One 60,000-cell row of distinct styles is one stored line with every style, and the work is linear: the
/// palette outgrows its seal threshold inside a line rather than cutting it.
#[test]
fn one_line_of_sixty_thousand_distinct_styles_is_stored_whole_with_linear_work() {
    const N: u32 = 60_000;
    let size = Size {
        rows: 4,
        cols: N as u16,
    };
    let mut s = Screen::new(ScreenKey::Primary, size).expect("screen");
    let mut t = Tables::new(TableBudgets::default(), 5);
    let full = Region::full(size);
    work::reset();
    for c in 0..N {
        let id = t.intern_style(rgb(c + 1));
        s.grid_mut()
            .put_ascii(0, c as u16, b"x", id, CellAttrs::NONE);
    }
    s.scroll_up(&t, full, 4, Fill::BLANK);
    s.settle(&t);
    let w = work::take();
    let f = s.frozen();
    let mut id = f.first_line();
    let mut long = Vec::new();
    while id < f.frozen_end() {
        let line = f.line(id).expect("in range").expect("decodes");
        if line.cells > 0 && !line.text.trim_end().is_empty() {
            long.push(line);
        }
        id = id.saturating_add(1);
    }
    assert_eq!(long.len(), 1, "one logical line, one stored line");
    let line = &long[0];
    assert!(!line.flags.has(crate::storage::block::LineFlags::CONTINUES));
    assert_eq!(line.text.trim_end().len(), N as usize);
    assert_eq!(line.runs.len(), N as usize);
    assert!(line.runs.iter().zip(1..).all(|(r, i)| r.style == rgb(i)));
    assert_eq!(w.palette_appends, u64::from(N), "one entry per style");
    assert!(w.fold_calls <= u64::from(N) * 8, "{} folds", w.fold_calls);
    assert!(
        w.probe_slots <= u64::from(N) * 16,
        "{} slots",
        w.probe_slots
    );
}
