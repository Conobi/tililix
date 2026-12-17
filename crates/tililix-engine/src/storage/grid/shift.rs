//! Spare pool, full-width row shifts and band copies.

use super::flags::RowFlags;
use super::row::{Row, RowMut};
use super::types::Fill;
use super::{Grid, Region};
use crate::storage::cell::{Cell, CellFlags, Content, Wide};
use crate::storage::style::StyleId;

/// One full-width row shift: the screen rows, the distance, the direction and the gap's fill.
#[derive(Clone, Copy)]
pub(crate) struct Shift {
    pub(crate) top: u16,
    pub(crate) bottom: u16,
    pub(crate) n: u16,
    pub(crate) up: bool,
    pub(crate) fill: Fill,
    /// Insert and delete lines clear the chain flags of every row they move.
    pub(crate) reset_chains: bool,
}

impl RowMut<'_> {
    /// Blanks `left..=right` in `style`, leaving no pair across the band's edges; flags stay.
    fn blank_band(&mut self, left: u16, right: u16, style: StyleId) {
        self.repair_edges(left, right);
        let blank = Cell::new(Content::EMPTY, style, CellFlags::NONE);
        if let Some(span) = self.cells.get_mut(usize::from(left)..=usize::from(right)) {
            span.fill(blank);
        }
        if style != StyleId::DEFAULT {
            self.grow_extent(right.saturating_add(1));
            self.note_style(style);
        }
        self.demote();
    }

    /// After a band copy: no spacer head inside the row, no pair across an edge, the source's hints.
    fn finish_copy(&mut self, left: u16, right: u16, source: RowFlags) {
        let cols = self.cols();
        if right.saturating_add(1) >= cols && self.cell(right).wide() == Wide::SpacerHead {
            self.set(right, Cell::EMPTY);
        }
        self.repair_edges(left, right);
        self.update_flags(|f| {
            f.with_styled(f.styled() || source.styled())
                .with_grapheme(f.grapheme() || source.grapheme())
                .with_has_wide(f.has_wide() || source.has_wide())
                .with_has_spacer_head(f.has_spacer_head() || source.has_spacer_head())
        });
        self.grow_extent(cols);
        self.demote();
    }
}

impl Grid {
    /// A blank row with a fresh identity and the current stamp: from the pool, or allocated.
    pub(super) fn fresh_row(&mut self) -> Row {
        let uid = self.fresh_uid();
        let stamp = self.clock.now();
        match self.spare.pop() {
            Some(mut row) => {
                row.renew(uid, stamp);
                row
            }
            None => Row::blank(self.size.cols, uid, stamp),
        }
    }

    /// Takes a row that left the grid back into the pool (cleared), or frees it when the pool is
    /// full or the row has another width.
    pub(crate) fn recycle(&mut self, mut row: Row) {
        if row.cols() != self.size.cols || self.spare.len() >= self.spare_cap {
            return;
        }
        row.clear();
        self.spare.push(row);
    }

    /// Ends a chain on a row an insert or delete moved: no wrap, no continuation, no stray head.
    fn clear_chain_flags(&mut self, screen_row: u16) {
        let flags = self.row_flags(screen_row);
        if !flags.wrap() && !flags.wrap_continuation() {
            return;
        }
        let last = self.size.cols.saturating_sub(1);
        if let Some(mut row) = self.row_mut(screen_row) {
            if row.cell(last).wide() == Wide::SpacerHead {
                row.set(last, Cell::EMPTY);
            }
            row.update_flags(|f| f.with_wrap(false).with_wrap_continuation(false));
        }
    }

    /// Full-width shift of the rows `top..=bottom` by `n` (already clamped): the rows that leave are
    /// pushed to `leaving` with their slot, fresh blank rows take their slots, then the slot table
    /// rotates. No cell moves.
    pub(crate) fn scroll_rows(&mut self, shift: Shift, leaving: &mut Vec<(u16, Row)>) {
        let Shift {
            top,
            bottom,
            n,
            up,
            fill,
            reset_chains,
        } = shift;
        let first = if up {
            top
        } else {
            bottom.saturating_add(1).saturating_sub(n)
        };
        for r in first..first.saturating_add(n) {
            let Some(slot) = self.order.slot_of(r) else {
                continue;
            };
            let mut fresh = self.fresh_row();
            self.stats.rows_stamped = self.stats.rows_stamped.saturating_add(1);
            if fill.style != StyleId::DEFAULT {
                let stamp = self.clock.now();
                RowMut::new(&mut fresh, &mut self.live_epoch, stamp).reset_filled(fill.style);
                self.stats.cells_copied = self
                    .stats
                    .cells_copied
                    .saturating_add(u64::from(self.size.cols));
            }
            if let Some(entry) = self.slots.get_mut(usize::from(slot)) {
                leaving.push((slot, std::mem::replace(entry, fresh)));
            }
        }
        self.order.rotate(top, bottom, n, up);
        if reset_chains {
            for r in top..=bottom {
                self.clear_chain_flags(r);
            }
        }
    }

