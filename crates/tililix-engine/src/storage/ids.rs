//! Line, position and row identities. Plain data, `Copy`, `Send` and `Sync`.

/// Identity of a logical line. Ids rise in display order and only a thaw ever gives one new content.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct LineId(u64);

impl LineId {
    /// The first id of every screen; nothing below it is ever issued.
    pub const ORIGIN: LineId = LineId(0x0001_0000_0000_0000);

    /// The raw number.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// `self + n`, stopping at `u64::MAX`: an exhausted clock ends history instead of wrapping.
    #[must_use]
    pub const fn saturating_add(self, n: u64) -> LineId {
        LineId(self.0.saturating_add(n))
    }
}

/// A place in history or in a live line: the line and a cell offset into its unwrapped text.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Pos {
    /// The logical line.
    pub line: LineId,
    /// Cells from the line start, spacer heads excluded, so it is the same at every width.
    pub off: u32,
}

/// Identity of a live row object: moves with the row through scrolls and is never reused.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct RowUid(u64);

impl RowUid {
    /// The raw number.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// The uid for a counter value; only a grid, which owns the counter, makes them.
    pub(crate) const fn from_raw(raw: u64) -> RowUid {
        RowUid(raw)
    }
}

/// The stable position of a live row: its line and the offset of its first cell.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct RowKey {
    /// The line the row belongs to.
    pub line: LineId,
    /// Offset of the row's first cell in that line.
    pub start: u32,
}

/// A value of the grid's write clock; a reader's `seen` stamp.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Gen(pub u64);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_line_id_is_two_to_the_48() {
        assert_eq!(LineId::ORIGIN.get(), 1_u64 << 48);
    }

    #[test]
    fn line_ids_saturate_instead_of_wrapping() {
        let top = LineId::ORIGIN.saturating_add(u64::MAX);
        assert_eq!(top.get(), u64::MAX);
        assert_eq!(top.saturating_add(1), top);
    }

    #[test]
    fn positions_order_by_line_then_offset() {
        let a = Pos {
            line: LineId::ORIGIN,
            off: 9,
        };
        let b = Pos {
            line: LineId::ORIGIN.saturating_add(1),
            off: 0,
        };
        assert!(a < b);
        assert!(
            Pos {
                line: a.line,
                off: 1
            } < a
        );
    }

    #[test]
    fn identities_are_small_copy_data() {
        assert_eq!(std::mem::size_of::<Pos>(), 16);
        fn is_copy_send_sync<T: Copy + Send + Sync>() {}
        is_copy_send_sync::<(LineId, Pos, RowUid, RowKey, Gen)>();
    }
}
