//! Logical lines of the live grid, their placement at a new width, and cursor mapping.

use crate::storage::cell::{Cell, Wide};
use crate::storage::grid::RowFlags;
use crate::storage::resize::place::{place_cells, PlacedRow};
use crate::storage::tables::Tables;

/// One old live row, copied out of the grid.
#[derive(Clone, Debug)]
pub(crate) struct SrcRow {
    pub cells: Vec<Cell>,
    pub wrap: bool,
    pub cont: bool,
    pub no_reflow: bool,
    pub flags: RowFlags,
}

impl SrcRow {
    /// A source row out of a placed one, for round-trip tests.
    #[cfg(test)]
    pub(crate) fn from_placed(p: &PlacedRow) -> SrcRow {
        SrcRow {
            cells: p.cells.clone(),
            wrap: p.wrap,
            cont: p.continuation,
            no_reflow: false,
            flags: RowFlags::EMPTY,
        }
    }
}

/// One logical line: its cells, where each old row started in them, and the flags of its first row.
#[derive(Clone, Debug)]
pub(crate) struct Logical {
    pub cells: Vec<Cell>,
    pub row_starts: Vec<usize>,
    pub no_reflow: bool,
    pub flags: RowFlags,
}

/// Groups rows into logical lines by the `wrap` flag. A spacer head ending a wrapped row is
/// padding and is dropped; the last row of a line loses its trailing empty cells
/// ([`Cell::is_empty`]). A `no_reflow` row is a line of its own whatever its flags say.
pub(crate) fn collect_lines(rows: &[SrcRow], tables: &Tables) -> Vec<Logical> {
    let mut out: Vec<Logical> = Vec::new();
    let mut open = false;
    for r in rows {
        let join = open && !r.no_reflow && r.cont;
        if !join {
            out.push(Logical {
                cells: Vec::new(),
                row_starts: Vec::new(),
                no_reflow: r.no_reflow,
                flags: r.flags,
            });
        }
        let Some(line) = out.last_mut() else { continue };
        line.row_starts.push(line.cells.len());
        let mut take = r.cells.len();
        let continues = r.wrap && !r.no_reflow;
        if continues {
            if r.cells.last().is_some_and(|c| c.wide() == Wide::SpacerHead) {
                take = take.saturating_sub(1);
            }
        } else {
            while take > 0
                && r.cells
                    .get(take.saturating_sub(1))
                    .is_some_and(|c| c.is_empty(tables))
            {
                take = take.saturating_sub(1);
            }
        }
        line.cells.extend(r.cells.iter().take(take).copied());
        open = continues;
    }
    out
}

/// Places one logical line at `width`: wrapped like `place_cells`, or cut and padded to one
/// row for a `no_reflow` line (a cut wide cell is blanked).
pub(crate) fn place_line(line: &Logical, width: u16) -> Vec<PlacedRow> {
    if !line.no_reflow {
        return place_cells(&line.cells, width);
    }
    let w = usize::from(width.max(1));
    let mut cells: Vec<Cell> = line.cells.iter().take(w).copied().collect();
    if cells.last().is_some_and(|c| c.wide() == Wide::Wide) {
        if let Some(last) = cells.last_mut() {
            *last = Cell::EMPTY;
        }
    }
    // A head is padding for a wrap the new row no longer has: left in place it would sit mid-row.
    for c in &mut cells {
        if c.wide() == Wide::SpacerHead {
            *c = Cell::EMPTY;
        }
    }
    cells.resize(w, Cell::EMPTY);
    vec![PlacedRow {
        cells,
        wrap: false,
        continuation: false,
        start: 0,
    }]
}