    /// Scroll with left/right margins: copies the band's cells row to row (rows keep their
    /// identity), blanks the vacated band. `n` is clamped to the region; rows never leave the grid.
    pub(crate) fn scroll_band(&mut self, region: Region, n: u16, up: bool, fill: Fill) {
        let n = n.min(region.height());
        let copies = region.height().saturating_sub(n);
        for i in 0..copies {
            let (dst, src) = if up {
                let dst = region.top.saturating_add(i);
                (dst, dst.saturating_add(n))
            } else {
                let dst = region.bottom.saturating_sub(i);
                (dst, dst.saturating_sub(n))
            };
            self.copy_band(dst, src, region.left, region.right);
        }
        let first = if up {
            region.bottom.saturating_add(1).saturating_sub(n)
        } else {
            region.top
        };
        for row in first..first.saturating_add(n) {
            if let Some(mut r) = self.row_mut(row) {
                r.blank_band(region.left, region.right, fill.style);
            }
        }
    }

    fn copy_band(&mut self, dst: u16, src: u16, left: u16, right: u16) {
        let (Some(a), Some(b)) = (self.order.slot_of(dst), self.order.slot_of(src)) else {
            return;
        };
        let Ok([to_row, from_row]) = self
            .slots
            .get_disjoint_mut([usize::from(a), usize::from(b)])
        else {
            return;
        };
        let span = usize::from(left)..=usize::from(right);
        let (Some(to), Some(from)) = (to_row.cells.get_mut(span.clone()), from_row.cells.get(span))
        else {
            return;
        };
        to.copy_from_slice(from);
        let width = u64::try_from(from.len()).unwrap_or(u64::MAX);
        let source = from_row.flags;
        let mut row = RowMut::new(to_row, &mut self.live_epoch, self.clock.now());
        row.finish_copy(left, right, source);
        self.stats.rows_stamped = self.stats.rows_stamped.saturating_add(1);
        self.stats.cells_copied = self.stats.cells_copied.saturating_add(width);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::grid::types::CellAttrs;
    use crate::storage::grid::Size;
    use crate::storage::ids::RowUid;

    const D: StyleId = StyleId::DEFAULT;

    fn grid(rows: u16, cols: u16) -> Grid {
        Grid::new(Size { rows, cols }).unwrap()
    }

    /// Row `r` gets the letter `a + r` repeated over its whole width.
    fn label(g: &mut Grid) {
        for r in 0..g.rows() {
            let text = vec![b'a' + u8::try_from(r).unwrap(); usize::from(g.cols())];
            assert_eq!(g.put_ascii(r, 0, &text, D, CellAttrs::NONE), g.cols());
        }
    }

    fn letter(g: &Grid, r: u16, col: u16) -> Option<char> {
        g.cell(r, col).scalar()
    }

    fn uids(g: &Grid) -> Vec<u64> {
        (0..g.rows())
            .map(|r| g.live_row(r).unwrap().uid.get())
            .collect()
    }

    fn shift(top: u16, bottom: u16, n: u16, up: bool) -> Shift {
        Shift {
            top,
            bottom,
            n,
            up,
            fill: Fill::BLANK,
            reset_chains: false,
        }
    }

    #[test]
    fn scroll_rows_up_moves_slots_not_cells() {
        let mut g = grid(4, 3);
        label(&mut g);
        let before = uids(&g);
        g.reset_stats();
        let mut leaving = Vec::new();
        g.scroll_rows(shift(0, 3, 1, true), &mut leaving);
        assert_eq!(
            (0..4).map(|r| letter(&g, r, 0)).collect::<Vec<_>>(),
            vec![Some('b'), Some('c'), Some('d'), None]
        );
        let after = uids(&g);
        assert_eq!(after[..3], before[1..], "survivors keep their identity");
        assert!(
            after[3] > *before.iter().max().unwrap(),
            "the new row has a fresh uid"
        );
        assert_eq!(leaving.len(), 1);
        assert_eq!((leaving[0].0, leaving[0].1.uid().get()), (0, before[0]));
        assert_eq!(
            leaving[0].1.cells().first().and_then(Cell::scalar),
            Some('a')
        );
        assert_eq!((g.stats().rows_stamped, g.stats().cells_copied), (1, 0));
        assert!(g.order.is_consistent());
    }

    #[test]
    fn scroll_rows_down_mirrors_it_and_a_region_leaves_the_rest_alone() {
        let mut g = grid(5, 2);
        label(&mut g);
        let before = uids(&g);
        let mut leaving = Vec::new();
        g.scroll_rows(shift(1, 3, 2, false), &mut leaving);
        let letters: Vec<_> = (0..5).map(|r| letter(&g, r, 0)).collect();
        assert_eq!(letters, vec![Some('a'), None, None, Some('b'), Some('e')]);
        assert_eq!(
            leaving.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
            vec![2, 3]
        );
        let after = uids(&g);
        assert_eq!(
            (after[0], after[3], after[4]),
            (before[0], before[1], before[4])
        );
    }

    #[test]
    fn a_background_fill_makes_styled_fresh_rows() {
        let mut g = grid(3, 4);
        let style = StyleId::from_raw(7);
        let mut leaving = Vec::new();
        g.scroll_rows(
            Shift {
                fill: Fill::background(style),
                ..shift(0, 2, 1, true)
            },
            &mut leaving,
        );
        assert!(g
            .row_cells(2)
            .iter()
            .all(|c| c.style() == style && c.scalar().is_none()));
        assert!((g.row_flags(2).styled(), g.row_flags(2).simple()) == (true, false));
        assert_eq!((g.row_extent(2), g.stats().cells_copied), (4, 4));
    }

    #[test]
    fn reset_chains_clears_wrap_flags_and_a_spacer_head_with_them() {
        let mut g = grid(3, 4);
        g.set_spacer_head(0);
        g.set_row_flags(1, RowFlags::EMPTY.with_wrap_continuation(true));
        let mut leaving = Vec::new();
        g.scroll_rows(
            Shift {
                reset_chains: true,
                ..shift(0, 2, 1, false)
            },
            &mut leaving,
        );
        for r in 0..3 {
            assert!(
                !g.row_flags(r).wrap() && !g.row_flags(r).wrap_continuation(),
                "row {r}"
            );
            assert!(g.row_cells(r).iter().all(|c| c.wide() != Wide::SpacerHead));
        }
    }

    #[test]
    fn the_pool_clears_bounds_and_renews() {
        let mut g = grid(2, 4);
        let mut row = Row::blank(4, RowUid::from_raw(900), 1);
        row.cells[0] = Cell::new(Content::scalar('x'), D, CellFlags::NONE);
        row.extent = 1;
        row.flags = RowFlags::EMPTY.with_wrap(true);
        g.recycle(row);
        assert_eq!(g.spare.len(), 1);
        let fresh = g.fresh_row();
        assert!(fresh.cells().iter().all(|c| *c == Cell::EMPTY));
        assert_eq!(
            (fresh.flags(), fresh.extent()),
            (RowFlags::EMPTY.with_simple(true).with_plain_text(true), 0)
        );
        assert_ne!(fresh.uid().get(), 900, "a recycled row never keeps its uid");
        assert_eq!(fresh.changed_at(), g.clock.now());
        for i in 0..400_u64 {
            g.recycle(Row::blank(4, RowUid::from_raw(i), 1));
        }
        assert_eq!(
            g.spare.len(),
            g.spare_cap,
            "2 rows + clamp(1 MiB / 32, 2, 128) = 130"
        );
        assert_eq!(g.spare_cap, 130);
        g.recycle(Row::blank(9, RowUid::from_raw(1), 1));
        assert_eq!(g.spare.len(), 130, "a row of another width is dropped");
    }

    #[test]
    fn a_band_scroll_copies_cells_keeps_identity_and_blanks_the_vacated_band() {
        let mut g = grid(4, 6);
        label(&mut g);
        let before = uids(&g);
        g.reset_stats();
        let region = Region {
            top: 0,
            bottom: 2,
            left: 1,
            right: 3,
        };
        g.scroll_band(region, 1, true, Fill::BLANK);
        assert_eq!(
            uids(&g),
            before,
            "rows never change identity in a band scroll"
        );
        assert_eq!(
            (
                letter(&g, 0, 0),
                letter(&g, 0, 1),
                letter(&g, 0, 3),
                letter(&g, 0, 4)
            ),
            (Some('a'), Some('b'), Some('b'), Some('a'))
        );
        assert_eq!(
            (
                letter(&g, 2, 0),
                letter(&g, 2, 1),
                letter(&g, 2, 3),
                letter(&g, 2, 4)
            ),
            (Some('c'), None, None, Some('c'))
        );
        assert_eq!(letter(&g, 3, 2), Some('d'), "below the region");
        assert_eq!(g.stats().cells_copied, 6, "two rows of three cells");
        assert_eq!(g.stats().rows_stamped, 3, "two copied rows and one blanked");
        assert!(!g.row_flags(0).simple() && g.row_extent(0) == 6);
    }

    #[test]
    fn a_band_edge_never_leaves_half_a_wide_pair() {
        let mut g = grid(3, 6);
        let _ = g.put(1, 3, '日', 2, D, CellAttrs::NONE);
        let region = Region {
            top: 0,
            bottom: 2,
            left: 0,
            right: 3,
        };
        g.scroll_band(region, 1, true, Fill::BLANK);
        let tables = crate::storage::tables::Tables::new(Default::default(), 1);
        assert_eq!(g.validate(&tables), Ok(()));
    }
}
