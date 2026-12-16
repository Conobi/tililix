//! Images of one screen: the id map, the age and eviction indexes, the byte account, and the
//! three mutators (`insert_placement`, `remove_placement`, `remove_image`) that are the only
//! code allowed to change them.

use std::collections::{BTreeMap, BTreeSet};

use crate::graphics::animation::{AnimIndex, AnimStats, Animation};
use crate::graphics::budget::{GraphicsPool, PaneShare, PixelBuf};
use crate::graphics::limits::GraphicsLimits;
use crate::graphics::placement::{Geometry, ImageId, Placement, PlacementIndex, PlacementKey};
use crate::graphics::response::{KittyMessage, NoSpaceWhat};
use crate::graphics::store::port::AnchorSink;
use crate::graphics::store::rules::{rank_of, Rank};
use crate::graphics::transfer::Transmitted;
use crate::storage::ScreenKey;
use crate::sync::Arc;

/// The pixels of one image generation, immutable and shared with the renderer.
#[derive(Debug)]
pub struct ImageData {
    /// The id.
    pub id: ImageId,
    /// Process-wide, never reused: changes whenever the pixels do.
    pub generation: u64,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// RGBA8 pixels and the lease that pays for them.
    pub rgba: Arc<PixelBuf>,
}

/// One stored image.
#[derive(Debug)]
pub struct Image {
    pub(crate) data: Arc<ImageData>,
    number: u32,
    transient: bool,
    transmission: u64,
    pub(super) placements: u32,
    used: bool,
    pub(super) rank: Rank,
    pub(crate) anim: Option<Box<Animation>>,
}

impl Image {
    /// The pixels.
    pub fn data(&self) -> &Arc<ImageData> {
        &self.data
    }

    /// The program's `I`, 0 when none.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// Placements of this image.
    pub fn placements(&self) -> u32 {
        self.placements
    }

    /// Whether the program asked for a transient image.
    pub fn transient(&self) -> bool {
        self.transient
    }

    /// Whether a placement was ever made.
    pub fn used(&self) -> bool {
        self.used
    }

    /// Age stamp: later transmissions have larger values.
    pub fn transmission(&self) -> u64 {
        self.transmission
    }

    /// Bytes this image's frames hold (the shown frame counts once).
    pub(crate) fn held_bytes(&self) -> u64 {
        match &self.anim {
            Some(a) => a
                .frames
                .iter()
                .map(|f| f.buf.lease_bytes())
                .fold(0, u64::saturating_add),
            None => self.data.rgba.lease_bytes(),
        }
    }

    /// Frames, the image's own pixels included.
    pub fn frame_count(&self) -> usize {
        self.anim.as_ref().map_or(1, |a| a.len())
    }

    /// Pixels of frame `i` (0 is frame 1), shown or not.
    pub fn frame_pixels(&self, i: usize) -> Option<&[u8]> {
        match &self.anim {
            Some(a) => a.frames.get(i).map(|f| &*f.buf.bytes),
            None => (i == 0).then(|| &*self.data.rgba.bytes),
        }
    }

    /// Gap of every frame in ms, frame 1 first.
    pub fn frame_gaps(&self) -> Vec<u32> {
        match &self.anim {
            Some(a) => a.frames.iter().map(|f| f.gap_ms).collect(),
            None => vec![0],
        }
    }
}

/// Counters of the store.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreStats {
    /// Images removed by `evict_one`.
    pub evictions: u64,
    /// Entries of the eviction index inspected by `evict_one`.
    pub evict_steps: u64,
}

