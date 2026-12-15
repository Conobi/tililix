//! Width arithmetic: rows a line needs at a width, where a cluster lands, byte and cell offsets.
//! Every key test names the mutation it must catch.

use tililix_engine::storage::wrap::{cell_of, place_step, row_col_of, rows_for, PlaceState};

/// Catches: dropping `.max(1)` in `rows_for` (an empty line needs one row).
#[test]
fn an_empty_line_still_needs_one_row() {
    assert_eq!(rows_for(0, 80), 1);
    assert_eq!(rows_for(1, 80), 1);
    assert_eq!(rows_for(80, 80), 1);
    assert_eq!(rows_for(81, 80), 2);
}

#[test]
fn width_zero_is_treated_as_one() {
    assert_eq!(rows_for(5, 0), 5);
    assert_eq!(row_col_of(7, 0), (7, 0));
}

/// Catches: an off-by-one in `row_col_of` or `cell_of` (the pair must be inverse).
#[test]
fn row_col_and_cell_are_inverse_over_a_grid_of_values() {
    for width in 1..=40_u16 {
        for off in 0..=200_u32 {
            let (row, col) = row_col_of(off, width);
            assert!(col < width);
            assert_eq!(cell_of(row, col, width), off, "width {width} off {off}");
        }
    }
}

#[test]
fn offsets_near_u32_max_saturate_instead_of_wrapping() {
    assert_eq!(cell_of(u32::MAX, 3, 80), u32::MAX);
    assert_eq!(rows_for(u32::MAX, 1), u32::MAX);
}

/// Catches: `>` turned into `>=` in the spacer-head test (a wide cluster that exactly fits
/// at the last two columns must not wrap).
#[test]
fn a_wide_cluster_that_fits_does_not_wrap() {
    let (p, s) = place_step(PlaceState { row: 0, col: 2 }, 2, 4);
    assert_eq!((p.row, p.col, p.head, p.clipped), (0, 2, false, false));
    assert_eq!((s.row, s.col), (0, 4));
}

#[test]
fn a_wide_cluster_at_the_last_column_wraps_with_a_spacer_head() {
    let (p, s) = place_step(PlaceState { row: 0, col: 3 }, 2, 4);
    assert_eq!((p.row, p.col, p.head), (1, 0, true));
    assert_eq!((s.row, s.col), (1, 2));
}

#[test]
fn a_full_row_wraps_before_the_next_cluster_without_a_head() {
    let (p, _) = place_step(PlaceState { row: 0, col: 4 }, 1, 4);
    assert_eq!((p.row, p.col, p.head), (1, 0, false));
}

#[test]
fn a_wide_cluster_in_a_one_column_grid_is_clipped_and_consumes_the_column() {
    let (p, s) = place_step(PlaceState { row: 0, col: 0 }, 2, 1);
    assert!(p.clipped);
    assert_eq!((p.row, p.col), (0, 0));
    assert_eq!((s.row, s.col), (0, 1));
}

use tililix_engine::storage::wrap::{byte_of_cell, locate_byte, rows_of_text, WrapCursor, Wrapped};
use tililix_engine::unicode::{ClusterLimits, WidthMode};

#[path = "support/mini_printer.rs"]
mod mini_printer;

const LIMITS: ClusterLimits = ClusterLimits {
    max_scalars: 65,
    max_bytes: 260,
};

/// Naive model: fill a `width`-column grid cluster by cluster, building each row as a string
/// and a spacer head as a space marker; independent of `place_step`.
fn naive_rows(text: &str, width: u16, mode: WidthMode) -> Vec<String> {
    let width = usize::from(width.max(1));
    let mut rows = vec![String::new()];
    let mut used = 0_usize;
    for (cluster, w) in tililix_engine::unicode::clusters(text, mode, LIMITS) {
        let w = usize::from(w.clamp(1, 2));
        if used >= width || (used > 0 && used + w > width) {
            rows.push(String::new());
            used = 0;
        }
        if let Some(last) = rows.last_mut() {
            last.push_str(cluster);
        }
        used = (used + w).min(width);
    }
    rows
}

/// Rebuilds rows from `Wrapped` segments.
fn wrapped_rows(text: &str, width: u16, mode: WidthMode) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    for seg in Wrapped::new(text, mode, width) {
        let row = seg.at.row as usize;
        while rows.len() <= row {
            rows.push(String::new());
        }
        rows[row].push_str(seg.text);
    }
    if rows.is_empty() {
        rows.push(String::new());
    }
    rows
}

