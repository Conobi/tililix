//! ED 2 and ED 22: placements on the live rows go, then every image nothing shows.

use crate::graphics::display::geometry::grid_size;
use crate::graphics::placement::{Anchored, PlacementKey};
use crate::graphics::store::port::{sink, ScreenPort};
use crate::graphics::store::ImageStore;

/// Removes the placements whose cells reach the live rows, with their relative subtrees: the
/// ones anchored there and the ones anchored in the history that are tall enough to end on a
/// live row. Then frees every image without a placement, those unplaced earlier included
/// (unlike `d=A`). A placement that ends above the live rows stays; ED 22 calls this after
/// its scroll into the history, so it only sees what is still visible.
pub(crate) fn erase_display(store: &mut ImageStore, scr: &mut dyn ScreenPort) {
    let cell = scr.cell_px();
    let anchored: Vec<(PlacementKey, crate::graphics::store::port::Anchor)> = store
        .index
        .iter()
        .filter_map(|(key, p)| match p.anchored {
            Anchored::Fixed { anchor } => Some((*key, anchor)),
            _ => None,
        })
        .collect();
    let mut victims = Vec::new();
    for (key, anchor) in anchored {
        let Some(above) = scr.rows_above_live(anchor) else {
            continue;
        };
        if above > 0 {
            let reaches = match (store.placement(key), store.image(key.image)) {
                (Some(p), Some(image)) => {
                    let data = image.data();
                    let (_, rows) = grid_size(&p.geometry, data.width, data.height, cell);
                    rows > above
                }
                _ => false,
            };
            if !reaches {
                continue;
            }
        }
        victims.push(key);
    }
    for key in victims {
        store.remove_subtree(key, sink(scr));
    }
    store.free_unplaced(sink(scr));
}
