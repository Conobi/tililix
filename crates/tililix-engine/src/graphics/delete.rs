//! `a=d`: which placements and images each selector reaches, and the metered removal.
//!
//! Selection is read-only and pays the meter per node examined, so a refusal (`EBUSY`) leaves
//! the store untouched. Cell selectors reach fixed placements on the live screen only: virtual
//! placements are drawn through Unicode placeholders, and history is not "visible".

use std::collections::BTreeSet;

use crate::graphics::budget::{cost, WorkMeter};
use crate::graphics::command::{Delete, DeleteTarget};
use crate::graphics::placement::{ImageId, PlacementKey};
use crate::graphics::response::KittyMessage;
use crate::graphics::store::hooks;
use crate::graphics::store::port::{sink, ScreenPort};
use crate::graphics::store::rules::{last_true, range_bounds};
use crate::graphics::store::ImageStore;

/// A fixed placement on the live screen, with its cell.
struct Live {
    key: PlacementKey,
    row: u16,
    col: u32,
}

impl ImageStore {
    fn live(
        &self,
        scr: &mut dyn ScreenPort,
        meter: &mut WorkMeter,
    ) -> Result<Vec<Live>, KittyMessage> {
        // Paid before the screen is asked: the live anchors the store owns are among the ones
        // it tracks.
        let nodes = u64::try_from(self.index.anchors_len()).unwrap_or(u64::MAX);
        if !meter.spend(cost::NODE.saturating_mul(nodes)) {
            return Err(KittyMessage::Busy);
        }
        let rows = scr.size().rows;
        let mut out = Vec::new();
        for (anchor, pos) in scr.anchors_in_rows(0..rows) {
            let Some(key) = self.index.owner_of(anchor) else {
                continue;
            };
            let row = last_true(rows, |r| scr.pos_of_cell(r, 0) <= pos).unwrap_or(0);
            // `off` counts from the start of the logical line: the column is relative to the row's start.
            let col = pos.off.saturating_sub(scr.pos_of_cell(row, 0).off);
            out.push(Live { key, row, col });
        }
        Ok(out)
    }

    /// Cells (x, y), 0-based, a live placement covers: `(col, row, columns, rows)`.
    fn cover(&self, live: &Live, cell: (u32, u32)) -> Option<(u64, u64, u64, u64)> {
        let p = self.index.get(live.key)?;
        let image = self.image(live.key.image)?;
        let (w, h) = p
            .geometry
            .extent(image.data().width, image.data().height, cell)?;
        Some((
            u64::from(live.col),
            u64::from(live.row),
            u64::from(w),
            u64::from(h),
        ))
    }

    /// Keys of fixed live placements whose cells satisfy `hit(col, row, width, height)`.
    fn select_cells(
        &self,
        scr: &mut dyn ScreenPort,
        meter: &mut WorkMeter,
        hit: impl Fn(u64, u64, u64, u64) -> bool,
    ) -> Result<Vec<PlacementKey>, KittyMessage> {
        let cell = scr.cell_px();
        let live = self.live(scr, meter)?;
        Ok(live
            .iter()
            .filter(|l| {
                self.cover(l, cell)
                    .is_some_and(|(c, r, w, h)| hit(c, r, w, h))
            })
            .map(|l| l.key)
            .collect())
    }

