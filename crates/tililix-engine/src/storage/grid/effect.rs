//! What each operation does to the soft-wrap chain flags, in one table, and the three stale-spacer-head rules.
//!
//! libghostty's three head behaviours are kept apart: [`Stale::PrintEdge`] (a write over a wide pair at the left
//! edge), [`Stale::CellSplit`] (ECH and DCH splitting a pair at the left edge) and the head blanked whenever a
//! row's `wrap` is cleared (`WrapEnds`, [`HeadFill`]). Each is evaluated before the change, on the cells as they were.

use std::ops::{Range, RangeInclusive};

use super::{Fill, Grid, RowFlags};
use crate::storage::cell::{Cell, Wide};
use crate::storage::style::StyleId;

/// An operation of the flag table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    /// The cell writes of a print.
    PrintCells,
    /// The wrap of a print: `wrap` on the edge row, the continuation on the row the index lands on.
    PrintWrap,
    /// Row marks a scalar implies (legacy width, Kitty placeholder).
    PrintMark,
    /// The erase of the last cell before a wide scalar's spacer head takes it: the plain grid erase.
    PrintBlank,
    /// ICH.
    Ich,
    /// DECIC, one row of it.
    Decic,
    /// DCH.
    Dch,
    /// DECDC, one row of it.
    Decdc,
    /// ECH.
    Ech,
    /// EL to the right (and ED's cursor row below).
    ElRight,
    /// EL to the left (and ED's cursor row above).
    ElLeft,
    /// EL of the whole row.
    ElAll,
    /// ED whole rows, unprotected.
    EdRows,
    /// DECSED or ISO-protected ED whole rows.
    EdRowsProtected,
    /// IL.
    Il,
    /// DL.
    Dl,
    /// SU and SD inside margins that do not rotate rows into history.
    ScrollInMargins,
    /// An index at the bottom margin: rows move with their flags.
    IndexAtBottom,
    /// The wipe after a resize: every row flag is kept.
    ResizeWipe,
    /// The grid's own `delete_cells`: shifts cells left and touches no flag.
    RawDelete,
}

/// What an operation does to one chain flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flag {
    /// Left as it was.
    Keep,
    /// Set.
    Set,
    /// Cleared.
    Clear,
    /// Cleared by the grid call itself when the range reaches that edge of the row (the plain erase's rule).
    Edge,
}

/// The stale-head rule an operation applies before its change.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stale {
    /// None.
    None,
    /// A write over a wide pair at column 0 or 1.
    PrintEdge,
    /// A cell boundary at column 0 or 1 of a row that continues the one above.
    CellSplit,
}

/// The cell `WrapEnds` leaves where a head stood when the row's `wrap` is cleared.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HeadFill {
    /// The pen's background style, whatever the head's protection.
    Pen,
    /// The pen's style when the operation reaches the last column, the default style otherwise.
    PenToEdge,
    /// The default style.
    Default,
}

/// One row of the table. `next_continuation` is the `wrap_continuation` of the row below when the row had `wrap`
/// (for [`Op::PrintWrap`], of the row the index landed on). `restores`: the grid call is wrapped in a save of every
/// host flag, which is put back afterwards except for what the entry clears.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FlagEffect {
    /// The row's `wrap`.
    pub wrap: Flag,
    /// The row's `wrap_continuation`.
    pub continuation: Flag,
    /// The next row's `wrap_continuation`.
    pub next_continuation: Flag,
    /// The stale-head rule applied first.
    pub stale: Stale,
    /// The blank a head becomes when `wrap` is cleared.
    pub head: HeadFill,
    /// Whether the flags are saved and restored around the grid call.
    pub restores: bool,
}

const fn fx(
    wrap: Flag,
    continuation: Flag,
    next_continuation: Flag,
    stale: Stale,
    head: HeadFill,
    restores: bool,
) -> FlagEffect {
    FlagEffect {
        wrap,
        continuation,
        next_continuation,
        stale,
        head,
        restores,
    }
}