/// Images, placements and the accounts over them, for one screen.
#[derive(Debug)]
pub struct ImageStore {
    pub(crate) pool: Arc<GraphicsPool>,
    pub(crate) pane: Arc<PaneShare>,
    pub(crate) screen: ScreenKey,
    pub(crate) limits: GraphicsLimits,
    pub(super) images: BTreeMap<ImageId, Image>,
    pub(super) by_number: BTreeMap<(u32, u64), ImageId>,
    pub(super) evict_order: BTreeSet<(Rank, u64, ImageId)>,
    pub(crate) index: PlacementIndex,
    clock: u64,
    pub(super) bytes: u64,
    pub(crate) pins: [Option<ImageId>; 2],
    mutations: u64,
    stats: StoreStats,
    recording: bool,
    lost: BTreeSet<ImageId>,
    pub(crate) anims: AnimIndex,
}

impl ImageStore {
    /// An empty store charging `pane` and `pool` for `screen`.
    pub fn new(
        pool: &Arc<GraphicsPool>,
        pane: &Arc<PaneShare>,
        screen: ScreenKey,
        limits: GraphicsLimits,
    ) -> ImageStore {
        ImageStore {
            pool: Arc::clone(pool),
            pane: Arc::clone(pane),
            screen,
            limits,
            images: BTreeMap::new(),
            by_number: BTreeMap::new(),
            evict_order: BTreeSet::new(),
            index: PlacementIndex::default(),
            clock: 0,
            bytes: 0,
            pins: [None, None],
            mutations: 0,
            stats: StoreStats::default(),
            recording: false,
            lost: BTreeSet::new(),
            anims: AnimIndex::default(),
        }
    }

    /// Images stored.
    pub fn len(&self) -> usize {
        self.images.len()
    }

