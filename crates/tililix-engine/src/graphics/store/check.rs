//! The store's invariants, checked by tests after every command. Hidden
//! test support: one lint island, never fed by program input.
#![allow(clippy::arithmetic_side_effects)]

use std::collections::{BTreeMap, BTreeSet};

use crate::graphics::budget::{PixelBuf, WorkMeter};
use crate::graphics::placement::{Anchored, ImageId};
use crate::graphics::store::images::ImageStore;
use crate::graphics::store::rules::rank_of;
use crate::sync::Arc;

impl ImageStore {
    /// Every placement has its image, anchor and parent; the child, anchor, creation, layer,
    /// root, rank, number and eviction indexes equal what the placements and images say; every
    /// chain is acyclic and within the limit; the byte account equals the leases held.
    #[doc(hidden)]
    pub fn check_invariants(&self) -> Result<(), String> {
        let index = &self.index;
        let mut per_image: BTreeMap<ImageId, u32> = BTreeMap::new();
        let (mut fixed, mut relative, mut bytes) = (0_usize, 0_usize, 0_u64);
        for (key, p) in index.iter() {
            if !self.images.contains_key(&key.image) {
                return Err(format!("{key:?} has no image"));
            }
            *per_image.entry(key.image).or_insert(0) += 1;
            bytes += p.charge_bytes();
            match p.anchored {
                Anchored::Fixed { anchor } => {
                    fixed += 1;
                    if index.owner_of(anchor) != Some(*key) {
                        return Err(format!("{key:?}: anchor index disagrees"));
                    }
                }
                Anchored::Relative { parent, .. } => {
                    relative += 1;
                    if index.get(parent).is_none() || !index.has_child_link(parent, *key) {
                        return Err(format!("{key:?}: parent {parent:?} missing or unlinked"));
                    }
                    if let Err(fault) = index.up_chain(parent, *key) {
                        return Err(format!("{key:?}: chain {fault:?}"));
                    }
                }
                Anchored::Virtual => {}
            }
        }
        if index.created_len() != fixed || index.anchors_len() != fixed {
            return Err("creation or anchor index out of step".into());
        }
        if index.children_len() != relative || index.by_z_len() != index.len() {
            return Err("child or layer index out of step".into());
        }
        let roots: BTreeSet<_> = index
            .iter()
            .filter(|(k, p)| {
                !matches!(p.anchored, Anchored::Relative { .. }) && index.has_children(**k)
            })
            .map(|(k, _)| *k)
            .collect();
        if roots != index.roots() {
            return Err("relative roots out of step".into());
        }
        // Heights: every bound covers the true height, and no node ends deeper than the limit
        // (both hold after every step).
        let rich = self
            .limits
            .clone()
            .with_work_burst(u64::MAX)
            .with_work_cap(u64::MAX);
        let (mut meter, max) = (WorkMeter::new(&rich), u32::from(self.limits.parent_chain()));
        for (key, p) in index.iter() {
            let Some(exact) = index.exact_height(*key, &mut meter) else {
                return Err(format!("{key:?}: height walk failed"));
            };
            if p.height() < exact {
                return Err(format!(
                    "{key:?}: bound {} is below the true height {exact}",
                    p.height()
                ));
            }
            let depth = match p.anchored {
                Anchored::Relative { parent, .. } => index
                    .up_chain(parent, *key)
                    .map_or(0, |up| u32::from(up) + 1),
                _ => 0,
            };
            if depth + u32::from(exact) > max {
                return Err(format!(
                    "{key:?}: depth {depth} and height {exact} pass {max}"
                ));
            }
        }
        let mut numbered = 0;
        for (id, image) in &self.images {
            if image.placements != per_image.get(id).copied().unwrap_or(0) {
                return Err(format!("{id:?}: placement count"));
            }
            if image.rank != rank_of(image.placements, image.used(), image.transient()) {
                return Err(format!("{id:?}: rank"));
            }
            if !self
                .evict_order
                .contains(&(image.rank, image.transmission(), *id))
            {
                return Err(format!("{id:?}: missing from the eviction order"));
            }
            if image.number() != 0 {
                numbered += 1;
                if self.by_number.get(&(image.number(), image.transmission())) != Some(id) {
                    return Err(format!("{id:?}: number index"));
                }
            }
            bytes += image.held_bytes();
        }
        if self.evict_order.len() != self.images.len() || self.by_number.len() != numbered {
            return Err("eviction or number index out of step".into());
        }
        self.check_animation()?;
        if bytes != self.bytes {
            return Err(format!(
                "bytes: leases say {bytes}, the account {}",
                self.bytes
            ));
        }
        Ok(())
    }
}

impl ImageStore {
    /// Every animation holds what the image shows, each frame has the image's length and its
    /// own lease, and the derived sums equal the gaps.
    fn check_animation(&self) -> Result<(), String> {
        let cap = usize::try_from(self.limits.frames()).unwrap_or(usize::MAX);
        let mut seen: BTreeSet<*const PixelBuf> = BTreeSet::new();
        for (id, image) in &self.images {
            let d = image.data();
            let want = u64::from(d.width) * u64::from(d.height) * 4;
            let Some(a) = image.anim.as_ref() else {
                if d.rgba.bytes.len() as u64 != want || d.rgba.lease_bytes() < want {
                    return Err(format!("{id:?}: buffer length"));
                }
                if !seen.insert(Arc::as_ptr(&d.rgba)) {
                    return Err(format!("{id:?}: aliased buffer"));
                }
                continue;
            };
            if a.is_empty() || a.len() > cap {
                return Err(format!("{id:?}: {} frames", a.len()));
            }
            let Some(shown) = a.frames.get(a.current()) else {
                return Err(format!("{id:?}: current out of range"));
            };
            if !Arc::ptr_eq(&shown.buf, &d.rgba) {
                return Err(format!("{id:?}: Image.data is not the shown frame"));
            }
            let mut total = 0_u64;
            for (i, f) in a.frames.iter().enumerate() {
                if f.buf.bytes.len() as u64 != want || f.buf.lease_bytes() < want {
                    return Err(format!("{id:?}: frame {i} length"));
                }
                if !seen.insert(Arc::as_ptr(&f.buf)) {
                    return Err(format!("{id:?}: frame {i} aliased"));
                }
                if (f.gap_ms > 0) != a.is_displayable(i) {
                    return Err(format!("{id:?}: displayable set out of step at {i}"));
                }
                total += u64::from(f.gap_ms);
            }
            if total != a.total_ms() {
                return Err(format!(
                    "{id:?}: total_ms {} but gaps sum to {total}",
                    a.total_ms()
                ));
            }
        }
        if let Some(id) = self
            .anims
            .visible
            .iter()
            .find(|id| !self.images.contains_key(id))
        {
            return Err(format!("{id:?}: visible but gone"));
        }
        Ok(())
    }
}