impl Op {
    /// The operation's row of the table.
    pub const fn effect(self) -> FlagEffect {
        use Flag::{Clear, Edge, Keep, Set};
        use HeadFill::{Default as Dflt, Pen, PenToEdge};
        use Stale::{CellSplit, None as No, PrintEdge};
        match self {
            Op::PrintCells => fx(Keep, Keep, Keep, PrintEdge, Dflt, false),
            Op::PrintWrap => fx(Set, Keep, Set, No, Dflt, false),
            Op::PrintMark | Op::IndexAtBottom | Op::RawDelete => {
                fx(Keep, Keep, Keep, No, Dflt, false)
            }
            Op::PrintBlank => fx(Edge, Edge, Keep, No, Dflt, false),
            Op::Ich | Op::Decic | Op::ElLeft | Op::EdRowsProtected | Op::ResizeWipe => {
                fx(Keep, Keep, Keep, No, Dflt, true)
            }
            Op::Dch => fx(Clear, Keep, Clear, CellSplit, PenToEdge, true),
            Op::Decdc => fx(Clear, Keep, Clear, No, Dflt, true),
            Op::Ech => fx(Clear, Keep, Clear, CellSplit, Pen, true),
            Op::ElRight | Op::ElAll => fx(Clear, Keep, Clear, No, Pen, true),
            Op::EdRows | Op::Il | Op::Dl | Op::ScrollInMargins => {
                fx(Clear, Clear, Keep, No, Dflt, false)
            }
        }
    }
}

/// Every host flag put back after a grid call, except what the entry clears.
const RESTORE_ALL: FlagEffect = Op::ElLeft.effect();

impl super::row::RowMut<'_> {
    /// `WrapEnds` for a plain wrap clear: the head that ends the row becomes a default blank.
    pub(super) fn blank_head(&mut self) {
        let last = self.cols().saturating_sub(1);
        if self.cell(last).wide() == Wide::SpacerHead {
            self.set(last, Cell::EMPTY);
        }
    }
}

impl Grid {
    /// Runs `body` on `row` and puts the row's flags back as the entry says: every flag as before, `wrap` cleared
    /// when the entry clears it (the row below then loses its continuation if the row had `wrap`).
    // Inlined: `effect` is a constant where the operation is, so the tests on it fold into the caller.
    #[inline(always)]
    fn kept<R>(&mut self, effect: FlagEffect, row: u16, body: impl FnOnce(&mut Grid) -> R) -> R {
        let before = self.row_flags(row);
        let out = body(self);
        let wrap = before.wrap() && effect.wrap != Flag::Clear;
        self.set_row_flags(row, before.with_wrap(wrap));
        if effect.next_continuation == Flag::Clear && before.wrap() {
            let next = row.saturating_add(1);
            if next < self.rows() {
                let flags = self.row_flags(next);
                self.set_row_flags(next, flags.with_wrap_continuation(false));
            }
        }
        out
    }

    /// `WrapEnds` with the pen's style: blanks the spacer head ending a soft-wrapped `row`, whatever its protection,
    /// because nothing is left to stand in for. The row keeps `wrap`; the caller clears it.
    pub(super) fn blank_wrap_end(&mut self, row: u16, style: StyleId) {
        let last = self.cols().saturating_sub(1);
        let head = self.row_flags(row).wrap()
            && self
                .row_cells(row)
                .get(usize::from(last))
                .is_some_and(|c| c.wide() == Wide::SpacerHead);
        if head {
            let blank = Fill::background(style);
            self.kept(RESTORE_ALL, row, |g| {
                g.erase_cells(row, last..last.saturating_add(1), blank);
            });
        }
    }

    /// `PrintEdge`: before a write of kind `new` at `col` of `row`, a spacer head ending the row above is stale when
    /// the write breaks a wide pair at columns 0 or 1; it becomes a default blank and the row above keeps its `wrap`,
    /// as in libghostty. Writing the same kind over a cell leaves its pair alone.
    // Called for every run start: the gate is two compares and one hint read, and the cold body stays out of line.
    #[inline]
    pub fn release_print_edge(&mut self, row: u16, col: u16, new: Wide) {
        if self.head_may_be_above(row, col) {
            self.release_print_edge_cold(row, col, new);
        }
    }

    /// Whether a write at `col` of `row` may land on cells whose pair has a spacer head above it: a row below the
    /// first, column 0 or 1, and the row above has held a head (a superset hint).
    // One flag read on every run start: inlined so the common no-head case costs no call.
    #[inline]
    pub fn head_may_be_above(&self, row: u16, col: u16) -> bool {
        row != 0 && col <= 1 && self.raw_row_flags(row.saturating_sub(1)).has_spacer_head()
    }