    /// Whether no image is stored.
    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }

    /// Every image id, ascending.
    pub fn ids(&self) -> Vec<ImageId> {
        self.images.keys().copied().collect()
    }

    /// Whether `id` is stored.
    pub fn contains(&self, id: ImageId) -> bool {
        self.images.contains_key(&id)
    }

    /// The ids in `lo..=hi`, ascending and lazily (`lo <= hi`: the caller went through `range_bounds`).
    pub(crate) fn ids_between(
        &self,
        lo: ImageId,
        hi: ImageId,
    ) -> impl Iterator<Item = ImageId> + '_ {
        self.images.range(lo..=hi).map(|(id, _)| *id)
    }

    /// The image with this id.
    pub fn image(&self, id: ImageId) -> Option<&Image> {
        self.images.get(&id)
    }

    /// The most recently transmitted image with number `n`.
    pub fn newest_with_number(&self, n: u32) -> Option<ImageId> {
        self.by_number
            .range((n, 0)..=(n, u64::MAX))
            .next_back()
            .map(|(_, id)| *id)
    }

    /// The placement with this key.
    pub fn placement(&self, key: PlacementKey) -> Option<&Placement> {
        self.index.get(key)
    }

    /// Every placement key, in key order.
    pub fn placement_keys(&self) -> Vec<PlacementKey> {
        self.index.iter().map(|(k, _)| *k).collect()
    }

    /// Placements stored.
    pub fn placement_count(&self) -> usize {
        self.index.len()
    }

    /// Commands that changed the store (a delete that removes nothing is not one).
    pub fn mutations(&self) -> u64 {
        self.mutations
    }

    /// Counters of the animation code.
    pub fn anim_stats(&self) -> AnimStats {
        self.anims.stats
    }

    /// Eviction counters.
    pub fn stats(&self) -> StoreStats {
        self.stats
    }

    /// Bytes held: every pixel lease and 256 per placement.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn tick(&mut self) -> u64 {
        self.clock = self.clock.saturating_add(1);
        self.clock
    }

    fn bump(&mut self) {
        self.mutations = self.mutations.saturating_add(1);
    }

    pub(crate) fn image_mut(&mut self, id: ImageId) -> Option<&mut Image> {
        self.images.get_mut(&id)
    }

    /// Moves the byte account by an animation edit.
    pub(crate) fn adjust_bytes(&mut self, add: u64, sub: u64) {
        self.bytes = self.bytes.saturating_add(add).saturating_sub(sub);
    }

    /// Points `Image.data` at the shown frame with a fresh generation; edits the
    /// `ImageData` in place (no allocation) when nobody else holds it.
    pub(crate) fn refresh_shown(&mut self, id: ImageId) {
        let generation = self.pool.next_generation();
        let Some(image) = self.images.get_mut(&id) else {
            return;
        };
        let Some(buf) = image
            .anim
            .as_ref()
            .and_then(|a| a.frames.get(a.current()))
            .map(|f| Arc::clone(&f.buf))
        else {
            return;
        };
        if let Some(d) = Arc::get_mut(&mut image.data) {
            d.generation = generation;
            d.rgba = buf;
        } else {
            let (width, height) = (image.data.width, image.data.height);
            image.data = Arc::new(ImageData {
                id,
                generation,
                width,
                height,
                rgba: buf,
            });
        }
    }

    /// Counts a change that is neither an insertion nor a removal, so views built from the
    /// store rebuild.
    pub(crate) fn touch(&mut self) {
        self.bump();
    }

    /// Replaces the display keys of `key` (its layer stays); false when nothing changed.
    pub(crate) fn replace_geometry(&mut self, key: PlacementKey, g: Geometry) -> bool {
        let changed = self.index.set_geometry(key, g);
        if changed {
            self.bump();
        }
        changed
    }

    fn rerank(&mut self, id: ImageId, edit: impl FnOnce(&mut Image)) {
        let Some(image) = self.images.get_mut(&id) else {
            return;
        };
        let old = (image.rank, image.transmission, id);
        edit(image);
        image.rank = rank_of(image.placements, image.used, image.transient);
        let new = (image.rank, image.transmission, id);
        if old != new {
            self.evict_order.remove(&old);
            self.evict_order.insert(new);
        }
    }

    /// Stores a transmission under its id, replacing (and removing the placements of) an image
    /// with the same id, and evicting the oldest when the count cap is reached.
    pub fn add_image(
        &mut self,
        t: Transmitted,
        anchors: &mut dyn AnchorSink,
    ) -> Result<ImageId, KittyMessage> {
        let Some(id) = ImageId::new(t.ids.image_id) else {
            return Err(KittyMessage::NoSpace(NoSpaceWhat::ImageIds));
        };
        self.remove_image(id, anchors);
        let cap = usize::try_from(self.limits.images()).unwrap_or(usize::MAX);
        while self.images.len() >= cap {
            if self.evict_one(anchors).is_none() {
                return Err(KittyMessage::NoSpace(NoSpaceWhat::Memory));
            }
        }
        let transmission = self.tick();
        let held = t.pixels.lease_bytes();
        let data = Arc::new(ImageData {
            id,
            generation: self.pool.next_generation(),
            width: t.width,
            height: t.height,
            rgba: Arc::new(t.pixels),
        });
        let rank = rank_of(0, false, t.transient);
        self.images.insert(
            id,
            Image {
                data,
                number: t.ids.image_number,
                transient: t.transient,
                transmission,
                placements: 0,
                used: false,
                rank,
                anim: None,
            },
        );
        self.evict_order.insert((rank, transmission, id));
        if t.ids.image_number != 0 {
            self.by_number
                .insert((t.ids.image_number, transmission), id);
        }
        self.bytes = self.bytes.saturating_add(held);
        self.bump();
        Ok(id)
    }

    /// Adds a placement to the index and counts it on its image.
    pub fn insert_placement(&mut self, p: Placement) {
        let image = p.key.image;
        self.bytes = self.bytes.saturating_add(p.charge_bytes());
        self.index.insert(p);
        self.rerank(image, |img| {
            img.placements = img.placements.saturating_add(1);
            img.used = true;
        });
        self.bump();
    }

    /// Removes one placement (not its children), untracking its anchor; its charge is released
    /// when the returned value drops.
    pub fn remove_placement(
        &mut self,
        key: PlacementKey,
        anchors: &mut dyn AnchorSink,
    ) -> Option<Placement> {
        let p = self.index.remove(key)?;
        if let crate::graphics::placement::Anchored::Fixed { anchor } = p.anchored {
            anchors.untrack(anchor);
        }
        self.bytes = self.bytes.saturating_sub(p.charge_bytes());
        self.rerank(key.image, |img| {
            img.placements = img.placements.saturating_sub(1);
        });
        if self.recording {
            self.lost.insert(key.image);
        }
        self.bump();
        Some(p)
    }

    /// Removes a placement and everything below it, children first, without recursion.
    pub fn remove_subtree(&mut self, root: PlacementKey, anchors: &mut dyn AnchorSink) -> usize {
        let order = self.index.subtree(root);
        let count = order.len();
        for key in order.into_iter().rev() {
            self.remove_placement(key, anchors);
        }
        count
    }

    /// Removes an image and its placements (and their descendants).
    pub fn remove_image(&mut self, id: ImageId, anchors: &mut dyn AnchorSink) -> bool {
        if !self.images.contains_key(&id) {
            return false;
        }
        for key in self.index.keys_of(id) {
            self.remove_subtree(key, anchors);
        }
        let Some(image) = self.images.remove(&id) else {
            return false;
        };
        self.evict_order
            .remove(&(image.rank, image.transmission, id));
        if image.number != 0 {
            self.by_number.remove(&(image.number, image.transmission));
        }
        self.bytes = self.bytes.saturating_sub(image.held_bytes());
        self.anims.visible.remove(&id);
        self.bump();
        true
    }

    /// Frees the image the eviction order picks first (unplaced before placed, transient before
    /// unused before used, oldest first), skipping the pinned ones (at most three index entries
    /// are inspected: two pins and the victim). The bytes it accounted are
    /// freed when the last `Arc` of its pixels drops.
    pub fn evict_one(&mut self, anchors: &mut dyn AnchorSink) -> Option<u64> {
        let (mut seen, pins) = (0_u64, self.pins);
        let victim = self
            .evict_order
            .iter()
            .find(|entry| {
                seen = seen.saturating_add(1);
                !pins.contains(&Some(entry.2))
            })
            .map(|entry| entry.2);
        self.stats.evict_steps = self.stats.evict_steps.saturating_add(seen);
        let id = victim?;
        let before = self.bytes;
        self.remove_image(id, anchors);
        self.stats.evictions = self.stats.evictions.saturating_add(1);
        Some(before.saturating_sub(self.bytes))
    }

    /// What `evict_one` can free: everything but the pinned images (their pixels and their
    /// placements' charges). Slightly pessimistic when evicting an unpinned image would also
    /// remove a pinned image's relative placement; a refusal then is `Full`, never a wrong eviction.
    pub fn evictable_bytes(&self) -> u64 {
        let pinned = self
            .pins
            .iter()
            .flatten()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|id| self.images.get(id))
            .map(|img| {
                img.held_bytes()
                    .saturating_add(u64::from(img.placements).saturating_mul(256))
            })
            .fold(0_u64, u64::saturating_add);
        self.bytes.saturating_sub(pinned)
    }

    /// Removes every image that has no placement; returns how many.
    pub fn free_unplaced(&mut self, anchors: &mut dyn AnchorSink) -> usize {
        let ids: Vec<ImageId> = self
            .evict_order
            .iter()
            .take_while(|entry| entry.0 != Rank::Placed)
            .map(|entry| entry.2)
            .collect();
        ids.into_iter()
            .filter(|id| self.remove_image(*id, anchors))
            .count()
    }

    /// Starts collecting the images that lose a placement.
    pub fn start_recording(&mut self) {
        self.recording = true;
        self.lost.clear();
    }

    /// The images that lost a placement since `start_recording`.
    pub fn finish_recording(&mut self) -> BTreeSet<ImageId> {
        self.recording = false;
        std::mem::take(&mut self.lost)
    }
}
