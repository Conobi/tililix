//! Relative placements: the position of the root plus the offsets along the chain.

use std::collections::BTreeMap;

use crate::graphics::kernels::walk_chain;
use crate::graphics::placement::{Anchored, PlacementKey};
use crate::graphics::resolve::virt::ScanRun;
use crate::graphics::resolve::ViewLocator;
use crate::graphics::store::ImageStore;

/// The top-left window cell `(row, col)` of the visible runs of each virtual placement.
pub(crate) type VirtualCorners = BTreeMap<PlacementKey, (i64, i64)>;

/// The corners of `runs`, one pass; relative placements look their virtual root up here instead
/// of scanning every run.
pub(crate) fn virtual_corners(runs: &[ScanRun]) -> VirtualCorners {
    let mut corners = VirtualCorners::new();
    for r in runs {
        let Some(target) = r.target else { continue };
        let (row, col) = (i64::from(r.run.row), i64::from(r.run.col));
        corners
            .entry(target)
            .and_modify(|c| *c = (c.0.min(row), c.1.min(col)))
            .or_insert((row, col));
    }
    corners
}

/// The window cell `(row, col)` of the relative placement `key`, or `None` when its chain is
/// broken (counted in `errors`), its root is gone, dropped, or a virtual image with no visible run.
pub(crate) fn position(
    store: &ImageStore,
    key: PlacementKey,
    view: &mut dyn ViewLocator,
    corners: &VirtualCorners,
    errors: &mut u64,
) -> Option<(i64, i64)> {
    let (mut dh, mut dv) = (0_i64, 0_i64);
    let chain = walk_chain(key, |k| match store.placement(k)?.anchored {
        Anchored::Relative {
            parent,
            dh: h,
            dv: v,
        } => {
            dh = dh.saturating_add(i64::from(h));
            dv = dv.saturating_add(i64::from(v));
            Some(parent)
        }
        _ => None,
    });
    let Ok(chain) = chain else {
        *errors = errors.saturating_add(1);
        return None;
    };
    let (row, col) = match store.placement(chain.root)?.anchored {
        Anchored::Fixed { anchor } => {
            let (r, c) = view.locate(anchor)?;
            (i64::from(r), i64::from(c))
        }
        Anchored::Virtual => *corners.get(&chain.root)?,
        Anchored::Relative { .. } => return None,
    };
    Some((row.saturating_add(dv), col.saturating_add(dh)))
}
