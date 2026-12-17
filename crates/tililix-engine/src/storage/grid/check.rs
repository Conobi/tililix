//! The invariants of spec 2.1 that concern one grid, as a function.

use super::row::Row;
use super::Grid;
use crate::storage::cell::{Cell, Semantic, Wide};
use crate::storage::style::StyleId;
use crate::storage::tables::Tables;

/// What `Grid::validate` found wrong first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum GridFault {
    /// A cell names a dead style or cluster.
    BadCell {
        /// Screen row.
        row: u16,
        /// Column.
        col: u16,
    },
    /// A wide cell without its spacer tail.
    OrphanWide {
        /// Screen row.
        row: u16,
        /// Column.
        col: u16,
    },
    /// A spacer tail without its wide cell.
    OrphanTail {
        /// Screen row.
        row: u16,
        /// Column.
        col: u16,
    },
    /// A spacer head that is not the last cell of a wrapped row.
    MisplacedSpacerHead {
        /// Screen row.
        row: u16,
        /// Column.
        col: u16,
    },
    /// A non-empty cell at or after the row's extent.
    BeyondExtent {
        /// Screen row.
        row: u16,
        /// Column.
        col: u16,
    },
    /// A styled or cluster cell in a row whose hint bit is clear.
    HintMissing {
        /// Screen row.
        row: u16,
    },
    /// A `SIMPLE` row that is not simple.
    SimpleBroken {
        /// Screen row.
        row: u16,
    },
    /// The slot table is not a permutation with its inverse.
    OrderBroken,
    /// Two rows share a `RowUid`.
    DuplicateUid,
}

impl Grid {
    /// Checks the cell, row and slot-table invariants against `tables`; the first fault wins.
    pub fn validate(&self, tables: &Tables) -> Result<(), GridFault> {
        if !self.order.is_consistent() || self.slots.len() != usize::from(self.size.rows) {
            return Err(GridFault::OrderBroken);
        }
        let mut uids = Vec::with_capacity(self.slots.len());
        for r in 0..self.size.rows {
            let Some(row) = self.row_at(r) else {
                return Err(GridFault::OrderBroken);
            };
            uids.push(row.uid().get());
            check_row(r, row, tables)?;
        }
        uids.sort_unstable();
        if uids.windows(2).any(|pair| matches!(pair, [a, b] if a == b)) {
            return Err(GridFault::DuplicateUid);
        }
        Ok(())
    }
}

