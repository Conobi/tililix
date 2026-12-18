//! Small value types of the write API.

use super::flags::RowFlags;
use crate::storage::cell::{Cell, Semantic};
use crate::storage::ids::RowUid;
use crate::storage::style::StyleId;

/// What a writer stamps into every cell it writes: DECSCA protection and the OSC 133 mark.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CellAttrs {
    /// Protected from selective erase.
    pub protected: bool,
    /// The OSC 133 mark.
    pub semantic: Semantic,
}

impl CellAttrs {
    /// Unprotected, unmarked: the only attributes the simple-row path accepts.
    pub const NONE: CellAttrs = CellAttrs {
        protected: false,
        semantic: Semantic::None,
    };

    pub(crate) fn is_default(self) -> bool {
        self == CellAttrs::NONE
    }
}

impl Default for CellAttrs {
    fn default() -> CellAttrs {
        CellAttrs::NONE
    }
}

/// What [`Grid::put_narrow_run`] wrote: whole scalars, one cell each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NarrowRun {
    /// Bytes of text consumed.
    pub bytes: usize,
    /// Cells written, one per scalar.
    pub cells: u16,
    /// The last scalar written; NUL when nothing was.
    pub last: char,
    /// The first scalar above U+00FF, which the legacy-width row mark needs.
    pub high: Option<char>,
}

/// What [`Grid::put_mixed_run`] wrote: whole scalars, never half of one.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct MixedRun {
    /// Scalars stored.
    pub scalars: u16,
    /// Bytes of the text they take.
    pub bytes: usize,
    /// Cells they fill.
    pub cells: u16,
}

/// Which cells an erase may touch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FillKind {
    /// Every cell.
    All,
    /// Only cells that are not DECSCA-protected.
    UnprotectedOnly,
}

/// What erased and inserted cells become. The style is stored verbatim: behaviour decides what it holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Fill {
    /// Style of the blank cells (a non-default style makes background-only cells).
    pub style: StyleId,
    /// Which cells an erase may touch.
    pub kind: FillKind,
}

impl Fill {
    /// Default-style blanks over every cell.
    pub const BLANK: Fill = Fill {
        style: StyleId::DEFAULT,
        kind: FillKind::All,
    };

    /// Blanks in `style` over every cell.
    pub const fn background(style: StyleId) -> Fill {
        Fill {
            style,
            kind: FillKind::All,
        }
    }
}

/// Result of writing one scalar or cluster.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[must_use]
pub enum PutOutcome {
    /// The cell (and its tail) was written.
    Written,
    /// Outside the grid, or a wide cell at the last column: nothing changed.
    NoRoom,
    /// Width 0 (or an empty cluster): nothing changed.
    ZeroWidth,
}

/// Result of appending a scalar to a cell's cluster.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[must_use]
pub enum ExtendResult {
    /// The cluster grew.
    Extended,
    /// Over the cluster caps or the pool refused: the mark is dropped, the cell is unchanged.
    ClusterFull,
    /// Empty cell, spacer, or a dead cluster index: nothing to extend.
    NoCell,
}

/// A wide cell does not fit at that column.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NoRoom;

/// Columns one scalar takes in a row: the only two widths a cell writer accepts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Width {
    /// A narrow cell.
    One,
    /// A wide cell and its spacer tail.
    Two,
}

impl Width {
    /// `One` for 1, `Two` for 2; `None` for any other count, so no writer is handed 0 or 3 and more.
    pub const fn new(cells: u8) -> Option<Width> {
        match cells {
            1 => Some(Width::One),
            2 => Some(Width::Two),
            _ => None,
        }
    }

    /// Columns taken.
    pub const fn cells(self) -> u16 {
        match self {
            Width::One => 1,
            Width::Two => 2,
        }
    }

    /// The kind of the first cell.
    pub const fn kind(self) -> crate::storage::cell::Wide {
        match self {
            Width::One => crate::storage::cell::Wide::Narrow,
            Width::Two => crate::storage::cell::Wide::Wide,
        }
    }
}

/// A live row as a reader sees it.
#[derive(Clone, Copy, Debug)]
pub struct LiveRow<'a> {
    /// The row's cells, `cols` of them.
    pub cells: &'a [Cell],
    /// The row's flags.
    pub flags: RowFlags,
    /// The write clock value of the row's last change.
    pub changed_at: u64,
    /// The row's identity.
    pub uid: RowUid,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::cell::Wide;

    #[test]
    fn only_one_and_two_columns_are_widths() {
        for n in 0..=u8::MAX {
            assert_eq!(Width::new(n).is_some(), n == 1 || n == 2, "{n}");
        }
        assert_eq!(Width::new(1).map(Width::cells), Some(1));
        assert_eq!(Width::new(2).map(Width::cells), Some(2));
        assert_eq!(Width::One.kind(), Wide::Narrow);
        assert_eq!(Width::Two.kind(), Wide::Wide);
    }
}