/// Maps a cursor on line offset `offset` (a column counted in cells from the line start) to
/// `(row in the line, col, pending_wrap)` at `new_width`. `starts` are the new rows' first cell
/// offsets, `line_len` the line's cell count, `old_rows` how many rows the line had before and
/// `old_col` the cursor's old column. A real cell follows its cell; a pending wrap stays pending
/// only when the cell is in the last column and otherwise moves one column right; a cell past
/// the end of the line keeps its column when the line was and is one row, else it goes to the
/// last row at its offset from that row's start, clamped to the width.
pub(crate) fn map_cursor(
    starts: &[usize],
    line_len: usize,
    offset: usize,
    pending: bool,
    old_rows: usize,
    old_col: usize,
    new_width: u16,
) -> (usize, u16, bool) {
    let w = usize::from(new_width.max(1));
    let last = starts.len().saturating_sub(1);
    let col_of = |v: usize| u16::try_from(v.min(w.saturating_sub(1))).unwrap_or(u16::MAX);
    if offset >= line_len {
        if old_rows <= 1 && starts.len() <= 1 {
            return (0, col_of(old_col), false);
        }
        let from = starts.get(last).copied().unwrap_or(0);
        return (last, col_of(offset.saturating_sub(from)), false);
    }
    let row = starts.partition_point(|&s| s <= offset).saturating_sub(1);
    let from = starts.get(row).copied().unwrap_or(0);
    let col = offset.saturating_sub(from);
    if pending {
        if col.saturating_add(1) >= w {
            return (row, col_of(col), true);
        }
        return (row, col_of(col.saturating_add(1)), false);
    }
    (row, col_of(col), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::cell::{Cell, CellFlags, Content, Semantic, Wide};
    use crate::storage::grid::RowFlags;
    use crate::storage::style::StyleId;

    fn n(c: char) -> Cell {
        Cell::new(
            Content::scalar(c),
            StyleId::DEFAULT,
            CellFlags::new(Wide::Narrow, Semantic::None, false),
        )
    }
    fn row(text: &str, width: usize, wrap: bool, cont: bool) -> SrcRow {
        let mut cells: Vec<Cell> = text.chars().map(n).collect();
        cells.resize(width, Cell::EMPTY);
        SrcRow {
            cells,
            wrap,
            cont,
            no_reflow: false,
            flags: RowFlags::EMPTY,
        }
    }
    fn tables() -> Tables {
        Tables::new(crate::storage::budget::TableBudgets::default(), 1)
    }
    fn text(rows: &[crate::storage::resize::PlacedRow]) -> Vec<String> {
        rows.iter()
            .map(|r| {
                r.cells
                    .iter()
                    .map(|c| c.scalar().unwrap_or(' '))
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn rows_join_on_the_wrap_flag_and_trailing_blanks_of_a_hard_line_are_trimmed() {
        let rows = vec![
            row("abc", 3, true, false),
            row("de", 3, false, true),
            row("x", 3, false, false),
        ];
        let lines = collect_lines(&rows, &tables());
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0].cells.len(),
            5,
            "abcde, the blank third cell of `de` is trimmed"
        );
        assert_eq!(lines[0].row_starts, [0, 3]);
        assert_eq!(lines[1].cells.len(), 1);
    }

    /// Catches: a spacer head at the end of a wrapped row being kept as a cell of the line.
    #[test]
    fn a_spacer_head_is_padding_not_content() {
        let mut first = row("ab", 3, true, false);
        first.cells[2] = Cell::spacer_head(StyleId::DEFAULT);
        let wide = SrcRow {
            cells: vec![
                Cell::new(
                    Content::scalar('\u{4e2d}'),
                    StyleId::DEFAULT,
                    CellFlags::new(Wide::Wide, Semantic::None, false),
                ),
                Cell::spacer_tail(StyleId::DEFAULT),
                Cell::EMPTY,
            ],
            wrap: false,
            cont: true,
            no_reflow: false,
            flags: RowFlags::EMPTY,
        };
        let lines = collect_lines(&[first, wide], &tables());
        assert_eq!(lines[0].cells.len(), 4, "a b wide tail");
        assert_eq!(lines[0].row_starts, [0, 2]);
    }

    #[test]
    fn a_no_reflow_row_is_a_line_of_its_own_even_when_wrapped() {
        let mut a = row("abc", 3, true, false);
        a.no_reflow = true;
        let b = row("de", 3, false, true);
        let lines = collect_lines(&[a, b], &tables());
        assert_eq!(lines.len(), 2);
        assert!(lines[0].no_reflow && !lines[1].no_reflow);
    }

    #[test]
    fn narrowing_and_widening_round_trip_the_text() {
        let rows = vec![row("hello wo", 8, true, false), row("rld", 8, false, true)];
        let lines = collect_lines(&rows, &tables());
        let narrow = place_line(&lines[0], 5);
        assert_eq!(text(&narrow), ["hello", " worl", "d"]);
        let back = collect_lines(
            &narrow.iter().map(SrcRow::from_placed).collect::<Vec<_>>(),
            &tables(),
        );
        assert_eq!(back[0].cells, lines[0].cells);
    }

    #[test]
    fn a_no_reflow_line_is_cut_or_padded_never_wrapped() {
        let mut r = row("abcdefgh", 8, false, false);
        r.no_reflow = true;
        let lines = collect_lines(&[r], &tables());
        let rows = place_line(&lines[0], 4);
        assert_eq!(text(&rows), ["abcd"]);
        assert!(!rows[0].wrap);
    }

    // The cursor rules: a real cell follows its cell.
    #[test]
    fn a_cursor_on_a_cell_follows_the_cell() {
        let starts = [0, 5, 10];
        assert_eq!(map_cursor(&starts, 14, 7, false, 3, 7, 5), (1, 2, false));
        assert_eq!(map_cursor(&[0, 3], 14, 7, false, 3, 7, 5), (1, 4, false));
    }

    /// Catches: ignoring `pending_wrap` (the cursor would land one column early and print over
    /// the last character).
    #[test]
    fn pending_wrap_stays_pending_only_on_the_last_column() {
        // old width 5, cursor on the last cell of row 0 with the flag, new width 5: stays pending
        assert_eq!(map_cursor(&[0], 5, 4, true, 1, 4, 5), (0, 4, true));
        // new width 8: the cell is at col 4, not the last: the cursor moves right, flag cleared
        assert_eq!(map_cursor(&[0], 5, 4, true, 1, 4, 8), (0, 5, false));
        // new width 3: the cell wraps to row 1 col 0 of [0,3]: col+1, not pending
        assert_eq!(map_cursor(&[0, 3], 5, 4, true, 1, 4, 3), (1, 2, false));
    }

    #[test]
    fn a_virtual_cell_keeps_its_column_on_one_row_before_and_after() {
        assert_eq!(map_cursor(&[0], 3, 9, false, 1, 9, 12), (0, 9, false));
        assert_eq!(
            map_cursor(&[0], 3, 9, false, 1, 9, 6),
            (0, 5, false),
            "clamped to the new width"
        );
    }

    #[test]
    fn a_virtual_cell_on_a_multi_row_line_goes_to_the_last_row() {
        // line of 7 cells in rows starting [0, 4]; the cursor stands at offset 10 (col 6 of the last row)
        assert_eq!(map_cursor(&[0, 4], 7, 10, false, 2, 6, 4), (1, 3, false));
    }
}