/// Axes varied: width in {1,2,3,5,8,20}, both width modes, 300 pseudo-random strings over the
/// mini_printer ALPHABET. Axes fixed: no styles and no grid (wrap never sees them), the
/// cluster limits (the production constants, so the test follows them).
/// Catches: `>` to `>=` in the head test; dropping the full-row wrap.
#[test]
fn wrapped_segments_equal_a_naive_grid_fill() {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..300 {
        let len = (next() % 24) as usize;
        let text: String = (0..len)
            .filter_map(|_| {
                let i = (next() % mini_printer::ALPHABET.len() as u64) as usize;
                char::from_u32(mini_printer::ALPHABET[i])
            })
            .collect();
        for width in [1_u16, 2, 3, 5, 8, 20] {
            for mode in [WidthMode::Grapheme, WidthMode::Legacy] {
                assert_eq!(
                    wrapped_rows(&text, width, mode),
                    naive_rows(&text, width, mode),
                    "text {text:?} width {width} {mode:?}"
                );
            }
        }
    }
}

/// Catches: `byte` computed as a running sum instead of from the pointer (gaps between
/// clusters, such as dropped scalars, would shift every later offset).
#[test]
fn segment_bytes_and_cells_index_the_source_text() {
    let text = "ab\u{4E00}c\u{301}d";
    let mut cells = 0_u32;
    for seg in Wrapped::new(text, WidthMode::Grapheme, 80) {
        assert_eq!(&text[seg.byte as usize..][..seg.text.len()], seg.text);
        assert_eq!(seg.cell, cells);
        cells += u32::from(seg.cells);
    }
    assert_eq!(cells, 6);
}

/// Catches: `byte` computed as a running sum of segment lengths. In grapheme mode the clusterer
/// drops a zero-width space between clusters, so the second cluster starts three bytes later
/// than the sum of the first cluster's length. A soft hyphen (below U+0100) is a cluster of its
/// own and is not dropped.
#[test]
fn segment_bytes_skip_the_scalars_the_clusterer_drops() {
    let text = "a\u{200B}b";
    let segs: Vec<_> = Wrapped::new(text, WidthMode::Grapheme, 80)
        .map(|s| (s.text, s.byte, s.cell))
        .collect();
    assert_eq!(segs, vec![("a", 0, 0), ("b", 4, 1)]);
    let kept: Vec<_> = Wrapped::new("a\u{AD}b", WidthMode::Grapheme, 80)
        .map(|s| s.text)
        .collect();
    assert_eq!(kept, vec!["a", "\u{AD}", "b"]);
}

#[test]
fn rows_of_text_counts_like_the_segments() {
    for width in 1..=9_u16 {
        let text = "a\u{4E00}b\u{4E00}\u{4E00}c";
        let rows = rows_of_text(text, WidthMode::Grapheme, width);
        assert_eq!(
            rows as usize,
            wrapped_rows(text, width, WidthMode::Grapheme).len()
        );
    }
}

#[test]
fn locate_byte_and_byte_of_cell_agree() {
    let text = "ab\u{4E00}cd";
    for (byte, expect_cell) in [(0_u32, 0_u32), (1, 1), (2, 2), (5, 4), (6, 5)] {
        assert_eq!(
            locate_byte(text, WidthMode::Grapheme, byte),
            Some(expect_cell)
        );
    }
    assert_eq!(
        locate_byte(text, WidthMode::Grapheme, 3),
        None,
        "inside a scalar"
    );
    assert_eq!(byte_of_cell(text, WidthMode::Grapheme, 4), Some(5));
    assert_eq!(
        byte_of_cell(text, WidthMode::Grapheme, 3),
        None,
        "inside a wide cluster"
    );
}

/// Catches: a resume that restarts the scan instead of continuing it.
#[test]
fn a_cursor_resumes_at_a_cluster_boundary() {
    let text = "abc\u{4E00}def";
    let mut first = Wrapped::new(text, WidthMode::Grapheme, 3);
    let mut taken = Vec::new();
    for _ in 0..3 {
        taken.push(first.next().expect("segment").text.to_owned());
    }
    let cursor: WrapCursor = first.cursor();
    let rest: Vec<String> = Wrapped::resume(text, WidthMode::Grapheme, 3, cursor)
        .map(|s| s.text.to_owned())
        .collect();
    taken.extend(rest);
    assert_eq!(taken.concat(), text);
}
