//! Building the list: fixed and relative placements, then placeholder runs.

use std::collections::BTreeMap;

use crate::graphics::resolve::view::ViewState;
use crate::graphics::resolve::{push_positioned, ViewLocator, MAX_DRAWN_PLACEMENTS};

use crate::graphics::display::geometry::Layer;
use crate::graphics::display::virt::{render_placement, VirtRun};
use crate::graphics::placement::{Anchored, ImageId, PlacementKey, PlacementSlot};
use crate::graphics::resolve::{Kind, ResolvedPlacement, MAX_RUNS};
use crate::graphics::scanner::RunScanner;
use crate::graphics::store::ImageStore;

use crate::graphics::scanner::PlaceholderRun;
/// A scanned run and the virtual placement it shows (`None` when none matches).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScanRun {
    pub run: PlaceholderRun,
    pub target: Option<PlacementKey>,
}

/// The virtual placement that image `image` / placement id `placement` of a placeholder shows:
/// an exact id must name a virtual placement; 0 picks the first virtual one of the image
/// (external before internal, lower id first).
pub(crate) fn placeholder_target(
    store: &ImageStore,
    image: u32,
    placement: u32,
) -> Option<PlacementKey> {
    let id = ImageId::new(image)?;
    if placement != 0 {
        let key = PlacementKey {
            image: id,
            slot: PlacementSlot::External(placement),
        };
        return matches!(store.placement(key)?.anchored, Anchored::Virtual).then_some(key);
    }
    store
        .index
        .of_image(id)
        .find(|(_, p)| matches!(p.anchored, Anchored::Virtual))
        .map(|(k, _)| *k)
}

/// Reads every row's placeholder cells into `vs.runs` (at most [`MAX_RUNS`]); returns whether a
/// run names an image that is not stored.
fn scan(store: &ImageStore, vs: &mut ViewState, view: &dyn ViewLocator) -> bool {
    let ViewState { runs, cells, .. } = vs;
    let full = std::cell::Cell::new(false);
    let mut pending = false;
    let mut targets: BTreeMap<(u32, u32), Option<PlacementKey>> = BTreeMap::new();
    let mut scanner = RunScanner::new();
    let mut emit = |run: PlaceholderRun| {
        if runs.len() >= MAX_RUNS {
            full.set(true);
            return;
        }
        if ImageId::new(run.image)
            .and_then(|id| store.image(id))
            .is_none()
        {
            pending = true;
        }
        let target = *targets
            .entry((run.image, run.placement))
            .or_insert_with(|| placeholder_target(store, run.image, run.placement));
        runs.push(ScanRun { run, target });
    };
    for row in 0..view.rows() {
        if full.get() {
            break;
        }
        cells.clear();
        view.placeholders(row, cells);
        if cells.is_empty() {
            continue;
        }
        scanner.start_row(row);
        for c in cells.iter() {
            scanner.cell(c, &mut emit);
        }
        scanner.end_row(&mut emit);
    }
    pending
}

/// One entry per run whose virtual placement and image are known.
fn push_virtual(store: &ImageStore, vs: &mut ViewState, view: &dyn ViewLocator) {
    let cell = view.cell_px();
    let ViewState { runs, scratch, .. } = vs;
    for sr in runs.iter() {
        let Some(key) = sr.target else { continue };
        let (Some(p), Some(image)) = (store.placement(key), store.image(key.image)) else {
            continue;
        };
        let data = image.data();
        let run = VirtRun {
            row: sr.run.image_row,
            col: sr.run.image_col,
            width: u32::from(sr.run.len),
            height: 1,
        };
        let Some(r) = render_placement(
            &run,
            (p.geometry.columns, p.geometry.rows),
            (data.width, data.height),
            cell,
        ) else {
            continue;
        };
        scratch.push(ResolvedPlacement {
            key,
            kind: Kind::Virtual,
            layer: Layer::BelowText,
            z: -1,
            view_row: i32::from(sr.run.row),
            view_col: i32::from(sr.run.col),
            cols: u32::from(sr.run.len),
            rows: 1,
            offset_x: r.offset_x,
            offset_y: r.offset_y,
            source: r.src,
            dest_w: r.dest_w,
            dest_h: r.dest_h,
        });
    }
}

/// Fills `vs.scratch` and `vs.images`; returns whether a placeholder names an image that is
/// not stored (still arriving).
pub(crate) fn build(store: &ImageStore, vs: &mut ViewState, view: &mut dyn ViewLocator) -> bool {
    vs.scratch.clear();
    vs.images.clear();
    vs.runs.clear();
    let cell = view.cell_px();
    let mut pending = false;
    if cell.0 != 0 && cell.1 != 0 {
        pending = scan(store, vs, &*view);
        push_virtual(store, vs, &*view);
        let mut errors = vs.chain_errors;
        push_positioned(store, view, &vs.runs, &mut vs.scratch, &mut errors);
        vs.chain_errors = errors;
    }
    vs.scratch.sort_unstable_by(|a, b| {
        (a.layer, a.z, a.key, a.view_row, a.view_col)
            .cmp(&(b.layer, b.z, b.key, b.view_row, b.view_col))
    });
    vs.scratch.truncate(MAX_DRAWN_PLACEMENTS);
    for e in &vs.scratch {
        if let Some(image) = store.image(e.key.image) {
            vs.images.push(crate::sync::Arc::clone(image.data()));
        }
    }
    vs.images.sort_unstable_by_key(|d| d.id);
    vs.images.dedup_by_key(|d| d.id);
    pending
}