    // Out of line: the edge case is rare, so keeping its body out of the caller keeps the per-cell path small.
    #[inline(never)]
    fn release_print_edge_cold(&mut self, row: u16, col: u16, new: Wide) {
        let cols = self.cols();
        if row == 0 || col > 1 || cols < 2 {
            return;
        }
        let breaks = match self.cell(row, col).wide() {
            Wide::Wide => new != Wide::Wide && col.saturating_add(1) < cols,
            Wide::SpacerTail => new != Wide::SpacerTail,
            _ => false,
        };
        let above = row.saturating_sub(1);
        let last = cols.saturating_sub(1);
        if breaks && self.cell(above, last).wide() == Wide::SpacerHead {
            self.release_head(above);
        }
    }

    /// The action `PrintEdge` and `CellSplit` share: the head ending `above` becomes a default blank, every flag kept.
    fn release_head(&mut self, above: u16) {
        let last = self.cols().saturating_sub(1);
        self.kept(RESTORE_ALL, above, |g| {
            g.erase_cells(above, last..last.saturating_add(1), Fill::BLANK);
        });
    }

    /// `CellSplit`: before ECH or DCH splits a cell boundary at column `x` (0 or 1) of a row that continues the one
    /// above and starts with a wide cell, the head ending the row above no longer stands in for anything and becomes
    /// a default blank; the row above keeps its `wrap`. Fires even when the erase covers the whole pair.
    pub fn release_cell_split(&mut self, row: u16, x: u16) {
        let last = self.cols().saturating_sub(1);
        if row == 0 || x > 1 || !self.row_flags(row).wrap_continuation() {
            return;
        }
        let above = row.saturating_sub(1);
        if self.cell(row, 0).wide() == Wide::Wide
            && self.cell(above, last).wide() == Wide::SpacerHead
        {
            self.release_head(above);
        }
    }

    /// An erase of `cols` of `row` with the flag effect of `op`: the stale-head rule first, the head ending a
    /// soft-wrapped row blanked when the entry clears `wrap` with the pen, then the erase with every flag restored
    /// as the entry says. `Op::PrintBlank` is the plain erase.
    // Inlined: callers name a constant `op`, so the table lookup and the branches on it fold away at each site.
    #[inline(always)]
    pub fn erase_cells_op(&mut self, op: Op, row: u16, cols: Range<u16>, fill: Fill) {
        let e = op.effect();
        if e.stale == Stale::CellSplit {
            self.release_cell_split(row, cols.start);
            self.release_cell_split(row, cols.end);
        }
        if e.wrap == Flag::Clear && e.head == HeadFill::Pen {
            self.blank_wrap_end(row, fill.style);
        }
        if e.restores {
            self.kept(e, row, |g| g.erase_cells(row, cols, fill));
        } else {
            self.erase_cells(row, cols, fill);
        }
    }

    /// ICH, DECIC (`Op::Ich`, `Op::Decic`), DCH and DECDC (`Op::Dch`, `Op::Decdc`) of `n` cells at `col` up to the
    /// margin `right`, with the flag effect of `op`.
    // Inlined: as `erase_cells_op`.
    #[inline(always)]
    pub fn shift_cells_op(&mut self, op: Op, row: u16, col: u16, n: u16, right: u16, fill: Fill) {
        let e = op.effect();
        if e.stale == Stale::CellSplit {
            self.release_cell_split(row, col);
            self.release_cell_split(row, col.saturating_add(n));
        }
        let to_edge = right.saturating_add(1) == self.cols();
        if e.wrap == Flag::Clear
            && (e.head == HeadFill::Pen || (e.head == HeadFill::PenToEdge && to_edge))
        {
            self.blank_wrap_end(row, fill.style);
        }
        let insert = matches!(op, Op::Ich | Op::Decic);
        self.kept(e, row, |g| {
            if insert {
                g.insert_cells(row, col, n, right, fill);
            } else {
                g.delete_cells(row, col, n, right, fill);
            }
        });
    }

