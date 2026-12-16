//! Where the cursor goes after a visible placement (libghostty's `display` rule).

use crate::graphics::budget::{cost, WorkMeter};
use crate::graphics::display::region::{after_region_scroll, before_region_scroll, ScrollPlan};
use crate::graphics::store::port::ScreenPort;
use crate::graphics::store::ImageStore;
use crate::storage::{Region, Size};

/// Pixels of image the cursor loop is allowed to scroll past: the tallest legal image.
const TALLEST_PX: u64 = 10_000;

/// What to do to the cursor after a placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorPlan {
    /// How many `index()` calls to make.
    pub index_calls: u32,
    /// The image reaches the right edge: the cursor goes to column 0 of the row below.
    pub wraps: bool,
    /// Column to move to once the loop is done.
    pub target_col: u16,
}

/// The plan for a `grid` `(columns, rows)` placement at `cursor` on a `size` screen with
/// `cell` pixel cells and scroll `region`. The scroll is bounded: the rows left in the region
/// plus what the tallest legal image can need, never the program's `r`.
pub fn cursor_plan(
    size: Size,
    cell: (u32, u32),
    region: Region,
    cursor: (u16, u16),
    grid: (u32, u32),
) -> CursorPlan {
    let target_x = u64::from(cursor.1).saturating_add(u64::from(grid.0));
    let wraps = target_x >= u64::from(size.cols);
    let requested = u64::from(grid.1)
        .saturating_sub(1)
        .saturating_add(u64::from(wraps));
    let inside = (region.top..=region.bottom).contains(&cursor.0)
        && (region.left..=region.right).contains(&cursor.1);
    let before = if inside {
        u64::from(region.bottom.saturating_sub(cursor.0))
    } else {
        0
    };
    let screen_rows = u64::from(size.rows);
    let max_scroll = if cell.1 == 0 {
        screen_rows
    } else {
        screen_rows
            .max(TALLEST_PX.div_ceil(u64::from(cell.1)))
            .saturating_add(1)
    };
    let calls = requested.min(before.saturating_add(max_scroll));
    CursorPlan {
        index_calls: u32::try_from(calls).unwrap_or(u32::MAX),
        wraps,
        target_col: if wraps {
            0
        } else {
            u16::try_from(target_x).unwrap_or(u16::MAX)
        },
    }
}

/// The meter cost of `plan`; a partial region also pays the hooks of every scrolling call.
pub fn plan_cost(plan: &CursorPlan, partial_region: bool, fixed_placements: u64) -> u64 {
    let per_call = if partial_region {
        cost::INDEX_STEP.saturating_add(cost::NODE.saturating_mul(fixed_placements))
    } else {
        cost::INDEX_STEP
    };
    per_call.saturating_mul(u64::from(plan.index_calls))
}

/// Whether the next `index()` at `cursor` scrolls `region` (and does not just move down).
fn index_scrolls(region: Region, cursor: (u16, u16)) -> bool {
    cursor.0 == region.bottom && (region.left..=region.right).contains(&cursor.1)
}

/// Runs `plan`: each scrolling `index()` goes through the region hooks. Leaves the cursor in
/// the plan's column; `set_cursor` clears a pending wrap.
pub(crate) fn run_plan(
    store: &mut ImageStore,
    scr: &mut dyn ScreenPort,
    meter: &mut WorkMeter,
    plan: CursorPlan,
) {
    for _ in 0..plan.index_calls {
        let region = scr.region();
        let scrolls = index_scrolls(region, scr.cursor());
        let hooks: ScrollPlan = if scrolls {
            before_region_scroll(store, scr, region, -1, meter)
        } else {
            ScrollPlan::default()
        };
        let _ = scr.index();
        after_region_scroll(store, scr, hooks);
    }
    let (row, _) = scr.cursor();
    scr.set_cursor(row, plan.target_col);
}
