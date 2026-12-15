//! Grid sizes and scroll regions.

/// Largest grid in cells: 32 Mi cells are 256 MiB of 8-byte cells.
pub const MAX_GRID_CELLS: u64 = 33_554_432;

/// Rows and columns of a grid; both at least 1 once built with [`Size::checked`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Size {
    /// Screen rows.
    pub rows: u16,
    /// Screen columns.
    pub cols: u16,
}

/// Why a size was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum SizeError {
    /// More than [`MAX_GRID_CELLS`] cells.
    TooLarge,
}

impl Size {
    /// The size with each side raised to at least 1; refused above the cell cap, before anything is allocated.
    pub fn checked(rows: u16, cols: u16) -> Result<Size, SizeError> {
        let size = Size {
            rows: rows.max(1),
            cols: cols.max(1),
        };
        if size.cells() > MAX_GRID_CELLS {
            Err(SizeError::TooLarge)
        } else {
            Ok(size)
        }
    }

    /// Rows times columns, saturating.
    pub fn cells(self) -> u64 {
        u64::from(self.rows).saturating_mul(u64::from(self.cols))
    }
}

/// A scroll region: inclusive screen rows and columns (DECSTBM and DECSLRM).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Region {
    /// First row.
    pub top: u16,
    /// Last row.
    pub bottom: u16,
    /// First column.
    pub left: u16,
    /// Last column.
    pub right: u16,
}

impl Region {
    /// The whole grid.
    pub fn full(size: Size) -> Region {
        Region {
            top: 0,
            bottom: size.rows.saturating_sub(1),
            left: 0,
            right: size.cols.saturating_sub(1),
        }
    }

    /// The region cut to the grid, or `None` if nothing of it is left.
    pub fn clamped(self, size: Size) -> Option<Region> {
        let bottom = self.bottom.min(size.rows.saturating_sub(1));
        let right = self.right.min(size.cols.saturating_sub(1));
        (self.top <= bottom && self.left <= right).then_some(Region {
            top: self.top,
            bottom,
            left: self.left,
            right,
        })
    }

    /// Rows in the region; 1 for an inverted one.
    pub fn height(self) -> u16 {
        self.bottom.saturating_sub(self.top).saturating_add(1)
    }

    /// Whether the region spans every column, so a scroll can move whole rows.
    pub fn is_full_width(self, size: Size) -> bool {
        self.left == 0 && self.right >= size.cols.saturating_sub(1)
    }
}