    /// ED over whole rows: `Op::EdRowsProtected` puts every row's flags back after the erase, `Op::EdRows` lets
    /// the reset of the rows stand.
    pub fn erase_rows_op(&mut self, op: Op, rows: Range<u16>, fill: Fill) {
        if !op.effect().restores {
            self.erase_rows(rows, fill);
            return;
        }
        let saved: Vec<RowFlags> = rows.clone().map(|y| self.row_flags(y)).collect();
        self.erase_rows(rows.clone(), fill);
        for (y, flags) in rows.zip(saved) {
            self.set_row_flags(y, flags);
        }
    }

    /// Ends the soft wraps of `rows` as `op` says (IL, DL, SU and SD inside margins clear `wrap` and the
    /// continuation of every row they moved; an index that rotates rows clears nothing).
    // Inlined into its one caller: IL, DL and the margin scrolls run it over every row they move.
    #[inline(always)]
    pub fn end_chains(&mut self, op: Op, rows: RangeInclusive<u16>) {
        let e = op.effect();
        if e.wrap != Flag::Clear && e.continuation != Flag::Clear {
            return;
        }
        for y in rows {
            let flags = self.row_flags(y);
            let wrap = flags.wrap() && e.wrap != Flag::Clear;
            let continuation = flags.wrap_continuation() && e.continuation != Flag::Clear;
            self.set_row_flags(
                y,
                flags.with_wrap(wrap).with_wrap_continuation(continuation),
            );
        }
    }

    /// `PrintWrap`, the edge row: sets `wrap`.
    pub fn wrap_edge(&mut self, row: u16) {
        let flags = self.row_flags(row).with_wrap(true);
        self.set_row_flags(row, flags);
    }