    /// Runs one `a=d`. `Ok(())` for a delete that removed nothing as well.
    pub(crate) fn delete(
        &mut self,
        del: &Delete,
        meter: &mut WorkMeter,
        scr: &mut dyn ScreenPort,
    ) -> Result<(), KittyMessage> {
        let mut whole: BTreeSet<ImageId> = BTreeSet::new();
        let keys: Vec<PlacementKey> = match del.target {
            DeleteTarget::All => self.live(scr, meter)?.into_iter().map(|l| l.key).collect(),
            DeleteTarget::Id {
                image_id,
                placement_id,
            } => self.by_ids(
                ImageId::new(image_id),
                placement_id,
                del.free,
                meter,
                &mut whole,
            )?,
            DeleteTarget::Newest {
                image_number,
                placement_id,
            } => {
                let found = self.newest_with_number(image_number);
                self.by_ids(found, placement_id, del.free, meter, &mut whole)?
            }
            DeleteTarget::AtCursor => {
                let (row, col) = scr.cursor();
                let (x, y) = (u64::from(col), u64::from(row));
                self.select_cells(scr, meter, |c, r, w, h| covers(c, r, w, h, x, y))?
            }
            DeleteTarget::AtCell { x, y } => match (x.checked_sub(1), y.checked_sub(1)) {
                (Some(x), Some(y)) => {
                    let (x, y) = (u64::from(x), u64::from(y));
                    self.select_cells(scr, meter, |c, r, w, h| covers(c, r, w, h, x, y))?
                }
                _ => Vec::new(),
            },
            DeleteTarget::AtCellZ { x, y, z } => match (x.checked_sub(1), y.checked_sub(1)) {
                (Some(x), Some(y)) => {
                    let (x, y) = (u64::from(x), u64::from(y));
                    let hits =
                        self.select_cells(scr, meter, |c, r, w, h| covers(c, r, w, h, x, y))?;
                    hits.into_iter()
                        .filter(|k| self.index.get(*k).is_some_and(|p| p.geometry.z == z))
                        .collect()
                }
                _ => Vec::new(),
            },
            DeleteTarget::Range { first, last } => {
                self.by_range(first, last, del.free, meter, &mut whole)?
            }
            DeleteTarget::Column { x } => match x.checked_sub(1) {
                Some(x) => {
                    let x = u64::from(x);
                    self.select_cells(scr, meter, |c, _, w, _| {
                        (c..c.saturating_add(w)).contains(&x)
                    })?
                }
                None => Vec::new(),
            },
            DeleteTarget::Row { y } => match y.checked_sub(1) {
                Some(y) => {
                    let y = u64::from(y);
                    self.select_cells(scr, meter, |_, r, _, h| {
                        (r..r.saturating_add(h)).contains(&y)
                    })?
                }
                None => Vec::new(),
            },
            DeleteTarget::ZIndex { z } => {
                let live: BTreeSet<PlacementKey> =
                    self.live(scr, meter)?.into_iter().map(|l| l.key).collect();
                let mut hits = Vec::new();
                for key in self.index.by_z_iter(z) {
                    if !meter.spend(cost::NODE) {
                        return Err(KittyMessage::Busy);
                    }
                    if live.contains(&key) {
                        hits.push(key);
                    }
                }
                hits
            }
            DeleteTarget::Frames { .. } => {
                if !hooks::delete_frames(self, del, meter, scr) {
                    return Err(KittyMessage::Busy);
                }
                return Ok(());
            }
        };
        // Prepay the removals: one node each, descendants included.
        let mut doomed = Vec::new();
        for key in keys {
            if self.index.subtree_paid(key, meter).is_none() {
                return Err(KittyMessage::Busy);
            }
            doomed.push(key);
        }
        self.start_recording();
        for key in doomed {
            if self.index.get(key).is_some() {
                self.remove_subtree(key, sink(&mut *scr));
            }
        }
        let lost = self.finish_recording();
        if del.free {
            for id in lost {
                if self.image(id).is_some_and(|i| i.placements() == 0) {
                    self.remove_image(id, sink(&mut *scr));
                }
            }
        }
        for id in whole {
            self.remove_image(id, sink(&mut *scr));
        }
        Ok(())
    }

    fn by_ids(
        &self,
        image: Option<ImageId>,
        placement_id: u32,
        free: bool,
        meter: &mut WorkMeter,
        whole: &mut BTreeSet<ImageId>,
    ) -> Result<Vec<PlacementKey>, KittyMessage> {
        let Some(image) = image.filter(|id| self.contains(*id)) else {
            return Ok(Vec::new());
        };
        if placement_id == 0 {
            self.pay_for_keys_of(image, meter)?;
            if free {
                whole.insert(image);
            }
            return Ok(self.index.keys_of(image));
        }
        let key = PlacementKey {
            image,
            slot: crate::graphics::placement::PlacementSlot::External(placement_id),
        };
        Ok(self.index.get(key).map(|_| key).into_iter().collect())
    }

    /// Pays for listing the keys of `image`: the image knows how many it has.
    fn pay_for_keys_of(&self, image: ImageId, meter: &mut WorkMeter) -> Result<(), KittyMessage> {
        let count = self.image(image).map_or(0, |i| u64::from(i.placements()));
        if meter.spend(cost::NODE.saturating_mul(count)) {
            Ok(())
        } else {
            Err(KittyMessage::Busy)
        }
    }

    fn by_range(
        &self,
        first: u32,
        last: u32,
        free: bool,
        meter: &mut WorkMeter,
        whole: &mut BTreeSet<ImageId>,
    ) -> Result<Vec<PlacementKey>, KittyMessage> {
        let Some((lo, hi)) = range_bounds(first, last) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        let (lo, hi) = (
            ImageId::new(lo.get()).unwrap_or(ImageId::MIN),
            ImageId::new(hi.get()).unwrap_or(ImageId::MAX),
        );
        // `images` is private to `store`: the walk goes through the accessor (lazy, in id order).
        for id in self.ids_between(lo, hi) {
            if !meter.spend(cost::NODE) {
                return Err(KittyMessage::Busy);
            }
            if free {
                whole.insert(id);
            }
            self.pay_for_keys_of(id, meter)?;
            out.extend(self.index.keys_of(id));
        }
        Ok(out)
    }
}

fn covers(c: u64, r: u64, w: u64, h: u64, x: u64, y: u64) -> bool {
    (c..c.saturating_add(w)).contains(&x) && (r..r.saturating_add(h)).contains(&y)
}
