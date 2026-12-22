//! Kitty images of one pane: one GL texture per image id, created once, rewritten in place
//! when a new generation has the same size, reallocated when it does not, freed when the draw list no longer holds
//! the image, drawn in the engine's layers.
//!
//! Images and placements come from untrusted programs: an image the GPU cannot hold is
//! skipped (never fails the frame, never retried for that generation), and a frame draws at
//! most `MAX_PLACEMENTS` entries.

use std::collections::{BTreeMap, HashMap, HashSet};

use std::sync::Arc;

use tililix_engine::graphics::display::geometry::Layer;
use tililix_engine::graphics::resolve::{KittyFrame, ResolvedPlacement, MAX_DRAWN_PLACEMENTS};
use tililix_engine::graphics::store::ImageData;

use super::placement_geometry;
use crate::gl::paint::Painter;
use crate::gl::textures::ImageTexture;
use crate::gl::Gl;
use crate::types::{FrameStats, GlError};

/// Placements drawn per frame, all layers together (the engine already keeps only this many).
pub(super) const MAX_PLACEMENTS: usize = MAX_DRAWN_PLACEMENTS;

/// The placements a frame draws, in draw order.
fn drawable(kitty: &KittyFrame) -> impl Iterator<Item = &ResolvedPlacement> {
    kitty.placements.iter().take(MAX_PLACEMENTS)
}

/// Whether `image` fits a texture of at most `max_side` texels a side and carries exactly
/// width × height × 4 bytes (checked arithmetic: dimensions are untrusted).
pub(super) fn uploadable(image: &ImageData, max_side: u32) -> bool {
    let (w, h) = (image.width, image.height);
    let expected = u64::from(w)
        .checked_mul(u64::from(h))
        .and_then(|n| n.checked_mul(4));
    w > 0
        && h > 0
        && w <= max_side
        && h <= max_side
        && expected == u64::try_from(image.rgba.bytes.len()).ok()
}

/// The image `id` of a draw list.
fn find_image(images: &[Arc<ImageData>], id: u32) -> Option<&Arc<ImageData>> {
    images.iter().find(|i| i.id.get() == id)
}

/// What a live texture holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slot {
    generation: u64,
    size: (u32, u32),
}

/// An image the frame shows and whether the GPU can take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Want {
    id: u32,
    generation: u64,
    size: (u32, u32),
    fits: bool,
}

/// One change to the texture set, in the order it must happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Delete the image's texture.
    Free { id: u32 },
    /// Drop the memo of a refused image that left the frame.
    Forget { id: u32 },
    /// Rewrite the texture in place: same size, new generation.
    Update {
        id: u32,
        generation: u64,
        size: (u32, u32),
    },
    /// First texture of an image.
    Create {
        id: u32,
        generation: u64,
        size: (u32, u32),
    },
    /// Replace the texture with one of the new generation's size.
    Reallocate {
        id: u32,
        generation: u64,
        size: (u32, u32),
    },
    /// Remember that the GPU refused this generation.
    Reject { id: u32, generation: u64 },
}

/// The bookkeeping of the texture set, kept apart from GL so that it can be tested.
#[derive(Debug, Default)]
struct Book {
    slots: BTreeMap<u32, Slot>,
    /// Refused images, by the generation that was refused.
    rejected: BTreeMap<u32, u64>,
}

