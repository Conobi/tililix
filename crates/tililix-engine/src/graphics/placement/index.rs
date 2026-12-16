//! The placement indexes, as pure data. `ImageStore` owns one and keeps it in step
//! with the images; nothing else writes it.

use std::collections::{BTreeMap, BTreeSet};

use super::{Anchored, Geometry, ImageId, Placement, PlacementKey, PlacementSlot};
use crate::graphics::budget::{cost, WorkMeter};
use crate::graphics::kernels::{walk_chain, ChainError, MAX_CHAIN};
use crate::graphics::store::port::Anchor;
use crate::graphics::store::rules::height_after;

/// Why an ancestor walk failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the faults
pub enum ChainFault {
    Cycle,
    TooDeep,
    Missing,
}

/// Placements and the indexes over them.
#[derive(Debug, Default)]
pub struct PlacementIndex {
    placements: BTreeMap<PlacementKey, Placement>,
    children: BTreeSet<(PlacementKey, PlacementKey)>,
    created_order: BTreeSet<(u64, PlacementKey)>,
    by_anchor: BTreeMap<Anchor, PlacementKey>,
    relative_roots: BTreeSet<PlacementKey>,
    by_z: BTreeSet<(i32, PlacementKey)>,
    next_internal: u32,
}

impl PlacementIndex {
    /// Replaces the display keys of `key` when `g` keeps its layer (the `by_z` index is keyed
    /// by it); false when the placement does not exist or `g.z` differs.
    pub(crate) fn set_geometry(&mut self, key: PlacementKey, g: Geometry) -> bool {
        match self.placements.get_mut(&key) {
            Some(p) if p.geometry.z == g.z => {
                p.geometry = g;
                true
            }
            _ => false,
        }
    }

    /// The placement with this key.
    pub fn get(&self, key: PlacementKey) -> Option<&Placement> {
        self.placements.get(&key)
    }

    /// Placements stored.
    pub fn len(&self) -> usize {
        self.placements.len()
    }

    /// Whether no placement is stored.
    pub fn is_empty(&self) -> bool {
        self.placements.is_empty()
    }

