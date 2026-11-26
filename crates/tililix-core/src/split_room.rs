//! Whether a pane has room to split: the floor every split, keyboard, CLI or
//! drop, must clear before the model is touched.
//!
//! Splitting a pane too small leaves two terminals nobody can use, so a
//! split is refused when either half would hold fewer than
//! [`MIN_SPLIT_CELLS`] cells. The halves are predicted the way the view lays
//! them out ([`divide`]); the caller's `grid` turns each half into the grid
//! its terminal will compute, header inset included.

use crate::paned_model::{PaneNode, MAX_RATIO, MIN_RATIO};
use crate::types::{PaneId, SplitDirection};

/// Fewest cells (cols × rows) either half of a split may hold: 16×8.
pub const MIN_SPLIT_CELLS: usize = 128;

/// Shares `span` between a split's two children the way the view's divider
/// does: the first gets `round(span × ratio)`, the handle comes out of the
/// rest, and the second keeps what is left (never negative). `ratio` is
/// clamped to [`MIN_RATIO`]..=[`MAX_RATIO`] like the divider, a non-finite one
/// taken as 0.5.
pub fn divide(span: i32, ratio: f64, handle: i32) -> (i32, i32) {
    let ratio = if ratio.is_finite() {
        ratio.clamp(MIN_RATIO, MAX_RATIO)
    } else {
        0.5
    };
    let first = (f64::from(span) * ratio).round() as i32;
    (first, (span - first - handle.max(0)).max(0))
}

/// The size `leaf` gets when `root` is laid out in `outer`, every split
/// shared by [`divide`]: what a maximized pane's slot will be once the
/// layout is restored. `None` when `leaf` is not in `root`.
pub fn leaf_size(
    root: &PaneNode,
    leaf: PaneId,
    outer: (i32, i32),
    handle: i32,
) -> Option<(i32, i32)> {
    match root {
        PaneNode::Terminal(l) => (l.id == leaf).then_some(outer),
        PaneNode::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let (a, b) = divide(span(*direction, outer), *ratio, handle);
            leaf_size(first, leaf, with_span(*direction, outer, a), handle)
                .or_else(|| leaf_size(second, leaf, with_span(*direction, outer, b), handle))
        }
    }
}

/// The side of a size that a `direction` split divides.
fn span(direction: SplitDirection, (w, h): (i32, i32)) -> i32 {
    match direction {
        SplitDirection::Horizontal => w,
        SplitDirection::Vertical => h,
    }
}

/// A size whose `direction` side is `along`, the other kept.
fn with_span(direction: SplitDirection, (w, h): (i32, i32), along: i32) -> (i32, i32) {
    match direction {
        SplitDirection::Horizontal => (along, h),
        SplitDirection::Vertical => (w, along),
    }
}

