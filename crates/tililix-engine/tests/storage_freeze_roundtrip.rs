//! Freeze at width A, wrap at width B == print at width B.

#[path = "support/mini_printer.rs"]
mod mini_printer;

use tililix_engine::storage::wrap::Wrapped;
use tililix_engine::storage::{
    CellAttrs, Fill, Region, Screen, ScreenKey, Size, StyleId, TableBudgets, Tables, Wide,
};
use tililix_engine::unicode::{clusters, ClusterLimits, WidthMode};

const LIMITS: ClusterLimits = ClusterLimits {
    max_scalars: 65,
    max_bytes: 260,
};

/// Prints `text` into a fresh screen at `cols` columns the way a printer does: wrap on a full
/// row, a spacer head when a wide cluster would straddle the edge.
fn print(text: &str, cols: u16, mode: WidthMode) -> (Screen, Tables) {
    let rows = 64;
    let mut s = Screen::new(ScreenKey::Primary, Size { rows, cols }).expect("screen");
    let mut t = Tables::new(TableBudgets::default(), 5);
    let (mut row, mut col) = (0_u16, 0_u16);
    for (cluster, w) in clusters(text, mode, LIMITS) {
        let w = u16::from(w.clamp(1, 2));
        if col >= cols || (col > 0 && col + w > cols) {
            if col < cols {
                s.grid_mut().set_spacer_head(row);
            }
            let f = s.grid().row_flags(row).with_wrap(true);
            s.grid_mut().set_row_flags(row, f);
            row += 1;
            col = 0;
            let f = s.grid().row_flags(row).with_wrap_continuation(true);
            s.grid_mut().set_row_flags(row, f);
        }
        let _ = s.grid_mut().put_cluster(
            &mut t,
            row,
            col,
            cluster,
            w as u8,
            StyleId::DEFAULT,
            CellAttrs::NONE,
        );
        col += w;
    }
    (s, t)
}

/// The text of each grid row: scalars and clusters, spacers skipped, empty cells skipped.
fn grid_rows(s: &Screen, t: &Tables, used: usize) -> Vec<String> {
    (0..used)
        .map(|r| {
            let mut out = String::new();
            for c in s.grid().row_cells(u16::try_from(r).unwrap()) {
                if matches!(c.wide(), Wide::SpacerTail | Wide::SpacerHead) {
                    continue;
                }
                if let Some(ch) = c.scalar() {
                    out.push(ch);
                } else if let Some(i) = c.cluster_index() {
                    out.push_str(t.cluster(i));
                }
            }
            out
        })
        .collect()
}

fn wrapped_rows(text: &str, width: u16, mode: WidthMode) -> Vec<String> {
    let mut rows: Vec<String> = vec![String::new()];
    for seg in Wrapped::new(text, mode, width) {
        while rows.len() <= seg.at.row as usize {
            rows.push(String::new());
        }
        rows[seg.at.row as usize].push_str(seg.text);
    }
    rows
}

fn freeze_all(mut s: Screen, t: &Tables) -> Screen {
    let full = Region::full(s.size());
    let rows = s.size().rows;
    s.scroll_up(t, full, rows, Fill::BLANK);
    s.settle(t);
    s
}

/// Axes varied: A and B in {2,3,5,8}, both width modes, 200 pseudo-random strings over the
/// mini_printer ALPHABET (marks, joiners, emoji, Hangul, Indic, regional indicators).
/// Axes fixed: no styles or links (runs have their own tests), strings never end in a blank
/// (a hard line trims them by design), widths of at least 2 (a wide cluster in one column is
/// clipped, which the kernel tests cover), a screen tall enough that nothing scrolls before
/// the freeze (the freeze path is the subject, not scrolling).
/// Catches: a text or cell-count loss in the freezer, a wrong spacer-head rule, a wrong width of a
/// wide cell, and a cluster split by the stored text.
#[test]
fn freeze_then_wrap_equals_printing_at_the_new_width() {
    let mut seed = 0x1234_5678_9ABC_DEF1_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..200 {
        let len = (next() % 20) as usize + 1;
        let mut text: String = (0..len)
            .filter_map(|_| {
                let i = (next() % mini_printer::ALPHABET.len() as u64) as usize;
                char::from_u32(mini_printer::ALPHABET[i])
            })
            .collect();
        while text.ends_with(' ') {
            text.pop();
        }
        for mode in [WidthMode::Grapheme, WidthMode::Legacy] {
            // The printer drops the scalars the clusterer drops (zero-width space, soft hyphen), so
            // the text a grid holds, and the freezer stores, is the clusters joined, not the input.
            let printed: String = clusters(&text, mode, LIMITS).map(|(c, _)| c).collect();
            let text = printed.trim_end_matches(' ').to_owned();
            for a in [2_u16, 3, 5, 8] {
                let (s, t) = print(&text, a, mode);
                let s = freeze_all(s, &t);
                let id = s.frozen().first_line();
                let line = s.frozen().line(id).expect("stored").expect("decodes");
                assert_eq!(line.text, text, "stored text, width {a} {mode:?}");
                for b in [2_u16, 3, 5, 8] {
                    let (direct, td) = print(&text, b, mode);
                    let used = wrapped_rows(&text, b, mode).len();
                    assert_eq!(
                        wrapped_rows(&line.text, b, mode),
                        grid_rows(&direct, &td, used),
                        "{text:?} frozen at {a}, wrapped to {b}, {mode:?}"
                    );
                }
            }
        }
    }
}
