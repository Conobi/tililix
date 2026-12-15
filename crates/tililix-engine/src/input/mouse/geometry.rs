//! Surface pixels to grid cells and pixels, and the viewport test.

use std::num::NonZeroU32;

use super::types::GridCell;

/// The surface and cell sizes in device pixels. A zero cell size cannot be built.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MouseGeometry {
    /// Surface width; zero is allowed and gives a one-column grid.
    pub screen_width: u32,
    /// Surface height; zero is allowed and gives a one-row grid.
    pub screen_height: u32,
    /// Cell width, at least one pixel.
    pub cell_width: NonZeroU32,
    /// Cell height, at least one pixel.
    pub cell_height: NonZeroU32,
}

impl MouseGeometry {
    /// `None` when a cell size is zero (the host has no font metrics yet and sends nothing).
    pub fn new(
        screen_width: u32,
        screen_height: u32,
        cell_width: u32,
        cell_height: u32,
    ) -> Option<Self> {
        Some(Self {
            screen_width,
            screen_height,
            cell_width: NonZeroU32::new(cell_width)?,
            cell_height: NonZeroU32::new(cell_height)?,
        })
    }

    /// Grid width: `max(1, screen_width / cell_width)`.
    pub fn columns(&self) -> NonZeroU32 {
        grid_count(self.screen_width, self.cell_width)
    }

    /// Grid height: `max(1, screen_height / cell_height)`.
    pub fn rows(&self) -> NonZeroU32 {
        grid_count(self.screen_height, self.cell_height)
    }

    /// True when the position is left of, above, right of or below the surface. A position
    /// exactly equal to the surface size is inside. NaN must be filtered by the caller.
    pub(super) fn is_outside(&self, x: f32, y: f32) -> bool {
        x < 0.0 || y < 0.0 || x > self.screen_width as f32 || y > self.screen_height as f32
    }

    /// The clamped cell of a position.
    pub(super) fn cell_at(&self, x: f32, y: f32) -> GridCell {
        GridCell {
            x: axis_to_cell(x, self.cell_width, self.columns()),
            y: axis_to_cell(y, self.cell_height, self.rows()),
        }
    }
}

fn grid_count(screen: u32, cell: NonZeroU32) -> NonZeroU32 {
    NonZeroU32::new(screen.checked_div(cell.get()).unwrap_or(1)).unwrap_or(NonZeroU32::MIN)
}

/// The zero-based cell of one axis position: floored, negative values clamp to 0, anything
/// past the grid clamps to `count - 1`. Total: NaN gives 0 (the encoder drops NaN events
/// before it gets here) and infinities clamp. The division is done in `f64`, as libghostty
/// does, so cell boundaries agree with the oracle.
pub fn axis_to_cell(v: f32, cell: NonZeroU32, count: NonZeroU32) -> u32 {
    if v.is_nan() {
        return 0;
    }
    let cells = (f64::from(v).max(0.0) / f64::from(cell.get())).floor();
    let last = count.get().saturating_sub(1);
    if cells >= f64::from(last) {
        last
    } else {
        cells as u32
    }
}

/// The position as a rounded signed 32-bit pixel (SGR-pixels): half away from zero,
/// saturating at `i32::MIN` and `i32::MAX`. Total: NaN gives 0.
pub fn axis_to_pixel(v: f32) -> i32 {
    if v.is_nan() {
        return 0;
    }
    f64::from(v).round() as i32
}