    /// `PrintWrap`, the row the index landed on: sets `wrap_continuation`.
    pub fn continue_row(&mut self, row: u16) {
        let flags = self.row_flags(row).with_wrap_continuation(true);
        self.set_row_flags(row, flags);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (wrap, continuation, next continuation, stale, head, restores) of every operation, as the engine
    /// kept them by hand in `keep_flags`, `end_soft_wraps`, `erase_whole_rows`, `wrap_line` and `apply_wipe`.
    #[test]
    fn the_table_holds_what_each_operation_does_to_the_chain_flags() {
        use Flag::{Clear, Edge, Keep, Set};
        use HeadFill::{Default as Dflt, Pen, PenToEdge};
        use Stale::{CellSplit, None as No, PrintEdge};
        let rows: [(Op, FlagEffect); 20] = [
            (Op::PrintCells, fx(Keep, Keep, Keep, PrintEdge, Dflt, false)),
            (Op::PrintWrap, fx(Set, Keep, Set, No, Dflt, false)),
            (Op::PrintMark, fx(Keep, Keep, Keep, No, Dflt, false)),
            (Op::PrintBlank, fx(Edge, Edge, Keep, No, Dflt, false)),
            (Op::Ich, fx(Keep, Keep, Keep, No, Dflt, true)),
            (Op::Decic, fx(Keep, Keep, Keep, No, Dflt, true)),
            (Op::Dch, fx(Clear, Keep, Clear, CellSplit, PenToEdge, true)),
            (Op::Decdc, fx(Clear, Keep, Clear, No, Dflt, true)),
            (Op::Ech, fx(Clear, Keep, Clear, CellSplit, Pen, true)),
            (Op::ElRight, fx(Clear, Keep, Clear, No, Pen, true)),
            (Op::ElLeft, fx(Keep, Keep, Keep, No, Dflt, true)),
            (Op::ElAll, fx(Clear, Keep, Clear, No, Pen, true)),
            (Op::EdRows, fx(Clear, Clear, Keep, No, Dflt, false)),
            (Op::EdRowsProtected, fx(Keep, Keep, Keep, No, Dflt, true)),
            (Op::Il, fx(Clear, Clear, Keep, No, Dflt, false)),
            (Op::Dl, fx(Clear, Clear, Keep, No, Dflt, false)),
            (Op::ScrollInMargins, fx(Clear, Clear, Keep, No, Dflt, false)),
            (Op::IndexAtBottom, fx(Keep, Keep, Keep, No, Dflt, false)),
            (Op::ResizeWipe, fx(Keep, Keep, Keep, No, Dflt, true)),
            (Op::RawDelete, fx(Keep, Keep, Keep, No, Dflt, false)),
        ];
        for (op, want) in rows {
            assert_eq!(op.effect(), want, "{op:?}");
        }
    }

    use crate::storage::budget::TableBudgets;
    use crate::storage::cell::{Cell, Wide};
    use crate::storage::grid::{CellAttrs, RowFlags, Size};
    use crate::storage::style::{Color, Style, StyleId};
    use crate::storage::tables::Tables;
    use crate::storage::Grid;

    const D: StyleId = StyleId::DEFAULT;

    fn grid(rows: u16, cols: u16) -> Grid {
        Grid::new(Size { rows, cols }).expect("size")
    }

    fn pen_style(t: &mut Tables) -> StyleId {
        t.intern_style(Style {
            bg: Color::Palette(4),
            ..Style::default()
        })
    }

    #[test]
    fn a_wrap_end_blanks_a_protected_head_with_the_pen_style_and_keeps_wrap() {
        let mut t = Tables::new(TableBudgets::default(), 1);
        let s = pen_style(&mut t);
        let mut g = grid(2, 4);
        let protected = CellAttrs {
            protected: true,
            ..CellAttrs::NONE
        };
        g.set_spacer_head_with(0, D, protected);
        assert_eq!(g.cell(0, 3).wide(), Wide::SpacerHead);
        g.blank_wrap_end(0, s);
        let blank = g.cell(0, 3);
        assert_eq!(
            (blank.wide(), blank.style(), blank.protected()),
            (Wide::Narrow, s, false)
        );
        assert!(
            g.row_flags(0).wrap(),
            "the caller clears wrap after the blank"
        );
        assert_eq!(g.validate(&t), Ok(()));
    }

    #[test]
    fn a_wrap_end_leaves_a_row_without_a_head_or_without_wrap_alone() {
        let mut g = grid(2, 4);
        g.blank_wrap_end(0, D);
        assert_eq!(g.cell(0, 3), Cell::EMPTY);
        g.set_spacer_head(0);
        g.set_row_flags(0, RowFlags::EMPTY);
        assert_eq!(
            g.cell(0, 3),
            Cell::EMPTY,
            "clearing wrap through set_row_flags blanks the head"
        );
        g.blank_wrap_end(0, D);
        assert_eq!(g.cell(0, 3), Cell::EMPTY);
    }

    /// Row 0 wraps with a head; row 1 starts with a wide pair.
    fn head_over_a_pair() -> Grid {
        let mut g = grid(3, 4);
        g.set_spacer_head(0);
        let _ = g.put(1, 0, '世', 2, D, CellAttrs::NONE);
        g
    }

    #[test]
    fn a_narrow_write_over_a_wide_cell_at_the_edge_blanks_the_head_above_and_keeps_wrap() {
        let mut g = head_over_a_pair();
        g.release_print_edge(1, 0, Wide::Narrow);
        assert_eq!(g.cell(0, 3), Cell::EMPTY);
        assert!(g.row_flags(0).wrap(), "the row above keeps its wrap");
    }

    #[test]
    fn the_same_kind_over_the_pair_leaves_the_head() {
        let mut g = head_over_a_pair();
        g.release_print_edge(1, 0, Wide::Wide);
        assert_eq!(g.cell(0, 3).wide(), Wide::SpacerHead);
        g.release_print_edge(1, 1, Wide::SpacerTail);
        assert_eq!(g.cell(0, 3).wide(), Wide::SpacerHead);
    }

    #[test]
    fn a_write_over_the_tail_at_column_one_releases_it_unless_it_is_a_tail() {
        let mut g = head_over_a_pair();
        g.release_print_edge(1, 1, Wide::Narrow);
        assert_eq!(g.cell(0, 3), Cell::EMPTY);
    }

    #[test]
    fn the_release_needs_a_row_above_a_column_at_the_edge_and_a_head_there() {
        let mut g = head_over_a_pair();
        g.release_print_edge(0, 0, Wide::Narrow);
        g.release_print_edge(1, 2, Wide::Narrow);
        assert_eq!(
            g.cell(0, 3).wide(),
            Wide::SpacerHead,
            "row 0 and column 2 never release"
        );
        let mut plain = grid(3, 4);
        let _ = plain.put(1, 0, '世', 2, D, CellAttrs::NONE);
        plain.release_print_edge(1, 0, Wide::Narrow);
        assert_eq!(
            plain.cell(1, 0).wide(),
            Wide::Wide,
            "the release never touches the row it is called for"
        );
        let mut one = grid(2, 1);
        one.release_print_edge(1, 0, Wide::Narrow);
        assert_eq!(
            one.cell(0, 0),
            Cell::EMPTY,
            "a one-column row has no head to release and no panic"
        );
    }

    #[test]
    fn a_pair_that_fills_a_two_column_row_is_still_a_pair() {
        let mut g = grid(2, 2);
        g.set_spacer_head(0);
        let _ = g.put(1, 0, '世', 2, D, CellAttrs::NONE);
        g.release_print_edge(1, 0, Wide::Narrow);
        assert_eq!(g.cell(0, 1), Cell::EMPTY);
    }

    /// Row 1 continues row 0, which ends in a head; row 1 starts with a wide pair.
    fn split_setup() -> Grid {
        let mut g = head_over_a_pair();
        g.set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
        g
    }

    #[test]
    fn a_boundary_at_column_zero_or_one_of_a_continued_row_blanks_the_head_above() {
        for x in [0, 1] {
            let mut g = split_setup();
            g.release_cell_split(1, x);
            assert_eq!(g.cell(0, 3), Cell::EMPTY, "x {x}");
            assert!(g.row_flags(0).wrap());
        }
    }

    #[test]
    fn a_boundary_further_right_or_on_an_unmarked_row_leaves_the_head() {
        let mut g = split_setup();
        g.release_cell_split(1, 2);
        assert_eq!(g.cell(0, 3).wide(), Wide::SpacerHead);
        let mut plain = head_over_a_pair();
        plain.release_cell_split(1, 0);
        assert_eq!(
            plain.cell(0, 3).wide(),
            Wide::SpacerHead,
            "no continuation flag"
        );
        let mut first = split_setup();
        first.release_cell_split(0, 0);
        assert_eq!(
            first.cell(0, 3).wide(),
            Wide::SpacerHead,
            "the first row has nothing above"
        );
    }

    #[test]
    fn the_split_needs_a_wide_cell_in_column_zero() {
        let mut g = grid(2, 4);
        g.set_spacer_head(0);
        let _ = g.put(1, 0, 'a', 1, D, CellAttrs::NONE);
        g.set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
        g.release_cell_split(1, 0);
        assert_eq!(g.cell(0, 3).wide(), Wide::SpacerHead);
    }

    /// Two rows that wrap into a third; the first ends in a head.
    fn chain() -> Grid {
        let mut g = grid(3, 6);
        let _ = g.put_ascii(0, 0, b"abcde", D, CellAttrs::NONE);
        g.set_spacer_head(0);
        g.set_row_flags(
            1,
            RowFlags::EMPTY.with_wrap_continuation(true).with_wrap(true),
        );
        g.set_row_flags(2, RowFlags::EMPTY.with_wrap_continuation(true));
        g
    }

    #[test]
    fn el_right_ends_the_wrap_and_the_continuation_below_and_paints_the_row_with_the_pen() {
        let mut t = Tables::new(TableBudgets::default(), 1);
        let s = pen_style(&mut t);
        let mut g = chain();
        g.erase_cells_op(Op::ElRight, 0, 2..6, Fill::background(s));
        assert!(!g.row_flags(0).wrap());
        assert!(
            !g.row_flags(1).wrap_continuation(),
            "the row below stops continuing"
        );
        assert!(g.row_flags(1).wrap(), "and keeps its own wrap");
        let end = g.cell(0, 5);
        assert_eq!((end.wide(), end.style()), (Wide::Narrow, s));
    }

    #[test]
    fn el_left_keeps_every_chain_flag() {
        let mut g = chain();
        g.erase_cells_op(Op::ElLeft, 1, 0..3, Fill::BLANK);
        let f = g.row_flags(1);
        assert!(f.wrap() && f.wrap_continuation());
    }

    #[test]
    fn ech_over_a_pair_at_the_edge_blanks_the_head_above_and_restores_the_continuation() {
        let mut g = grid(3, 4);
        g.set_spacer_head(0);
        let _ = g.put(1, 0, '世', 2, D, CellAttrs::NONE);
        g.set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
        g.erase_cells_op(Op::Ech, 1, 0..2, Fill::BLANK);
        assert_eq!(g.cell(0, 3), Cell::EMPTY);
        assert!(g.row_flags(0).wrap(), "the row above keeps its wrap");
        assert!(
            g.row_flags(1).wrap_continuation(),
            "the row's own continuation is restored"
        );
    }

    #[test]
    fn a_plain_erase_clears_wrap_at_the_right_edge_and_the_continuation_at_column_zero() {
        let mut g = chain();
        g.erase_cells_op(Op::PrintBlank, 1, 0..6, Fill::BLANK);
        let f = g.row_flags(1);
        assert!(!f.wrap() && !f.wrap_continuation());
        let mut mid = chain();
        mid.erase_cells_op(Op::PrintBlank, 1, 2..4, Fill::BLANK);
        let f = mid.row_flags(1);
        assert!(
            f.wrap() && f.wrap_continuation(),
            "a range that touches neither edge keeps both"
        );
    }

    #[test]
    fn ich_keeps_wrap_and_dch_ends_it_with_the_continuation_below() {
        let mut g = chain();
        g.shift_cells_op(Op::Ich, 1, 0, 1, 5, Fill::BLANK);
        assert!(g.row_flags(1).wrap());
        g.shift_cells_op(Op::Dch, 1, 0, 1, 5, Fill::BLANK);
        assert!(!g.row_flags(1).wrap() && !g.row_flags(2).wrap_continuation());
        assert!(
            g.row_flags(1).wrap_continuation(),
            "its own continuation stays"
        );
    }

    #[test]
    fn dch_inside_a_margin_blanks_the_head_with_the_default_style() {
        let mut t = Tables::new(TableBudgets::default(), 1);
        let s = pen_style(&mut t);
        let mut margin = chain();
        margin.shift_cells_op(Op::Dch, 0, 0, 1, 3, Fill::background(s));
        assert_eq!(margin.cell(0, 5), Cell::EMPTY);
        assert!(!margin.row_flags(0).wrap());
        assert_eq!(
            margin.cell(0, 3).style(),
            s,
            "the freed end of the band takes the pen"
        );
    }

    #[test]
    fn decdc_ends_the_wrap_and_the_continuation_below_without_splitting_cells() {
        let mut g = chain();
        g.shift_cells_op(Op::Decdc, 1, 2, 1, 5, Fill::BLANK);
        assert!(!g.row_flags(1).wrap() && g.row_flags(1).wrap_continuation());
        assert!(!g.row_flags(2).wrap_continuation());
    }

    #[test]
    fn protected_row_erase_keeps_every_flag_and_the_other_resets_them() {
        let mut g = chain();
        g.erase_rows_op(Op::EdRowsProtected, 1..3, Fill::BLANK);
        assert!(g.row_flags(1).wrap() && g.row_flags(2).wrap_continuation());
        g.erase_rows_op(Op::EdRows, 1..3, Fill::BLANK);
        assert!(!g.row_flags(1).wrap() && !g.row_flags(2).wrap_continuation());
    }

    #[test]
    fn chains_end_for_il_dl_and_margin_scrolls_but_not_for_an_index_that_rotates_rows() {
        let mut g = chain();
        g.end_chains(Op::IndexAtBottom, 0..=2);
        assert!(g.row_flags(1).wrap());
        g.end_chains(Op::ScrollInMargins, 1..=2);
        let (a, b) = (g.row_flags(1), g.row_flags(2));
        assert!(!a.wrap() && !a.wrap_continuation() && !b.wrap_continuation());
        assert!(
            g.row_flags(0).wrap(),
            "rows above the range keep their chain"
        );
    }

    #[test]
    fn a_print_wrap_sets_wrap_on_the_edge_row_and_the_continuation_on_the_landing_row() {
        let mut g = grid(3, 4);
        g.wrap_edge(0);
        g.continue_row(1);
        assert!(g.row_flags(0).wrap() && g.row_flags(1).wrap_continuation());
        assert!(!g.row_flags(0).wrap_continuation());
    }
}
