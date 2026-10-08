//! The run cache seen through `Shaper`: position independence, key contents, eviction.

mod font_common;
mod shape_common;

use shape_common::{row, Rig};
use tililix_render::font::shape::{CellInput, ShapeStats, ShapedGlyph, RUN_CACHE_CAPACITY};
use tililix_render::types::FontStyle;

/// A distinct four-letter word per `i < 4096`, without `f`, `s` or `t` (no forced split).
fn word(i: usize) -> String {
    const LETTERS: &[u8; 8] = b"abcdeghk";
    (0..4)
        .map(|d| char::from(LETTERS[(i >> (3 * d)) & 7]))
        .collect()
}

#[test]
fn the_same_run_at_another_column_hits() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let other = [10, 200, 10, 255];
    let mut first = row("xxxxxxxxxxabc ->");
    for c in &mut first[10..] {
        c.fg = other;
    }
    let at_ten = rig.shape(&first, true);
    assert_eq!(rig.shaper.take_stats(), ShapeStats { hits: 0, misses: 2 });
    let mut second = row("abc ->");
    for c in &mut second {
        c.fg = other;
    }
    let at_zero = rig.shape(&second, true);
    assert_eq!(rig.shaper.take_stats(), ShapeStats { hits: 1, misses: 0 });
    let shifted: Vec<ShapedGlyph> = at_ten
        .iter()
        .filter(|g| g.cell >= 10)
        .map(|g| ShapedGlyph {
            cell: g.cell - 10,
            ..*g
        })
        .collect();
    assert_eq!(shifted, at_zero);
}

#[test]
fn the_ligature_switch_and_the_style_are_in_the_key() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let cmap = [
        rig.alone('-', FontStyle::Regular).key,
        rig.alone('>', FontStyle::Regular).key,
    ];
    rig.shaper.take_stats();
    let on = rig.shape(&row("->"), true);
    rig.shape(&row("->"), true);
    assert_eq!(rig.shaper.take_stats(), ShapeStats { hits: 1, misses: 1 });
    let off = rig.shape(&row("->"), false);
    rig.shape(&row("->"), false);
    assert_eq!(rig.shaper.take_stats(), ShapeStats { hits: 1, misses: 1 });
    assert_ne!(on, off);
    assert_eq!(off.iter().map(|g| g.key).collect::<Vec<_>>(), cmap);
    let bold: Vec<CellInput<'_>> = row("->")
        .into_iter()
        .map(|c| CellInput {
            style: FontStyle::Bold,
            ..c
        })
        .collect();
    rig.shape(&bold, true);
    assert_eq!(rig.shaper.take_stats(), ShapeStats { hits: 0, misses: 1 });
}

#[test]
fn evicted_runs_are_shaped_again() {
    let mut rig = Rig::new("Fira Code", 1.0);
    let total = RUN_CACHE_CAPACITY + 100;
    for i in 0..total {
        rig.shape(&row(&word(i)), true);
    }
    assert_eq!(
        rig.shaper.take_stats(),
        ShapeStats {
            hits: 0,
            misses: total as u32
        }
    );
    rig.shape(&row(&word(total - 1)), true);
    assert_eq!(
        rig.shaper.take_stats(),
        ShapeStats { hits: 1, misses: 0 },
        "the newest run stays"
    );
    rig.shape(&row(&word(0)), true);
    assert_eq!(
        rig.shaper.take_stats(),
        ShapeStats { hits: 0, misses: 1 },
        "the oldest run was evicted"
    );
}
