//! Kitty images of one pane: one GL texture per `(image id, fingerprint)`, uploaded once,
//! freed when the snapshot no longer holds that image, drawn in libghostty's layers.
//!
//! Images and placements come from untrusted programs: an image the GPU cannot hold is
//! skipped (never fails the frame, never retried), and a frame draws at most
//! `MAX_PLACEMENTS` placements.

use std::collections::{HashMap, HashSet};

use tililix_vt::snapshot::{ImagePixels, KittyFrame, KittyPlacement};
use tililix_vt::PlacementLayer;

use super::placement_geometry;
use crate::gl::paint::Painter;
use crate::gl::textures::ImageTexture;
use crate::gl::Gl;
use crate::types::{FrameStats, GlError};

/// Placements drawn per frame, all layers together; later ones in the snapshot's order are
/// dropped. Bounds the draw calls a program can force on every frame.
pub(super) const MAX_PLACEMENTS: usize = 1024;

/// The pane's image textures, counted as `image_texture_bytes` (they live in GPU memory).
#[derive(Default)]
pub(super) struct ImageCache {
    textures: HashMap<(u32, u64), ImageTexture>,
    /// Images the GPU refused (too large, wrong byte count, upload error); not retried while
    /// the snapshot holds them.
    rejected: HashSet<(u32, u64)>,
}

/// The placements a frame considers: visible ones, at most `MAX_PLACEMENTS`.
fn drawable(kitty: &KittyFrame) -> impl Iterator<Item = &KittyPlacement> {
    kitty
        .placements
        .iter()
        .filter(|p| p.info.visible)
        .take(MAX_PLACEMENTS)
}

/// Whether `pixels` fits a texture of at most `max_side` texels a side and carries exactly
/// width × height × 4 bytes (checked arithmetic: dimensions are untrusted).
pub(super) fn uploadable(pixels: &ImagePixels, max_side: u32) -> bool {
    let (w, h) = (pixels.width, pixels.height);
    let expected = u64::from(w)
        .checked_mul(u64::from(h))
        .and_then(|n| n.checked_mul(4));
    w > 0
        && h > 0
        && w <= max_side
        && h <= max_side
        && expected == u64::try_from(pixels.rgba.len()).ok()
}

impl ImageCache {
    /// Frees textures whose image left the snapshot or changed fingerprint, then uploads the
    /// images of drawable placements that have none. An image the GPU cannot take is skipped
    /// and remembered, so it costs one attempt, not one per frame.
    pub(super) fn sync(
        &mut self,
        gl: &Gl,
        kitty: &KittyFrame,
        stats: &mut FrameStats,
    ) -> Result<(), GlError> {
        let held =
            |&(id, fp): &(u32, u64)| kitty.images.get(&id).is_some_and(|p| p.fingerprint == fp);
        let stale: Vec<(u32, u64)> = self.textures.keys().filter(|k| !held(k)).copied().collect();
        for key in stale {
            if let Some(texture) = self.textures.remove(&key) {
                texture.delete(gl);
            }
        }
        self.rejected.retain(held);
        let max_side = gl.caps().max_texture_size;
        for placement in drawable(kitty) {
            let Some(pixels) = kitty.images.get(&placement.info.image_id) else {
                continue;
            };
            let key = (pixels.id, pixels.fingerprint);
            if self.textures.contains_key(&key) || self.rejected.contains(&key) {
                continue;
            }
            if !uploadable(pixels, max_side) {
                log::debug!(
                    "Kitty image {} ({}x{}) does not fit a {max_side} px texture; skipped",
                    pixels.id,
                    pixels.width,
                    pixels.height
                );
                self.rejected.insert(key);
                continue;
            }
            match ImageTexture::upload(gl, pixels) {
                Ok(texture) => {
                    stats.texture_allocations += 1;
                    stats.texture_bytes_allocated += texture.bytes();
                    stats.upload_image_bytes += texture.bytes();
                    self.textures.insert(key, texture);
                }
                Err(e) => {
                    log::debug!("Kitty image {} not uploaded: {e}", pixels.id);
                    self.rejected.insert(key);
                }
            }
        }
        Ok(())
    }

    /// One draw call per drawable placement of `layer` with an uploaded image, in the
    /// snapshot's order, each cropped to the `grid_px` rectangle (device px).
    pub(super) fn draw(
        &self,
        painter: &mut Painter<'_>,
        kitty: &KittyFrame,
        layer: PlacementLayer,
        cell_px: (u32, u32),
        grid_px: (u32, u32),
    ) {
        for placement in drawable(kitty).filter(|p| p.layer == layer) {
            let Some(pixels) = kitty.images.get(&placement.info.image_id) else {
                continue;
            };
            let Some(texture) = self.textures.get(&(pixels.id, pixels.fingerprint)) else {
                continue;
            };
            if let Some(instance) = placement_geometry(&placement.info, cell_px, grid_px) {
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
        self.rejected.clear();
    }

    /// Drops every texture without a GL call (context lost).
    pub(super) fn forget(&mut self) {
        self.textures.clear();
        self.rejected.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, bytes: usize) -> ImagePixels {
        ImagePixels {
            id: 1,
            fingerprint: 1,
            width,
            height,
            rgba: vec![0; bytes].into_boxed_slice(),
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
}
