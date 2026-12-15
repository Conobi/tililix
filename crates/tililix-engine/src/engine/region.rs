//! Scroll margins: DECSTBM and DECSLRM validation exactly as libghostty, and the mode-69 reset.

use super::coord::sat_sub;
use super::cursor::{revalidate_pending_wrap, set_pos_1based};
use super::modes::Mode;
use super::state::Term;
use crate::parser::MarginOp;

/// Validates `(first, last)` 1-based, 0 or `None` meaning the default edge; `None` when `first >= last`.
pub(crate) fn band(first: Option<u16>, last: Option<u16>, len: u16) -> Option<(u16, u16)> {
    let first = first.unwrap_or(1).max(1);
    let last = match last {
        None | Some(0) => len,
        Some(l) => l.min(len),
    };
    (first < last).then_some((sat_sub(first, 1), sat_sub(last, 1)))
}

/// Applies a margin op. Returns false only for a bare `CSI s` with mode 69 off: the caller must
/// then save the cursor instead.
pub(crate) fn apply_margins(term: &mut Term, op: MarginOp) -> bool {
    match op {
        MarginOp::TopBottom { top, bottom } => {
            if let Some((t, b)) = band(top, bottom, term.size.rows) {
                term.region.top = t;
                term.region.bottom = b;
                set_pos_1based(term, 1, 1);
            }
            true
        }
        MarginOp::LeftRight { left, right } => {
            if term.modes.get(Mode::LeftRightMargins) {
                if let Some((l, r)) = band(left, right, term.size.cols) {
                    term.region.left = l;
                    term.region.right = r;
                    set_pos_1based(term, 1, 1);
                    revalidate_pending_wrap(term);
                }
            }
            true
        }
        MarginOp::LeftRightOrSaveCursor => {
            if term.modes.get(Mode::LeftRightMargins) {
                apply_margins(
                    term,
                    MarginOp::LeftRight {
                        left: None,
                        right: None,
                    },
                )
            } else {
                false
            }
        }
    }
}

/// Mode 69 was reset: full-width margins, then a pending wrap that no longer sits on the limit goes.
pub(crate) fn on_mode69_reset(term: &mut Term) {
    term.region.left = 0;
    term.region.right = sat_sub(term.size.cols, 1);
    revalidate_pending_wrap(term);
}