impl Book {
    fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.rejected.is_empty()
    }

    /// The steps that make the textures match `wanted` (distinct ids). Planning the same
    /// frame again after committing the steps yields nothing.
    fn plan(&self, wanted: &[Want]) -> Vec<Step> {
        let live: HashSet<u32> = wanted.iter().map(|w| w.id).collect();
        let mut steps: Vec<Step> = self
            .slots
            .keys()
            .filter(|id| !live.contains(id))
            .map(|&id| Step::Free { id })
            .collect();
        steps.extend(
            self.rejected
                .keys()
                .filter(|id| !live.contains(id))
                .map(|&id| Step::Forget { id }),
        );
        for w in wanted {
            let (id, generation, size) = (w.id, w.generation, w.size);
            match self.slots.get(&id) {
                Some(slot) if slot.generation == generation => {}
                Some(slot) if w.fits && slot.size == size => steps.push(Step::Update {
                    id,
                    generation,
                    size,
                }),
                Some(_) if w.fits => steps.push(Step::Reallocate {
                    id,
                    generation,
                    size,
                }),
                Some(_) => {
                    steps.push(Step::Free { id });
                    steps.push(Step::Reject { id, generation });
                }
                None if self.rejected.get(&id) == Some(&generation) => {}
                None if w.fits => steps.push(Step::Create {
                    id,
                    generation,
                    size,
                }),
                None => steps.push(Step::Reject { id, generation }),
            }
        }
        steps
    }

    /// Records that `step` happened.
    fn commit(&mut self, step: Step) {
        match step {
            Step::Free { id } => {
                self.slots.remove(&id);
            }
            Step::Forget { id } => {
                self.rejected.remove(&id);
            }
            Step::Create {
                id,
                generation,
                size,
            }
            | Step::Update {
                id,
                generation,
                size,
            }
            | Step::Reallocate {
                id,
                generation,
                size,
            } => {
                self.slots.insert(id, Slot { generation, size });
                self.rejected.remove(&id);
            }
            Step::Reject { id, generation } => {
                self.rejected.insert(id, generation);
            }
        }
    }
}

/// The `(generation, size)` of each image the last sync saw, to recognise a frame that
/// shows the same set again without planning anything.
#[derive(Debug, Default)]
struct Synced(HashMap<u32, (u64, (u32, u32))>);

impl Synced {
    /// Whether `images` is a non-empty set exactly equal to the remembered one
    /// (order-independent, no allocation). An empty set never matches: it must still free
    /// the textures of the images that left.
    fn matches(&self, images: &[Arc<ImageData>]) -> bool {
        !images.is_empty()
            && self.0.len() == images.len()
            && images
                .iter()
                .all(|p| self.0.get(&p.id.get()) == Some(&(p.generation, (p.width, p.height))))
    }

    /// Remembers `images`, reusing the map's storage.
    fn record(&mut self, images: &[Arc<ImageData>]) {
        self.0.clear();
        self.0.extend(
            images
                .iter()
                .map(|p| (p.id.get(), (p.generation, (p.width, p.height)))),
        );
    }
}

/// The pane's image textures, counted as `image_texture_bytes` (they live in GPU memory).
#[derive(Default)]
pub(super) struct ImageCache {
    book: Book,
    textures: HashMap<u32, ImageTexture>,
    /// What the last completed sync matched; empty after `clear` and `forget`, so the next
    /// frame replans.
    synced: Synced,
}

impl ImageCache {
    /// Makes the textures match the snapshot's images: frees those that left, creates or
    /// replaces those with a new generation. An image the GPU cannot take is skipped and
    /// remembered, so it costs one attempt per generation, not one per frame.
    pub(super) fn sync(
        &mut self,
        gl: &Gl,
        kitty: &KittyFrame,
        stats: &mut FrameStats,
    ) -> Result<(), GlError> {
        if self.book.is_empty() && kitty.images.is_empty() {
            return Ok(());
        }
        if self.synced.matches(&kitty.images) {
            stats.image_syncs_skipped += 1;
            return Ok(());
        }
        let max_side = gl.caps().max_texture_size;
        let wanted: Vec<Want> = kitty
            .images
            .iter()
            .map(|p| Want {
                id: p.id.get(),
                generation: p.generation,
                size: (p.width, p.height),
                fits: uploadable(p, max_side),
            })
            .collect();
        for step in self.book.plan(&wanted) {
            match step {
                Step::Free { id } => {
                    if let Some(texture) = self.textures.remove(&id) {
                        texture.delete(gl);
                    }
                }
                Step::Forget { .. } => {}
                Step::Reject { id, .. } => {
                    log::debug!("Kitty image {id} does not fit a {max_side} px texture; skipped");
                }
                Step::Update { id, generation, .. } => {
                    let (Some(texture), Some(pixels)) =
                        (self.textures.get_mut(&id), find_image(&kitty.images, id))
                    else {
                        continue;
                    };
                    match texture.update(gl, pixels.width, pixels.height, &pixels.rgba.bytes) {
                        Ok(()) => stats.upload_image_bytes += texture.bytes(),
                        Err(e) => {
                            log::debug!("Kitty image {id} not updated: {e}");
                            if let Some(texture) = self.textures.remove(&id) {
                                texture.delete(gl);
                            }
                            self.book.commit(Step::Free { id });
                            self.book.commit(Step::Reject { id, generation });
                            continue;
                        }
                    }
                }
                Step::Create { id, generation, .. } | Step::Reallocate { id, generation, .. } => {
                    if let Some(old) = self.textures.remove(&id) {
                        old.delete(gl);
                    }
                    let Some(pixels) = find_image(&kitty.images, id) else {
                        continue;
                    };
                    match ImageTexture::upload(gl, pixels.width, pixels.height, &pixels.rgba.bytes)
                    {
                        Ok(texture) => {
                            stats.texture_allocations += 1;
                            stats.texture_bytes_allocated += texture.bytes();
                            stats.upload_image_bytes += texture.bytes();
                            self.textures.insert(id, texture);
                        }
                        Err(e) => {
                            log::debug!("Kitty image {id} not uploaded: {e}");
                            self.book.commit(Step::Free { id });
                            self.book.commit(Step::Reject { id, generation });
                            continue;
                        }
                    }
                }
            }
            self.book.commit(step);
        }
        self.synced.record(&kitty.images);
        Ok(())
    }

