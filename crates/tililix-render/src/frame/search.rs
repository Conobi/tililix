//! Search highlights in a frame: match boxes drawn after the cell backgrounds, and the
//! highlight colours of the glyphs and grid cells they cover. The runs come from
//! `Snapshot::visible_search`, which has already dropped stale highlights (basis check),
//! cells outside the view and concealed cells.

use tililix_vt::snapshot::{SearchRun, Snapshot};

use super::rows::{sat_u16, DECORATION};
use crate::gl::instances::{glyph_flags, BgInstance, GlyphInstance};
use crate::types::SearchColors;

/// The highlight over one cell. A selected match wins over a plain one (`Ord`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Mark {
    #[default]
    None,
    Match,
    Selected,
}

impl Mark {
    /// The mark `run` paints.
    fn of(run: &SearchRun) -> Self {
        if run.selected {
            Self::Selected
        } else {
            Self::Match
        }
    }

    /// `(fg, bg)` of this highlight; None for `Mark::None`.
    pub(super) fn colours(self, c: &SearchColors) -> Option<([u8; 3], [u8; 3])> {
        match self {
            Self::None => None,
            Self::Match => Some((c.match_fg, c.match_bg)),
            Self::Selected => Some((c.selected_fg, c.selected_bg)),
        }
    }
}

/// `snap.visible_search()` sorted by row, plain runs before selected ones within a row: the
/// order `runs_in_row` needs and boxes are drawn in.
pub(super) fn sorted_runs(snap: &Snapshot) -> Vec<SearchRun> {
    let mut runs = snap.visible_search();
    runs.sort_unstable_by_key(|r| (r.row, r.selected, r.first, r.last));
    runs
}

/// The runs of viewport row `row` in `runs`, which must be sorted by row (`sorted_runs`).
pub(super) fn runs_in_row(runs: &[SearchRun], row: usize) -> &[SearchRun] {
    let start = runs.partition_point(|r| r.row < row);
    let len = runs[start..].partition_point(|r| r.row == row);
    &runs[start..start + len]
}

/// Replaces `out` with one mark per column, `cols` long, from one row's runs in
/// `sorted_runs` order (each kind by first column). Columns past the grid are ignored.
/// O(cols + runs): each kind writes a column at most once, however deep its runs overlap.
pub(super) fn row_marks(runs: &[SearchRun], cols: usize, out: &mut Vec<Mark>) {
    out.clear();
    out.resize(cols, Mark::None);
    // Per kind (plain, selected): the columns below are already written.
    let mut filled = [0usize; 2];
    for run in runs {
        let kind = Mark::of(run);
        let done = &mut filled[usize::from(run.selected)];
        let end = run.last.saturating_add(1).min(cols);
        if let Some(marks) = out.get_mut(run.first.max(*done)..end) {
            for mark in marks {
                *mark = (*mark).max(kind);
            }
        }
        *done = (*done).max(end);
    }
}

/// Marks in `dirty` every row whose runs differ between `old` and `new`, both from
/// `sorted_runs`; rows past `dirty` are ignored. O(runs).
pub(super) fn mark_changed_rows(old: &[SearchRun], new: &[SearchRun], dirty: &mut [bool]) {
    let (mut old, mut new) = (old, new);
    while let Some(row) = [old.first(), new.first()]
        .into_iter()
        .flatten()
        .map(|r| r.row)
        .min()
    {
        let (was, now) = (runs_in_row(old, row), runs_in_row(new, row));
        if was != now {
            if let Some(d) = dirty.get_mut(row) {
                *d = true;
            }
        }
        old = &old[was.len()..];
        new = &new[now.len()..];
    }
}

/// Appends one opaque box per stretch of equal highlight in `marks`, viewport row `row`'s
/// `row_marks`: overlapping matches cover each cell once, so the boxes never outnumber the
/// cells. Appended after the rows' backgrounds, before any text.
pub(super) fn row_backgrounds(
    row: usize,
    marks: &[Mark],
    colours: &SearchColors,
    out: &mut Vec<BgInstance>,
) {
    let mut col = 0;
    for stretch in marks.chunk_by(|a, b| a == b) {
        let colour = stretch.first().and_then(|mark| mark.colours(colours));
        if let Some((_, [r, g, b])) = colour {
            out.push(BgInstance {
                col: sat_u16(col as u64),
                row: sat_u16(row as u64),
                span: sat_u16(stretch.len() as u64),
                _pad: 0,
                color: [r, g, b, 255],
            });
        }
        col += stretch.len();
    }
}