fn check_row(r: u16, row: &Row, tables: &Tables) -> Result<(), GridFault> {
    let cells = row.cells();
    let flags = row.flags();
    let extent = usize::from(row.extent());
    let last = cells.len().saturating_sub(1);
    let (mut styled, mut clustered) = (false, false);
    let (mut wide_seen, mut head_seen) = (false, false);
    for (i, cell) in cells.iter().enumerate() {
        let col = u16::try_from(i).unwrap_or(u16::MAX);
        if !tables.cell_is_valid(cell) {
            return Err(GridFault::BadCell { row: r, col });
        }
        if i >= extent && *cell != Cell::EMPTY {
            return Err(GridFault::BeyondExtent { row: r, col });
        }
        styled |= cell.style() != StyleId::DEFAULT;
        clustered |= cell.cluster_index().is_some();
        wide_seen |= matches!(cell.wide(), Wide::Wide | Wide::SpacerTail);
        head_seen |= cell.wide() == Wide::SpacerHead;
        let next = cells.get(i.saturating_add(1)).map(Cell::wide);
        let prev = i.checked_sub(1).and_then(|p| cells.get(p)).map(Cell::wide);
        match cell.wide() {
            Wide::Wide if next != Some(Wide::SpacerTail) => {
                return Err(GridFault::OrphanWide { row: r, col })
            }
            Wide::SpacerTail if prev != Some(Wide::Wide) => {
                return Err(GridFault::OrphanTail { row: r, col })
            }
            Wide::SpacerHead if i != last || !flags.wrap() => {
                return Err(GridFault::MisplacedSpacerHead { row: r, col })
            }
            _ => {}
        }
    }
    if (styled && !flags.styled())
        || (clustered && !flags.grapheme())
        || (wide_seen && !flags.has_wide())
        || (head_seen && !flags.has_spacer_head())
    {
        return Err(GridFault::HintMissing { row: r });
    }
    if flags.plain_text() {
        let text_style = row.text_style();
        for cell in cells.iter().take(extent) {
            // A blank cell is plain only in a default-style row (a styled run would end at it).
            let ok = if *cell == Cell::EMPTY {
                text_style == StyleId::DEFAULT
            } else {
                cell.cluster_index().is_none()
                    && cell.style() == text_style
                    && !cell.protected()
                    && cell.semantic() == Semantic::None
            };
            if !ok {
                return Err(GridFault::SimpleBroken { row: r });
            }
        }
    }
    if flags.simple() {
        if !flags.plain_text() {
            return Err(GridFault::SimpleBroken { row: r });
        }
        for cell in cells.iter().take(extent) {
            let plain = cell.wide() == Wide::Narrow
                && !cell.protected()
                && cell.semantic() == Semantic::None;
            let ascii = cell.scalar().is_some_and(|c| (' '..'\u{7f}').contains(&c));
            let blank_ok = *cell == Cell::EMPTY && row.text_style() == StyleId::DEFAULT;
            if !((ascii && plain && cell.style() == row.text_style()) || blank_ok) {
                return Err(GridFault::SimpleBroken { row: r });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::budget::TableBudgets;
    use crate::storage::cell::{CellFlags, Content};
    use crate::storage::grid::Size;

    fn grid() -> Grid {
        Grid::new(Size { rows: 2, cols: 4 }).unwrap()
    }

    fn tables() -> Tables {
        Tables::new(TableBudgets::default(), 1)
    }

    fn scalar(ch: char, style: StyleId, wide: Wide) -> Cell {
        Cell::new(Content::scalar(ch), style, CellFlags::NONE.with_wide(wide))
    }

    #[test]
    fn every_fault_is_found() {
        let t = tables();
        let mut g = grid();
        g.slots[0].cells[1] = scalar('日', StyleId::DEFAULT, Wide::Wide);
        g.slots[0].extent = 2;
        assert_eq!(
            g.validate(&t),
            Err(GridFault::OrphanWide { row: 0, col: 1 })
        );

        let mut g = grid();
        g.slots[0].cells[2] = scalar('x', StyleId::DEFAULT, Wide::SpacerTail);
        g.slots[0].extent = 3;
        assert_eq!(
            g.validate(&t),
            Err(GridFault::OrphanTail { row: 0, col: 2 })
        );

        let mut g = grid();
        g.slots[0].cells[1] = Cell::new(
            Content::EMPTY,
            StyleId::DEFAULT,
            CellFlags::NONE.with_wide(Wide::SpacerHead),
        );
        g.slots[0].extent = 2;
        assert_eq!(
            g.validate(&t),
            Err(GridFault::MisplacedSpacerHead { row: 0, col: 1 })
        );

        let mut g = grid();
        g.slots[1].cells[3] = scalar('x', StyleId::DEFAULT, Wide::Narrow);
        assert_eq!(
            g.validate(&t),
            Err(GridFault::BeyondExtent { row: 1, col: 3 })
        );

        let mut g = grid();
        g.slots[0].cells[0] = scalar('x', StyleId::from_raw(5), Wide::Narrow);
        g.slots[0].extent = 1;
        assert_eq!(g.validate(&t), Err(GridFault::BadCell { row: 0, col: 0 }));

        let mut t2 = tables();
        let styled = t2.intern_style(crate::storage::style::Style {
            bg: crate::storage::style::Color::Palette(1),
            ..Default::default()
        });
        let mut g = grid();
        g.slots[0].cells[0] = scalar('x', styled, Wide::Narrow);
        g.slots[0].extent = 1;
        g.slots[0].flags = g.slots[0].flags.with_simple(false);
        assert_eq!(g.validate(&t2), Err(GridFault::HintMissing { row: 0 }));

        let mut g = grid();
        g.slots[0].cells[0] = scalar('é', StyleId::DEFAULT, Wide::Narrow);
        g.slots[0].extent = 1;
        assert_eq!(g.validate(&t), Err(GridFault::SimpleBroken { row: 0 }));

        let mut g = grid();
        g.order.rows[0] = 1;
        assert_eq!(g.validate(&t), Err(GridFault::OrderBroken));

        let mut g = grid();
        g.slots[1].uid = g.slots[0].uid;
        assert_eq!(g.validate(&t), Err(GridFault::DuplicateUid));
    }

    #[test]
    fn the_row_hints_are_checked() {
        let t = tables();
        let head = Cell::new(
            Content::EMPTY,
            StyleId::DEFAULT,
            CellFlags::NONE.with_wide(Wide::SpacerHead),
        );
        let mut g = grid();
        g.slots[0].cells[3] = head;
        g.slots[0].extent = 4;
        g.slots[0].flags = g.slots[0].flags.with_wrap(true).with_simple(false);
        assert_eq!(g.validate(&t), Err(GridFault::HintMissing { row: 0 }));
        g.slots[0].flags = g.slots[0].flags.with_has_spacer_head(true);
        assert_eq!(g.validate(&t), Ok(()));

        let mut g = grid();
        g.slots[0].cells[0] = scalar('日', StyleId::DEFAULT, Wide::Wide);
        g.slots[0].cells[1] = scalar('x', StyleId::DEFAULT, Wide::SpacerTail);
        g.slots[0].extent = 2;
        g.slots[0].flags = g.slots[0].flags.with_simple(false);
        assert_eq!(g.validate(&t), Err(GridFault::HintMissing { row: 0 }));
        g.slots[0].flags = g.slots[0].flags.with_has_wide(true);
        assert_eq!(g.validate(&t), Ok(()));
    }

    #[test]
    fn plain_text_rows_are_checked() {
        let mut t = tables();
        let red = t.intern_style(crate::storage::style::Style {
            fg: crate::storage::style::Color::Palette(1),
            ..Default::default()
        });
        let other = t.intern_style(crate::storage::style::Style {
            fg: crate::storage::style::Color::Palette(2),
            ..Default::default()
        });
        // A cluster under plain_text.
        let cluster = t
            .intern_cluster("e\u{301}")
            .and_then(Content::cluster)
            .unwrap();
        let mut g = grid();
        g.slots[0].cells[0] = Cell::new(cluster, StyleId::DEFAULT, CellFlags::NONE);
        g.slots[0].extent = 1;
        g.slots[0].flags = g.slots[0].flags.with_simple(false).with_grapheme(true);
        assert_eq!(g.validate(&t), Err(GridFault::SimpleBroken { row: 0 }));
        // A cell in another style than the row's.
        let mut g = grid();
        g.slots[0].cells[0] = scalar('x', red, Wide::Narrow);
        g.slots[0].cells[1] = scalar('y', other, Wide::Narrow);
        g.slots[0].extent = 2;
        g.slots[0].text_style = red;
        g.slots[0].flags = g.slots[0].flags.with_simple(false).with_styled(true);
        assert_eq!(g.validate(&t), Err(GridFault::SimpleBroken { row: 0 }));
        // A protected cell.
        let mut g = grid();
        g.slots[0].cells[0] = Cell::new(
            Content::scalar('x'),
            StyleId::DEFAULT,
            CellFlags::new(Wide::Narrow, Semantic::None, true),
        );
        g.slots[0].extent = 1;
        g.slots[0].flags = g.slots[0].flags.with_simple(false);
        assert_eq!(g.validate(&t), Err(GridFault::SimpleBroken { row: 0 }));
        // A blank in a styled row.
        let mut g = grid();
        g.slots[0].cells[1] = scalar('x', red, Wide::Narrow);
        g.slots[0].extent = 2;
        g.slots[0].text_style = red;
        g.slots[0].flags = g.slots[0].flags.with_simple(false).with_styled(true);
        assert_eq!(g.validate(&t), Err(GridFault::SimpleBroken { row: 0 }));
        // SIMPLE without PLAIN_TEXT.
        let mut g = grid();
        g.slots[0].flags = g.slots[0].flags.with_plain_text(false);
        assert_eq!(g.validate(&t), Err(GridFault::SimpleBroken { row: 0 }));
    }

    #[test]
    fn a_blank_default_cell_inside_a_default_style_simple_row_is_allowed() {
        let t = tables();
        let mut g = grid();
        g.slots[0].cells[2] = scalar('a', StyleId::DEFAULT, Wide::Narrow);
        g.slots[0].extent = 3;
        assert_eq!(g.validate(&t), Ok(()));
    }
}
