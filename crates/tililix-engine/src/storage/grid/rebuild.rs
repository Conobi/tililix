//! Whole-grid operations: blank everything, and install rebuilt rows.

use super::{spare_capacity, Grid, Order, Row, RowFlags, Size};
use crate::storage::cell::{Cell, Wide};
#[cfg(test)]
use crate::storage::cell::{CellFlags, Content};
use crate::storage::style::StyleId;

impl Grid {
    /// Every row blank in the default style with empty flags; stamps every row.
    pub(crate) fn blank_all(&mut self) {
        for r in 0..self.size.rows {
            if let Some(mut row) = self.row_mut(r) {
                row.reset_blank();
            }
        }
    }
}

/// Why `mint_row` or `rebuild` refused; the grid is unchanged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RebuildError {
    /// More rows than the size holds, or a row of the wrong width.
    BadRows,
    /// A buffer could not be reserved.
    Alloc,
}

impl Grid {
    /// A live row holding a copy of `cells` with the host flags of `flags`; the extent and the
    /// `STYLED`, `GRAPHEME`, `HAS_WIDE` and `HAS_SPACER_HEAD` hints are derived, `SIMPLE` and
    /// `PLAIN_TEXT` are clear (never claimed without a scan). The width is checked by `rebuild`.
    pub(crate) fn mint_row(
        &mut self,
        cells: &[Cell],
        flags: RowFlags,
    ) -> Result<Row, RebuildError> {
        let mut own: Vec<Cell> = Vec::new();
        own.try_reserve_exact(cells.len())
            .map_err(|_| RebuildError::Alloc)?;
        own.extend_from_slice(cells);
        let extent = cells
            .iter()
            .rposition(|c| *c != Cell::EMPTY)
            .map_or(0, |i| i.saturating_add(1));
        // Only the host's bits are taken from `flags`; every hint is derived here.
        let mut flags = RowFlags::EMPTY.with_settable_from(flags);
        if cells.iter().any(|c| c.style() != StyleId::DEFAULT) {
            flags = flags.with_styled(true);
        }
        if cells.iter().any(|c| c.cluster_index().is_some()) {
            flags = flags.with_grapheme(true);
        }
        if cells
            .iter()
            .any(|c| matches!(c.wide(), Wide::Wide | Wide::SpacerTail))
        {
            flags = flags.with_has_wide(true);
        }
        if cells.iter().any(|c| c.wide() == Wide::SpacerHead) {
            flags = flags.with_has_spacer_head(true);
        }
        Ok(Row {
            cells: own.into_boxed_slice(),
            flags,
            extent: u16::try_from(extent).unwrap_or(u16::MAX),
            text_style: StyleId::DEFAULT,
            uid: self.fresh_uid(),
            changed_at: self.clock.now(),
        })
    }