    /// Every placement, in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&PlacementKey, &Placement)> {
        self.placements.iter()
    }

    /// The placement an anchor belongs to.
    pub fn owner_of(&self, anchor: Anchor) -> Option<PlacementKey> {
        self.by_anchor.get(&anchor).copied()
    }

    /// The keys of one image, in key order.
    pub fn keys_of(&self, image: ImageId) -> Vec<PlacementKey> {
        self.placements
            .range(PlacementKey::first(image)..=PlacementKey::last(image))
            .map(|(k, _)| *k)
            .collect()
    }

    /// The placements of one image, in key order, without collecting them.
    pub fn of_image(&self, image: ImageId) -> impl Iterator<Item = (&PlacementKey, &Placement)> {
        self.placements
            .range(PlacementKey::first(image)..=PlacementKey::last(image))
    }

    /// The lowest key of an image: the parent a `P` without `Q` names.
    pub fn first_of(&self, image: ImageId) -> Option<PlacementKey> {
        self.placements
            .range(PlacementKey::first(image)..=PlacementKey::last(image))
            .next()
            .map(|(k, _)| *k)
    }

    /// The direct children of a placement.
    pub fn children_of(&self, parent: PlacementKey) -> impl Iterator<Item = PlacementKey> + '_ {
        self.children
            .range((parent, PlacementKey::MIN)..=(parent, PlacementKey::MAX))
            .map(|(_, child)| *child)
    }

    /// Whether any placement names `key` as its parent.
    pub fn has_children(&self, key: PlacementKey) -> bool {
        self.children_of(key).next().is_some()
    }

    /// Whether `child` is linked under `parent`.
    pub fn has_child_link(&self, parent: PlacementKey, child: PlacementKey) -> bool {
        self.children.contains(&(parent, child))
    }

    /// Placements that have children and are not relative themselves.
    pub fn roots(&self) -> BTreeSet<PlacementKey> {
        self.relative_roots.clone()
    }

    /// Placements at layer `z`, any kind.
    pub fn by_z_keys(&self, z: i32) -> Vec<PlacementKey> {
        self.by_z
            .range((z, PlacementKey::MIN)..=(z, PlacementKey::MAX))
            .map(|(_, k)| *k)
            .collect()
    }

    /// Placements at layer `z`, any kind, lazily in key order.
    pub fn by_z_iter(&self, z: i32) -> impl Iterator<Item = PlacementKey> + '_ {
        self.by_z
            .range((z, PlacementKey::MIN)..=(z, PlacementKey::MAX))
            .map(|(_, k)| *k)
    }

    /// Entries of the creation-order index (fixed placements).
    pub fn created_len(&self) -> usize {
        self.created_order.len()
    }

    /// Entries of the anchor index.
    pub fn anchors_len(&self) -> usize {
        self.by_anchor.len()
    }

    /// Entries of the child-link index.
    pub fn children_len(&self) -> usize {
        self.children.len()
    }

    /// Entries of the layer index.
    pub fn by_z_len(&self) -> usize {
        self.by_z.len()
    }

    /// The oldest fixed placement whose anchor is not in `live`, other than `spare`.
    pub fn oldest_off_screen(
        &self,
        live: &BTreeSet<Anchor>,
        spare: Option<PlacementKey>,
    ) -> Option<PlacementKey> {
        self.created_order.iter().find_map(|(_, key)| {
            match self.placements.get(key).map(|p| p.anchored) {
                Some(Anchored::Fixed { anchor })
                    if !live.contains(&anchor) && spare != Some(*key) =>
                {
                    Some(*key)
                }
                _ => None,
            }
        })
    }

    /// The top of the chain `key` hangs from (`key` itself for a root or a missing link); at
    /// most `MAX_CHAIN` links are followed.
    pub fn root_of(&self, key: PlacementKey) -> PlacementKey {
        let mut at = key;
        for _ in 0..=MAX_CHAIN {
            match self.placements.get(&at).map(|p| p.anchored) {
                Some(Anchored::Relative { parent, .. }) => at = parent,
                _ => break,
            }
        }
        at
    }

    /// A free internal slot for `image`, or `None` when every probe is taken.
    pub fn fresh_internal(&mut self, image: ImageId) -> Option<PlacementSlot> {
        for _ in 0..=self.placements.len() {
            self.next_internal = self.next_internal.checked_add(1).unwrap_or(1);
            let slot = PlacementSlot::Internal(self.next_internal);
            if !self.placements.contains_key(&PlacementKey { image, slot }) {
                return Some(slot);
            }
        }
        None
    }

    fn refresh_root(&mut self, key: PlacementKey) {
        let relative = matches!(
            self.placements.get(&key).map(|p| p.anchored),
            Some(Anchored::Relative { .. })
        );
        let is_root = self.placements.contains_key(&key) && !relative && self.has_children(key);
        if is_root {
            self.relative_roots.insert(key);
        } else {
            self.relative_roots.remove(&key);
        }
    }

    /// Adds a placement to every index. The key must be free (replace = `remove` then `insert`).
    pub fn insert(&mut self, p: Placement) {
        let key = p.key;
        match p.anchored {
            Anchored::Fixed { anchor } => {
                self.created_order.insert((p.created, key));
                self.by_anchor.insert(anchor, key);
            }
            Anchored::Relative { parent, .. } => {
                self.children.insert((parent, key));
            }
            Anchored::Virtual => {}
        }
        self.by_z.insert((p.geometry.z, key));
        let parent = match p.anchored {
            Anchored::Relative { parent, .. } => Some(parent),
            _ => None,
        };
        self.placements.insert(key, p);
        self.refresh_root(key);
        if let Some(parent) = parent {
            self.refresh_root(parent);
        }
    }

    /// Removes a placement from every index; its children's links stay (a replacement
    /// re-inserts the key, a delete removes the subtree first).
    pub fn remove(&mut self, key: PlacementKey) -> Option<Placement> {
        let p = self.placements.remove(&key)?;
        match p.anchored {
            Anchored::Fixed { anchor } => {
                self.created_order.remove(&(p.created, key));
                self.by_anchor.remove(&anchor);
            }
            Anchored::Relative { parent, .. } => {
                self.children.remove(&(parent, key));
                self.refresh_root(parent);
            }
            Anchored::Virtual => {}
        }
        self.by_z.remove(&(p.geometry.z, key));
        self.refresh_root(key);
        Some(p)
    }

    /// `root` and every descendant, parents before children, each once, without recursion.
    pub fn subtree(&self, root: PlacementKey) -> Vec<PlacementKey> {
        let cap = self.placements.len().saturating_add(1);
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(key) = stack.pop() {
            if out.len() >= cap {
                break;
            }
            out.push(key);
            stack.extend(self.children_of(key));
        }
        out
    }

    /// Links from `from` up to its root (0 when `from` is a root); `own` is the key of the
    /// placement being created, so meeting it is a cycle.
    pub fn up_chain(&self, from: PlacementKey, own: PlacementKey) -> Result<u8, ChainFault> {
        let (mut hit, mut missing) = (false, false);
        let walked = walk_chain(from, |key| {
            if key == own {
                hit = true;
            }
            match self.placements.get(&key) {
                Some(p) => match p.anchored {
                    Anchored::Relative { parent, .. } => Some(parent),
                    _ => None,
                },
                None => {
                    missing = true;
                    None
                }
            }
        });
        if hit {
            return Err(ChainFault::Cycle);
        }
        match walked {
            Err(ChainError::Cycle) => Err(ChainFault::Cycle),
            Err(ChainError::TooDeep) => Err(ChainFault::TooDeep),
            Ok(_) if missing => Err(ChainFault::Missing),
            Ok(chain) => Ok(chain.links),
        }
    }

    /// Raises the bound of `parent` and each ancestor above it for a new child of bound `child`.
    pub fn bump_heights(&mut self, parent: PlacementKey, child: u8) {
        let (mut at, mut distance) = (parent, 1_u8);
        for _ in 0..=MAX_CHAIN {
            let Some(p) = self.placements.get_mut(&at) else {
                return;
            };
            p.set_height(height_after(p.height(), child, distance));
            match p.anchored {
                Anchored::Relative { parent, .. } => {
                    at = parent;
                    distance = distance.saturating_add(1);
                }
                _ => return,
            }
        }
    }

    /// Stores a recomputed bound.
    pub fn set_height(&mut self, key: PlacementKey, height: u8) {
        if let Some(p) = self.placements.get_mut(&key) {
            p.set_height(height);
        }
    }

    /// `subtree`, paying 64 units for each node before it is expanded; `None` (the meter is
    /// short) after at most one node of unpaid work.
    pub fn subtree_paid(
        &self,
        root: PlacementKey,
        meter: &mut WorkMeter,
    ) -> Option<Vec<PlacementKey>> {
        let cap = self.placements.len().saturating_add(1);
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(key) = stack.pop() {
            if out.len() >= cap || !meter.spend(cost::NODE) {
                return None;
            }
            out.push(key);
            stack.extend(self.children_of(key));
        }
        Some(out)
    }

    /// The exact height of `root`'s subtree (0 = no children), paying 64 units a node;
    /// `None` when the meter is short or the index is inconsistent.
    pub fn exact_height(&self, root: PlacementKey, meter: &mut WorkMeter) -> Option<u8> {
        let cap = self.placements.len().saturating_add(1);
        let (mut best, mut visited) = (0_u8, 0_usize);
        let mut stack = vec![(root, 0_u8)];
        while let Some((key, depth)) = stack.pop() {
            visited = visited.saturating_add(1);
            if visited > cap || !meter.spend(cost::NODE) {
                return None;
            }
            best = best.max(depth);
            stack.extend(self.children_of(key).map(|c| (c, depth.saturating_add(1))));
        }
        Some(best)
    }
}
