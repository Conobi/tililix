//! Pure rules of the store: eviction rank, relative-chain depth, delete ranges, row search.
//!
//! Production code calls these and keeps no second copy.

use std::num::NonZeroU32;

/// Where an image stands in the eviction order; lower goes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[allow(missing_docs)] // the variant names are the eviction classes
pub enum Rank {
    UnplacedTransient,
    Unplaced,
    UnplacedUsed,
    Placed,
}

/// The rank of an image with `placements` placements; `used` once any placement was made.
pub const fn rank_of(placements: u32, used: bool, transient: bool) -> Rank {
    if placements > 0 {
        Rank::Placed
    } else if used {
        Rank::UnplacedUsed
    } else if transient {
        Rank::UnplacedTransient
    } else {
        Rank::Unplaced
    }
}

/// Whether a new link `up` links below a root fits with a subtree of bound `height` under it:
/// the deepest node would sit at `up + 1 + height <= max`.
pub const fn depth_fits(up: u8, height: u8, max: u8) -> bool {
    (up as u16).saturating_add(1).saturating_add(height as u16) <= max as u16
}

/// The bound of an ancestor `distance` links above a child whose subtree has bound `child`.
pub const fn height_after(ancestor: u8, child: u8, distance: u8) -> u8 {
    let want = child.saturating_add(distance);
    if want > ancestor {
        want
    } else {
        ancestor
    }
}

/// The ids `first..=last` as non-zero bounds, or `None` when no id lies in the range
/// (`BTreeMap::range` panics on `start > end`, so every range query goes through this).
pub const fn range_bounds(first: u32, last: u32) -> Option<(NonZeroU32, NonZeroU32)> {
    if first > last {
        return None;
    }
    let lo = if first == 0 { 1 } else { first };
    match (NonZeroU32::new(lo), NonZeroU32::new(last)) {
        (Some(a), Some(b)) => Some((a, b)),
        _ => None,
    }
}

/// The last row below `rows` for which the monotone predicate (true, then false) holds.
pub fn last_true(rows: u16, mut pred: impl FnMut(u16) -> bool) -> Option<u16> {
    let (mut lo, mut hi) = (0_u16, rows);
    while lo < hi {
        let mid = lo.saturating_add(hi.saturating_sub(lo) / 2);
        if pred(mid) {
            lo = mid.saturating_add(1);
        } else {
            hi = mid;
        }
    }
    lo.checked_sub(1)
}