    /// One draw call per drawable placement of `layer` with an uploaded image, in draw order,
    /// each cropped to the `grid_px` rectangle (device px).
    pub(super) fn draw(
        &self,
        painter: &mut Painter<'_>,
        kitty: &KittyFrame,
        layer: Layer,
        cell_px: (u32, u32),
        grid_px: (u32, u32),
    ) {
        for entry in drawable(kitty).filter(|e| e.layer == layer) {
            let Some(texture) = self.textures.get(&entry.key.image.get()) else {
                continue;
            };
            if let Some(instance) = placement_geometry(*entry, cell_px, grid_px) {
                painter.image(texture, &instance);
            }
        }
    }

    /// GPU bytes of the cached textures.
    pub(super) fn bytes(&self) -> u64 {
        self.textures.values().map(ImageTexture::bytes).sum()
    }

    /// Deletes every texture (hidden or destroyed pane).
    pub(super) fn clear(&mut self, gl: &Gl) {
        self.textures.drain().for_each(|(_, t)| t.delete(gl));
        self.book = Book::default();
        self.synced.0.clear();
    }

    /// Drops every texture without a GL call (context lost).
    pub(super) fn forget(&mut self) {
        self.textures.clear();
        self.book = Book::default();
        self.synced.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::{BTreeMap, HashMap};
    use tililix_engine::graphics::budget::PixelBuf;
    use tililix_engine::graphics::display::geometry::Src;
    use tililix_engine::graphics::placement::{ImageId, PlacementKey};
    use tililix_engine::graphics::request::test_lease;
    use tililix_engine::graphics::resolve::Kind;

    fn image(width: u32, height: u32, bytes: usize) -> ImageData {
        ImageData {
            id: ImageId::MIN,
            generation: 1,
            width,
            height,
            rgba: Arc::new(
                PixelBuf::new(vec![0; bytes].into_boxed_slice(), test_lease(bytes as u64))
                    .expect("paid"),
            ),
        }
    }

    #[test]
    fn an_image_within_the_texture_limit_with_its_bytes_is_uploadable() {
        assert!(uploadable(&image(3, 2, 24), 4));
        assert!(uploadable(&image(4, 4, 64), 4));
    }

    #[test]
    fn an_image_past_the_texture_limit_is_refused() {
        assert!(!uploadable(&image(5, 1, 20), 4));
        assert!(!uploadable(&image(1, 5, 20), 4));
    }

    #[test]
    fn empty_or_mismatched_images_are_refused() {
        assert!(!uploadable(&image(0, 2, 0), 4));
        assert!(!uploadable(&image(2, 0, 0), 4));
        assert!(!uploadable(&image(2, 2, 15), 4));
        assert!(!uploadable(&image(2, 2, 17), 4));
    }

    #[test]
    fn huge_dimensions_do_not_overflow() {
        assert!(!uploadable(&image(u32::MAX, u32::MAX, 4), u32::MAX));
        assert!(!uploadable(&image(u32::MAX, 1, 0), u32::MAX));
    }

    fn want(id: u32, generation: u64, size: (u32, u32), fits: bool) -> Want {
        Want {
            id,
            generation,
            size,
            fits,
        }
    }

    fn run(book: &mut Book, wanted: &[Want]) -> Vec<Step> {
        let steps = book.plan(wanted);
        steps.iter().for_each(|&s| book.commit(s));
        steps
    }

    #[test]
    fn a_new_image_is_created_once() {
        let mut book = Book::default();
        let w = [want(1, 5, (2, 2), true)];
        assert_eq!(
            run(&mut book, &w),
            vec![Step::Create {
                id: 1,
                generation: 5,
                size: (2, 2)
            }]
        );
        assert!(
            run(&mut book, &w).is_empty(),
            "same generation: nothing to do"
        );
    }

    #[test]
    fn a_dropped_image_frees_its_texture() {
        let mut book = Book::default();
        run(
            &mut book,
            &[want(1, 5, (2, 2), true), want(2, 1, (1, 1), true)],
        );
        assert_eq!(
            run(&mut book, &[want(2, 1, (1, 1), true)]),
            vec![Step::Free { id: 1 }]
        );
    }

    #[test]
    fn a_new_generation_of_the_same_size_updates_in_place() {
        let mut book = Book::default();
        run(&mut book, &[want(1, 5, (2, 2), true)]);
        assert_eq!(
            run(&mut book, &[want(1, 6, (2, 2), true)]),
            vec![Step::Update {
                id: 1,
                generation: 6,
                size: (2, 2)
            }]
        );
    }

    #[test]
    fn a_new_size_reallocates() {
        let mut book = Book::default();
        run(&mut book, &[want(1, 5, (2, 2), true)]);
        assert_eq!(
            run(&mut book, &[want(1, 6, (3, 2), true)]),
            vec![Step::Reallocate {
                id: 1,
                generation: 6,
                size: (3, 2)
            }]
        );
    }

    #[test]
    fn an_image_that_left_the_frame_is_freed() {
        let mut book = Book::default();
        run(
            &mut book,
            &[want(1, 5, (2, 2), true), want(2, 1, (1, 1), true)],
        );
        assert_eq!(
            run(&mut book, &[want(2, 1, (1, 1), true)]),
            vec![Step::Free { id: 1 }]
        );
    }

    #[test]
    fn a_refused_image_is_tried_once_per_generation() {
        let mut book = Book::default();
        let big = [want(1, 5, (9, 9), false)];
        assert_eq!(
            run(&mut book, &big),
            vec![Step::Reject {
                id: 1,
                generation: 5
            }]
        );
        assert!(run(&mut book, &big).is_empty());
        assert_eq!(
            run(&mut book, &[want(1, 6, (2, 2), true)]),
            vec![Step::Create {
                id: 1,
                generation: 6,
                size: (2, 2)
            }],
            "a new generation is retried"
        );
        assert_eq!(run(&mut book, &[]), vec![Step::Free { id: 1 }]);
    }

    #[test]
    fn a_refused_image_that_left_is_forgotten() {
        let mut book = Book::default();
        run(&mut book, &[want(1, 5, (9, 9), false)]);
        assert_eq!(run(&mut book, &[]), vec![Step::Forget { id: 1 }]);
    }

    #[test]
    fn a_texture_that_no_longer_fits_is_freed_and_refused() {
        let mut book = Book::default();
        run(&mut book, &[want(1, 5, (2, 2), true)]);
        assert_eq!(
            run(&mut book, &[want(1, 6, (9, 9), false)]),
            vec![
                Step::Free { id: 1 },
                Step::Reject {
                    id: 1,
                    generation: 6
                }
            ]
        );
    }

    #[test]
    fn the_draw_cap_applies_to_the_frame_entries() {
        let entry = |n: u32| ResolvedPlacement {
            key: PlacementKey::first(ImageId::new(n + 1).expect("non-zero")),
            kind: Kind::Fixed,
            layer: Layer::AboveText,
            z: 0,
            view_row: 0,
            view_col: 0,
            cols: 1,
            rows: 1,
            offset_x: 0,
            offset_y: 0,
            source: Src {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            },
            dest_w: 1,
            dest_h: 1,
        };
        let mut kitty = KittyFrame::empty(tililix_engine::storage::ScreenKey::Primary);
        kitty.placements = (0..MAX_PLACEMENTS as u32 + 10).map(entry).collect();
        assert_eq!(drawable(&kitty).count(), MAX_PLACEMENTS);
    }

    #[test]
    fn placements_come_out_in_engine_order() {
        let at = |col: i32| ResolvedPlacement {
            key: PlacementKey::first(ImageId::MIN),
            kind: Kind::Fixed,
            layer: Layer::BelowText,
            z: 0,
            view_row: 0,
            view_col: col,
            cols: 1,
            rows: 1,
            offset_x: 0,
            offset_y: 0,
            source: Src {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            },
            dest_w: 1,
            dest_h: 1,
        };
        let mut kitty = KittyFrame::empty(tililix_engine::storage::ScreenKey::Primary);
        kitty.placements = vec![at(5), at(1), at(9)];
        let cols: Vec<i32> = drawable(&kitty).map(|p| p.view_col).collect();
        assert_eq!(cols, [5, 1, 9], "the renderer never reorders the draw list");
    }

    #[test]
    fn a_zero_sized_image_is_skipped() {
        assert!(!uploadable(&image(0, 0, 0), 4096));
    }

    #[test]
    fn the_synced_set_is_keyed_on_the_generation() {
        let a = Arc::new(image(2, 2, 16));
        let mut synced = Synced::default();
        synced.record(std::slice::from_ref(&a));
        assert!(synced.matches(std::slice::from_ref(&a)));
        let newer = Arc::new(ImageData {
            generation: 2,
            ..image(2, 2, 16)
        });
        assert!(
            !synced.matches(std::slice::from_ref(&newer)),
            "the same id at another generation must be uploaded again"
        );
    }

    proptest! {
        /// After any sequence of frames the live textures are exactly the fitting images of
        /// the last frame, one per id and at their current generation; created minus freed
        /// equals what lives; syncing the same frame again does nothing.
        #[test]
        fn at_most_one_texture_per_image_id(
            frames in prop::collection::vec(
                prop::collection::btree_map(0u32..6, 1u64..5, 0..6),
                1..12,
            )
        ) {
            // As in production, size and fit are properties of an image generation: derived
            // from (id, generation), so a generation never changes size by itself.
            let props = |id: u32, g: u64| ((1 + ((id as u64 + g) % 3) as u32, 1 + ((id as u64 * g) % 2) as u32), !(id as u64 + g).is_multiple_of(5));
            let mut book = Book::default();
            let mut live: HashMap<u32, (u64, (u32, u32))> = HashMap::new();
            let (mut created, mut freed) = (0u64, 0u64);
            for frame in frames {
                let wanted: Vec<Want> = frame
                    .iter()
                    .map(|(&id, &g)| {
                        let (size, fits) = props(id, g);
                        want(id, g, size, fits)
                    })
                    .collect();
                for step in book.plan(&wanted) {
                    match step {
                        Step::Free { id } => {
                            prop_assert!(live.remove(&id).is_some(), "freed a texture that was not there");
                            freed += 1;
                        }
                        Step::Forget { .. } | Step::Reject { .. } => {}
                        Step::Create { id, generation, size } => {
                            prop_assert!(live.insert(id, (generation, size)).is_none(), "second texture for image {id}");
                            created += 1;
                        }
                        Step::Update { id, generation, size } => {
                            let was = live.insert(id, (generation, size));
                            prop_assert_eq!(was.map(|(_, s)| s), Some(size), "update keeps the size");
                        }
                        Step::Reallocate { id, generation, size } => {
                            prop_assert!(live.insert(id, (generation, size)).is_some());
                            created += 1;
                            freed += 1;
                        }
                    }
                    book.commit(step);
                }
                let expected: BTreeMap<u32, (u64, (u32, u32))> = wanted
                    .iter()
                    .filter(|w| w.fits)
                    .map(|w| (w.id, (w.generation, w.size)))
                    .collect();
                let held: BTreeMap<u32, (u64, (u32, u32))> = live.iter().map(|(&k, &v)| (k, v)).collect();
                prop_assert_eq!(held, expected);
                prop_assert_eq!(created - freed, live.len() as u64);
                prop_assert!(book.plan(&wanted).is_empty());
            }
        }
    }
}