/// Whether splitting a `pane`-sized pane along `direction` (at the model's
/// 0.5 ratio) leaves both halves at least [`MIN_SPLIT_CELLS`] cells.
///
/// `pane` and `handle` are in the units the view allocates in; `grid` maps a
/// half's size, in those units, to its `(cols, rows)`. An unallocated pane
/// (a zero or negative side) fits: a split issued before the first layout
/// has nothing to measure.
pub fn split_fits(
    pane: (i32, i32),
    direction: SplitDirection,
    handle: i32,
    grid: impl Fn((i32, i32)) -> (usize, usize),
) -> bool {
    if pane.0 <= 0 || pane.1 <= 0 {
        return true;
    }
    let (first, second) = divide(span(direction, pane), 0.5, handle);
    [first, second].into_iter().all(|along| {
        let (cols, rows) = grid(with_span(direction, pane, along));
        cols.saturating_mul(rows) >= MIN_SPLIT_CELLS
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 10×20 px cell, no inset, at least one cell per side like the view.
    fn cells((w, h): (i32, i32)) -> (usize, usize) {
        ((w / 10).max(1) as usize, (h / 20).max(1) as usize)
    }

    #[test]
    fn exactly_the_floor_splits_side_by_side() {
        // Halves of 160 px: 16 cols × 8 rows = 128.
        assert!(split_fits((320, 160), SplitDirection::Horizontal, 0, cells));
    }

    #[test]
    fn one_cell_under_the_floor_is_refused_side_by_side() {
        // One row: 2560 px gives 128 × 1 per half, 2559 leaves the second 127 × 1.
        let one_row = |(w, _): (i32, i32)| ((w / 10) as usize, 1);
        assert!(split_fits(
            (2560, 20),
            SplitDirection::Horizontal,
            0,
            one_row
        ));
        assert!(!split_fits(
            (2559, 20),
            SplitDirection::Horizontal,
            0,
            one_row
        ));
    }

    #[test]
    fn exactly_the_floor_splits_stacked() {
        // Halves of 160 px: 16 cols × 8 rows = 128.
        assert!(split_fits((160, 320), SplitDirection::Vertical, 0, cells));
    }

    #[test]
    fn under_the_floor_is_refused_stacked() {
        // 20 cols × 6 rows = 120.
        assert!(!split_fits((200, 240), SplitDirection::Vertical, 0, cells));
        // One column: 128 rows per half, then 127 in the second.
        let one_col = |(_, h): (i32, i32)| (1, (h / 20) as usize);
        assert!(split_fits((10, 5120), SplitDirection::Vertical, 0, one_col));
        assert!(!split_fits(
            (10, 5119),
            SplitDirection::Vertical,
            0,
            one_col
        ));
    }

    #[test]
    fn the_handle_comes_out_of_the_second_half() {
        // 320 px: 160 | 2 | 158, so the second half drops to 15 cols; 324 px
        // gives 162 | 2 | 160.
        assert!(!split_fits(
            (320, 160),
            SplitDirection::Horizontal,
            2,
            cells
        ));
        assert!(split_fits((324, 160), SplitDirection::Horizontal, 2, cells));
        assert!(!split_fits((160, 320), SplitDirection::Vertical, 2, cells));
    }

    #[test]
    fn an_odd_span_rounds_the_first_half_up() {
        let seen = std::cell::RefCell::new(Vec::new());
        split_fits((321, 160), SplitDirection::Horizontal, 2, |size| {
            seen.borrow_mut().push(size);
            cells(size)
        });
        assert_eq!(seen.into_inner(), vec![(161, 160), (158, 160)]);
    }

    #[test]
    fn the_grid_sees_the_inset_the_caller_folds_in() {
        // A header of 34 px over each half takes rows the bare size would give.
        let under_header = |(w, h): (i32, i32)| cells((w, h - 34));
        assert!(split_fits((320, 160), SplitDirection::Horizontal, 0, cells));
        assert!(!split_fits(
            (320, 160),
            SplitDirection::Horizontal,
            0,
            under_header
        ));
    }

    #[test]
    fn an_unallocated_pane_always_fits() {
        let never = |_: (i32, i32)| (0, 0);
        assert!(split_fits((0, 0), SplitDirection::Horizontal, 2, never));
        assert!(split_fits((0, 600), SplitDirection::Vertical, 2, never));
        assert!(split_fits((800, 0), SplitDirection::Horizontal, 2, never));
        assert!(split_fits((-1, 600), SplitDirection::Vertical, 2, never));
    }

    #[test]
    fn a_handle_wider_than_the_span_leaves_an_empty_second_half() {
        let seen = std::cell::RefCell::new(Vec::new());
        let fits = split_fits((4, 400), SplitDirection::Horizontal, 10, |size| {
            seen.borrow_mut().push(size);
            cells(size)
        });
        assert!(!fits);
        assert_eq!(seen.into_inner()[..1], [(2, 400)]);
    }

    #[test]
    fn divide_mirrors_the_divider() {
        assert_eq!(divide(321, 0.5, 2), (161, 158));
        assert_eq!(divide(100, 0.75, 2), (75, 23));
        assert_eq!(divide(100, 0.99, 0), (99, 1), "the bound is 0.99");
        assert_eq!(divide(100, 1.0, 0), (99, 1), "clamped like the divider");
        assert_eq!(divide(100, 0.0, 0), (1, 99));
        assert_eq!(divide(100, f64::NAN, 0), (50, 50));
        assert_eq!(divide(3, 0.5, 10), (2, 0));
    }

    #[test]
    fn leaf_size_follows_every_split_on_the_way_down() {
        use crate::paned_model::PanedModel;
        let mut model = PanedModel::new();
        let a = model.focused();
        let b = model.split(a, SplitDirection::Horizontal).expect("split a");
        let c = model.split(b, SplitDirection::Vertical).expect("split b");
        let root = model.root();
        // a | b-over-c: 500 | 2 | 498 wide, then 300 / 2 / 298 tall on the right.
        assert_eq!(leaf_size(root, a, (1000, 600), 2), Some((500, 600)));
        assert_eq!(leaf_size(root, b, (1000, 600), 2), Some((498, 300)));
        assert_eq!(leaf_size(root, c, (1000, 600), 2), Some((498, 298)));
        assert_eq!(leaf_size(root, PaneId::nil(), (1000, 600), 2), None);
    }
}