    /// Replaces the live rows by `rows` (top first, each exactly `size.cols` wide) padded with
    /// blank rows to `size.rows`; `order` becomes the identity, the spare pool is dropped and
    /// `live_epoch` moves. The only allocation after the checked reserve is the blank rows of a
    /// size `Size::checked` already accepted, the same one `Grid::new` makes. An error leaves
    /// the grid as it was.
    pub(crate) fn rebuild(&mut self, size: Size, rows: Vec<Row>) -> Result<(), RebuildError> {
        let cols = usize::from(size.cols);
        if rows.len() > usize::from(size.rows) || rows.iter().any(|r| r.cells.len() != cols) {
            return Err(RebuildError::BadRows);
        }
        let mut slots: Vec<Row> = Vec::new();
        slots
            .try_reserve_exact(usize::from(size.rows))
            .map_err(|_| RebuildError::Alloc)?;
        let moved = rows.len().saturating_mul(cols);
        slots.extend(rows);
        while slots.len() < usize::from(size.rows) {
            let uid = self.fresh_uid();
            slots.push(Row::blank(size.cols, uid, self.clock.now()));
        }
        self.slots = slots;
        self.order = Order::identity(size.rows);
        self.size = size;
        self.spare.clear();
        self.spare_cap = spare_capacity(size, 0);
        self.live_epoch = self.live_epoch.saturating_add(1);
        self.stats.cells_moved = self
            .stats
            .cells_moved
            .saturating_add(u64::try_from(moved).unwrap_or(u64::MAX));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::grid::RowFlags;

    #[test]
    fn rebuild_installs_rows_in_identity_order_and_pads_blank_rows() {
        let mut g = Grid::new(Size { rows: 3, cols: 4 }).unwrap();
        let epoch = g.live_epoch();
        let row = g
            .mint_row(&[Cell::EMPTY; 4], RowFlags::EMPTY.with_wrap(true))
            .unwrap();
        g.rebuild(Size { rows: 5, cols: 4 }, vec![row]).unwrap();
        assert_eq!((g.rows(), g.cols()), (5, 4));
        assert!(g.row_flags(0).wrap() && !g.row_flags(1).wrap());
        assert!((0..5).all(|r| g.slot_of_row(r) == Some(r)));
        assert!(g.live_epoch() > epoch);
    }

    #[test]
    fn rebuild_refuses_rows_of_the_wrong_width_and_changes_nothing() {
        let mut g = Grid::new(Size { rows: 2, cols: 4 }).unwrap();
        let bad = g.mint_row(&[Cell::EMPTY; 3], RowFlags::EMPTY).unwrap();
        assert_eq!(
            g.rebuild(Size { rows: 2, cols: 4 }, vec![bad]),
            Err(RebuildError::BadRows)
        );
        assert_eq!((g.rows(), g.cols()), (2, 4));
    }

    #[test]
    fn a_minted_row_derives_its_extent_and_hints() {
        let mut g = Grid::new(Size { rows: 1, cols: 4 }).unwrap();
        let mut t = crate::storage::tables::Tables::new(Default::default(), 1);
        let red = t.intern_style(crate::storage::style::Style {
            fg: crate::storage::style::Color::Palette(1),
            ..Default::default()
        });
        let cells = [
            Cell::EMPTY,
            Cell::new(Content::scalar('x'), red, CellFlags::NONE),
            Cell::EMPTY,
            Cell::EMPTY,
        ];
        let row = g.mint_row(&cells, RowFlags::EMPTY).unwrap();
        assert_eq!(row.extent(), 2);
        assert!(row.flags().styled() && !row.flags().simple());
    }

    #[test]
    fn a_minted_row_recomputes_the_may_contain_bits_and_never_trusts_the_certain_one() {
        // Key mutation: a hint is cleared (not set) on restore.
        let d = StyleId::DEFAULT;
        let mut g = Grid::new(Size { rows: 2, cols: 4 }).unwrap();
        let stale = RowFlags::EMPTY
            .with_plain_text(true)
            .with_simple(true)
            .with_has_wide(false)
            .with_wrap(true);
        let wide = [
            Cell::new(
                Content::scalar('世'),
                d,
                CellFlags::NONE.with_wide(Wide::Wide),
            ),
            Cell::new(
                Content::EMPTY,
                d,
                CellFlags::NONE.with_wide(Wide::SpacerTail),
            ),
            Cell::EMPTY,
            Cell::EMPTY,
        ];
        let row = g.mint_row(&wide, stale).unwrap();
        let f = row.flags();
        assert!(f.has_wide() && !f.plain_text() && !f.simple() && f.wrap());
        let head = [
            Cell::EMPTY,
            Cell::EMPTY,
            Cell::EMPTY,
            Cell::new(
                Content::EMPTY,
                d,
                CellFlags::NONE.with_wide(Wide::SpacerHead),
            ),
        ];
        assert!(g
            .mint_row(&head, RowFlags::EMPTY)
            .unwrap()
            .flags()
            .has_spacer_head());
        assert!(!g
            .mint_row(&[Cell::EMPTY; 4], RowFlags::EMPTY)
            .unwrap()
            .flags()
            .has_wide());
    }
}
