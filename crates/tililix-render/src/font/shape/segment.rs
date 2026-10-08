//! Run segmentation of one row: Ghostty's run-iterator rules, except that underline and
//! strikethrough never break a run and blanks break only behind a switch.

use super::{CellInput, CellKind};
use crate::font::sprite::is_sprite;

/// How a run is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunKind {
    /// Shaped by Pango (or found in the run cache).
    Text,
    /// One procedural sprite cell, never shaped.
    Sprite,
}

/// Cells `start..end` of the row; the spacers of its wide cells are inside the range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Run {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) kind: RunKind,
}

/// Replaces `runs` with the runs of `cells` in column order. Trailing blanks (and every blank
/// when `break_at_blanks`) belong to no run; a spacer never starts one.
pub(super) fn segment(cells: &[CellInput<'_>], break_at_blanks: bool, runs: &mut Vec<Run>) {
    runs.clear();
    let end = trimmed_len(cells);
    let mut open: Option<usize> = None;
    let mut prev: Option<usize> = None;
    for (i, cell) in cells[..end].iter().enumerate() {
        if cell.kind == CellKind::Spacer {
            continue;
        }
        let sprite = cell.extra.is_none() && is_sprite(cell.c);
        let skip_blank = break_at_blanks && is_blank(cell);
        if sprite || skip_blank || prev.is_some_and(|p| breaks_between(cells, p, i)) {
            if let Some(start) = open.take() {
                runs.push(Run {
                    start,
                    end: i,
                    kind: RunKind::Text,
                });
            }
            prev = None;
        }
        if sprite {
            runs.push(Run {
                start: i,
                end: i + 1 + spacers_after(&cells[..end], i),
                kind: RunKind::Sprite,
            });
            continue;
        }
        if skip_blank {
            continue;
        }
        open.get_or_insert(i);
        prev = Some(i);
    }
    if let Some(start) = open {
        runs.push(Run {
            start,
            end,
            kind: RunKind::Text,
        });
    }
}

/// Length of the row without its trailing blanks, keeping the spacer of a last wide cell.
fn trimmed_len(cells: &[CellInput<'_>]) -> usize {
    match cells
        .iter()
        .rposition(|c| c.kind != CellKind::Spacer && !is_blank(c))
    {
        Some(last) => last + 1 + spacers_after(cells, last),
        None => 0,
    }
}

/// Number of spacer cells right after cell `i`.
fn spacers_after(cells: &[CellInput<'_>], i: usize) -> usize {
    cells[i + 1..]
        .iter()
        .take_while(|c| c.kind == CellKind::Spacer)
        .count()
}

/// A narrow single-scalar space or never-written cell.
fn is_blank(cell: &CellInput<'_>) -> bool {
    cell.kind == CellKind::Narrow && cell.extra.is_none() && matches!(cell.c, ' ' | '\0')
}

/// Whether a run must end between non-spacer cells `p` and `i` (`p < i`).
fn breaks_between(cells: &[CellInput<'_>], p: usize, i: usize) -> bool {
    let (a, b) = (&cells[p], &cells[i]);
    a.fg != b.fg
        || a.style != b.style
        || is_cursor(cells, p)
        || is_cursor(cells, i)
        || bad_ligature(a, b)
}

/// The cursor sits on cell `i` or on the spacer of wide cell `i`.
fn is_cursor(cells: &[CellInput<'_>], i: usize) -> bool {
    cells[i].is_cursor
        || cells
            .get(i + 1)
            .is_some_and(|n| n.kind == CellKind::Spacer && n.is_cursor)
}

/// `f|i`, `f|l`, `s|t` between two plain narrow cells: split so prose ligatures never form.
fn bad_ligature(a: &CellInput<'_>, b: &CellInput<'_>) -> bool {
    let plain = |c: &CellInput<'_>| c.kind == CellKind::Narrow && c.extra.is_none();
    plain(a) && plain(b) && matches!((a.c, b.c), ('f', 'i') | ('f', 'l') | ('s', 't'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::FontStyle;
    use RunKind::{Sprite, Text};

    const FG: [u8; 4] = [200, 200, 200, 255];
    const ACUTE_I: [char; 2] = ['i', '\u{301}'];

    fn cell(c: char) -> CellInput<'static> {
        CellInput {
            c,
            extra: None,
            kind: CellKind::Narrow,
            style: FontStyle::Regular,
            fg: FG,
            is_cursor: false,
        }
    }

    fn wide(c: char) -> CellInput<'static> {
        CellInput {
            kind: CellKind::Wide,
            ..cell(c)
        }
    }

    fn spacer() -> CellInput<'static> {
        CellInput {
            kind: CellKind::Spacer,
            ..cell('\0')
        }
    }

    fn row(s: &str) -> Vec<CellInput<'static>> {
        s.chars().map(cell).collect()
    }

    fn spans(cells: &[CellInput<'_>], blanks: bool) -> Vec<(usize, usize, RunKind)> {
        let mut runs = vec![Run {
            start: 9,
            end: 9,
            kind: Text,
        }];
        segment(cells, blanks, &mut runs);
        runs.iter().map(|r| (r.start, r.end, r.kind)).collect()
    }

    #[test]
    fn trailing_blanks_are_trimmed() {
        assert_eq!(spans(&row("ab  \0 "), false), [(0, 2, Text)]);
        assert_eq!(spans(&row("   "), false), []);
    }

    #[test]
    fn leading_and_interior_blanks_stay_in_the_run() {
        assert_eq!(spans(&row(" a b"), false), [(0, 4, Text)]);
    }

    #[test]
    fn fg_and_style_changes_break() {
        let mut cells = row("abcd");
        cells[1].fg = [1, 2, 3, 255];
        cells[3].style = FontStyle::Bold;
        assert_eq!(
            spans(&cells, false),
            [(0, 1, Text), (1, 2, Text), (2, 3, Text), (3, 4, Text)]
        );
    }

    #[test]
    fn the_cursor_cell_is_its_own_run() {
        let mut cells = row("abcde");
        cells[2].is_cursor = true;
        assert_eq!(
            spans(&cells, false),
            [(0, 2, Text), (2, 3, Text), (3, 5, Text)]
        );
    }

    #[test]
    fn a_cursor_on_a_spacer_isolates_its_wide_cell() {
        let mut cursor_spacer = spacer();
        cursor_spacer.is_cursor = true;
        let cells = [cell('a'), wide('漢'), cursor_spacer, cell('b')];
        assert_eq!(
            spans(&cells, false),
            [(0, 1, Text), (1, 3, Text), (3, 4, Text)]
        );
    }

    #[test]
    fn fi_fl_st_split_between_plain_cells() {
        assert_eq!(
            spans(&row("fist"), false),
            [(0, 1, Text), (1, 3, Text), (3, 4, Text)]
        );
        assert_eq!(spans(&row("fl"), false), [(0, 1, Text), (1, 2, Text)]);
    }

    #[test]
    fn fi_does_not_split_when_a_cell_is_a_grapheme() {
        let mut cells = row("fi");
        cells[1].extra = Some(&ACUTE_I[..]);
        assert_eq!(spans(&cells, false), [(0, 2, Text)]);
    }

    #[test]
    fn sprites_are_runs_of_their_own() {
        assert_eq!(
            spans(&row("a\u{2500}\u{2500}b"), false),
            [(0, 1, Text), (1, 2, Sprite), (2, 3, Sprite), (3, 4, Text)]
        );
    }

    #[test]
    fn blanks_break_only_when_switched_on() {
        assert_eq!(spans(&row("ab cd"), false), [(0, 5, Text)]);
        assert_eq!(spans(&row("ab cd"), true), [(0, 2, Text), (3, 5, Text)]);
    }

    #[test]
    fn spacers_never_start_a_run_and_stay_with_their_wide_cell() {
        assert_eq!(spans(&[spacer(), cell('a')], false), [(1, 2, Text)]);
        assert_eq!(
            spans(&[cell('a'), wide('漢'), spacer()], false),
            [(0, 3, Text)]
        );
    }
}