/// Gives the glyphs anchored in marked cells the highlight colours. Atlas text takes the fg
/// and is corrected against the highlight bg. Redacted blocks (solid quads anchored to a
/// cell) take the fg. Colour glyphs and decorations keep theirs. `glyphs` and `cells` are one
/// row's parallel slices, and `marks` that row's `row_marks`.
pub(super) fn recolour(
    glyphs: &mut [GlyphInstance],
    cells: &[u16],
    marks: &[Mark],
    colours: &SearchColors,
) {
    for (g, &cell) in glyphs.iter_mut().zip(cells) {
        if cell == DECORATION || g.flags & glyph_flags::COLOR_ATLAS != 0 {
            continue;
        }
        let Some((fg, bg)) = marks
            .get(usize::from(cell))
            .and_then(|mark| mark.colours(colours))
        else {
            continue;
        };
        g.color = opaque(fg);
        if g.flags & glyph_flags::SOLID == 0 {
            g.bg = opaque(bg);
        }
    }
}

fn opaque([r, g, b]: [u8; 3]) -> [u8; 4] {
    [r, g, b, 255]
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(super) fn run(row: usize, first: usize, last: usize, selected: bool) -> SearchRun {
        SearchRun {
            row,
            first,
            last,
            selected,
        }
    }

    #[test]
    fn runs_in_row_finds_the_rows_runs() {
        let runs = [
            run(0, 1, 2, false),
            run(2, 0, 0, false),
            run(2, 4, 5, true),
            run(5, 0, 1, false),
        ];
        assert_eq!(runs_in_row(&runs, 0), &runs[..1]);
        assert_eq!(runs_in_row(&runs, 2), &runs[1..3]);
        assert!(runs_in_row(&runs, 1).is_empty());
        assert!(runs_in_row(&runs, 9).is_empty());
    }

    #[test]
    fn row_marks_let_the_selected_match_win() {
        use Mark::{Match as M, None as N, Selected as S};
        let mut marks = Vec::new();
        row_marks(
            &[
                run(0, 1, 3, false),
                run(0, 2, 2, true),
                run(0, 5, 99, false),
            ],
            7,
            &mut marks,
        );
        assert_eq!(marks, [N, M, S, M, N, M, M]);
        row_marks(&[], 3, &mut marks);
        assert_eq!(marks, [N; 3], "the buffer is reset");
    }

    /// (row, col, span) of each box.
    pub(super) fn boxes(out: &[BgInstance]) -> Vec<(u16, u16, u16)> {
        out.iter().map(|b| (b.row, b.col, b.span)).collect()
    }

    #[test]
    fn row_backgrounds_draw_one_box_per_stretch() {
        use Mark::{Match as M, None as N, Selected as S};
        let c = SearchColors::default();
        let mut out = Vec::new();
        row_backgrounds(3, &[N, M, S, S, M, N, N, M], &c, &mut out);
        assert_eq!(boxes(&out), [(3, 1, 1), (3, 2, 2), (3, 4, 1), (3, 7, 1)]);
        let [r, g, b] = c.match_bg;
        assert_eq!(out[0].color, [r, g, b, 255]);
        let [r, g, b] = c.selected_bg;
        assert_eq!(out[1].color, [r, g, b, 255]);
    }

    #[test]
    fn highlighted_glyphs_take_the_highlight_colours() {
        let c = SearchColors::default();
        let under = [30, 30, 46, 255];
        let atlas = GlyphInstance {
            w: 5,
            h: 5,
            color: [200, 200, 200, 255],
            bg: under,
            ..GlyphInstance::default()
        };
        let emoji = GlyphInstance {
            flags: glyph_flags::COLOR_ATLAS,
            ..atlas
        };
        let block = GlyphInstance {
            flags: glyph_flags::SOLID,
            ..atlas
        };
        let mut glyphs = [atlas, emoji, block, atlas, block];
        let cells = [0, 1, 2, DECORATION, 3];
        let marks = [Mark::Match, Mark::Selected, Mark::Selected, Mark::None];
        recolour(&mut glyphs, &cells, &marks, &c);
        let o = |[r, g, b]: [u8; 3]| [r, g, b, 255];
        assert_eq!(
            (glyphs[0].color, glyphs[0].bg),
            (o(c.match_fg), o(c.match_bg)),
            "atlas text"
        );
        assert_eq!(glyphs[1], emoji, "colour glyphs keep their colours");
        assert_eq!(
            (glyphs[2].color, glyphs[2].bg),
            (o(c.selected_fg), under),
            "a redacted block takes the fg only"
        );
        assert_eq!(glyphs[3], atlas, "decorations keep theirs");
        assert_eq!(glyphs[4], block, "an unmarked cell");
    }

    use tililix_vt::snapshot::{SearchHighlights, SelectionSpan, SpanBasis};
    use tililix_vt::Terminal;

    /// Sets highlights in scrollback-absolute spans on `snap`'s own, fresh basis.
    pub(in crate::frame) fn highlight(
        snap: &mut Snapshot,
        matches: &[SelectionSpan],
        selected: Option<SelectionSpan>,
    ) {
        let basis = SpanBasis {
            total: snap.viewport().total,
            origin: snap.origin(),
            screen: snap.screen_key(),
        };
        snap.set_search(SearchHighlights {
            matches: matches.to_vec(),
            selected,
            basis,
        });
    }

    /// The boxes a frame of `snap` draws.
    fn drawn(snap: &Snapshot) -> Vec<(u16, u16, u16)> {
        boxes(&frame_boxes(&sorted_runs(snap), snap.rows(), snap.cols()))
    }

    /// The boxes a frame draws from `runs` (`sorted_runs`) on a `rows` × `cols` grid.
    fn frame_boxes(runs: &[SearchRun], rows: usize, cols: usize) -> Vec<BgInstance> {
        let (mut out, mut marks) = (Vec::new(), Vec::new());
        for row in 0..rows {
            row_marks(runs_in_row(runs, row), cols, &mut marks);
            row_backgrounds(row, &marks, &SearchColors::default(), &mut out);
        }
        out
    }

    /// One row's marks, cell by cell over every run: the reference for `row_marks`.
    fn naive_marks(runs: &[SearchRun], cols: usize) -> Vec<Mark> {
        (0..cols)
            .map(|col| {
                runs.iter()
                    .filter(|r| (r.first..=r.last).contains(&col))
                    .map(Mark::of)
                    .max()
                    .unwrap_or_default()
            })
            .collect()
    }

    /// A screen of `a` searched for 128 `a`s: a match starts at every cell, so runs overlap
    /// about 128 deep. The frame draws one box per stretch of equal marks, not one per run.
    #[test]
    fn overlapping_matches_draw_one_box_per_stretch() {
        let (rows, cols, len) = (60, 200, 128);
        let mut term = Terminal::without_scrollback(rows, cols).expect("terminal");
        term.feed(&vec![b'a'; rows * cols]);
        let mut snap = term.snapshot();
        let at = |i: usize| (i / cols, i % cols);
        let matches: Vec<SelectionSpan> = (0..=rows * cols - len)
            .map(|i| (at(i), at(i + len - 1)))
            .collect();
        highlight(&mut snap, &matches, Some(((25, 0), (25, 127))));
        let runs = sorted_runs(&snap);
        assert!(runs.len() > 10 * rows, "precondition: deep overlap");
        let mut swept = Vec::new();
        let stretches: usize = (0..rows)
            .map(|row| {
                let marks = naive_marks(runs_in_row(&runs, row), cols);
                row_marks(runs_in_row(&runs, row), cols, &mut swept);
                assert_eq!(swept, marks, "row {row}");
                marks
                    .chunk_by(|a, b| a == b)
                    .filter(|s| s[0] != Mark::None)
                    .count()
            })
            .sum();
        let out = frame_boxes(&runs, rows, cols);
        assert!(out.len() <= rows * cols);
        assert_eq!(out.len(), stretches);
        let [r, g, b] = SearchColors::default().selected_bg;
        assert!(
            out.iter()
                .any(|b_| (b_.row, b_.col, b_.span, b_.color) == (25, 0, 128, [r, g, b, 255])),
            "the current match's box"
        );
    }

    #[test]
    fn drawn_boxes_stay_inside_the_viewport() {
        let mut term = Terminal::new(3, 10, 100).expect("terminal");
        term.feed(b"l0\r\nl1\r\nl2\r\nl3\r\nl4");
        term.scroll_viewport_delta(-1);
        let mut snap = term.snapshot();
        assert_eq!(snap.viewport().offset, 1, "absolute rows 1..=3 in view");
        highlight(
            &mut snap,
            &[
                ((0, 0), (0, 1)),
                ((0, 1), (1, 1)),
                ((3, 0), (3, 1)),
                ((4, 0), (4, 1)),
            ],
            None,
        );
        assert_eq!(drawn(&snap), [(0, 0, 2), (2, 0, 2)]);
    }

    #[test]
    fn concealed_cells_get_no_box() {
        let mut term = Terminal::without_scrollback(1, 8).expect("terminal");
        term.feed(b"ab\x1b[8mcd\x1b[0mef");
        let mut snap = term.snapshot();
        highlight(&mut snap, &[((0, 0), (0, 5)), ((0, 2), (0, 3))], None);
        assert_eq!(drawn(&snap), [(0, 0, 2), (0, 4, 2)], "no box on 'cd'");
    }

    #[test]
    fn stale_highlights_draw_no_box() {
        let mut term = Terminal::without_scrollback(2, 8).expect("terminal");
        term.feed(b"foo");
        let mut snap = term.snapshot();
        highlight(&mut snap, &[((0, 0), (0, 2))], None);
        assert_eq!(drawn(&snap), [(0, 0, 3)], "a fresh basis draws");
        let basis = SpanBasis {
            total: snap.viewport().total + 1,
            origin: snap.origin(),
            screen: snap.screen_key(),
        };
        snap.set_search(SearchHighlights {
            matches: vec![((0, 0), (0, 2))],
            selected: None,
            basis,
        });
        assert!(
            drawn(&snap).is_empty(),
            "highlights from a later total are stale"
        );
        let basis = SpanBasis {
            total: snap.viewport().total,
            origin: Some(tililix_vt::snapshot::RowOrigin { base: 7, epoch: 2 }),
            screen: snap.screen_key(),
        };
        snap.set_search(SearchHighlights {
            matches: vec![((0, 0), (0, 2))],
            selected: None,
            basis,
        });
        assert!(
            drawn(&snap).is_empty(),
            "highlights built for another row numbering are stale"
        );
    }

    #[test]
    fn sorted_runs_put_plain_before_selected_within_a_row() {
        let mut term = Terminal::without_scrollback(2, 12).expect("terminal");
        term.feed(b"foo bar foo\r\nfoo");
        let mut snap = term.snapshot();
        highlight(
            &mut snap,
            &[((1, 0), (1, 2)), ((0, 8), (0, 10)), ((0, 0), (0, 2))],
            Some(((0, 0), (0, 2))),
        );
        let runs = sorted_runs(&snap);
        let rows: Vec<usize> = runs.iter().map(|r| r.row).collect();
        assert!(rows.windows(2).all(|w| w[0] <= w[1]), "{runs:?}");
        let row0 = runs_in_row(&runs, 0);
        assert!(row0.last().is_some_and(|r| r.selected), "{row0:?}");
    }

    #[test]
    fn changed_rows_are_the_rows_whose_runs_differ() {
        let old = [
            run(0, 0, 2, false),
            run(1, 0, 2, false),
            run(3, 1, 1, false),
        ];
        let new = [run(0, 0, 2, false), run(1, 0, 2, true), run(2, 4, 5, false)];
        let mut dirty = vec![false; 5];
        mark_changed_rows(&old, &new, &mut dirty);
        assert_eq!(dirty, [false, true, true, true, false]);
        let mut dirty = vec![false; 2];
        mark_changed_rows(&new, &new, &mut dirty);
        assert_eq!(dirty, [false; 2], "unchanged");
    }
}
