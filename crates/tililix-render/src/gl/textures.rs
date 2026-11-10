//! GL textures fed from CPU data: the shared glyph atlases (full or dirty-rect sync) and Kitty
//! images. Owner thread; the context must be current.

use std::marker::PhantomData;

use tililix_vt::snapshot::ImagePixels;

use crate::ffi::epoxy_gl::RawGl;
use crate::types::{AtlasFormat, AtlasView, GlError};

use super::targets::check_size;
use super::Gl;

/// One Kitty image (RGBA8 straight; premultiplied in the shader after linearisation).
pub struct ImageTexture {
    texture: glow::NativeTexture,
    size: (u32, u32),
    _not_send: PhantomData<*const ()>,
}

impl ImageTexture {
    /// Uploads `pixels` once, linear-filtered (placements may scale it); its byte count must be
    /// width × height × 4.
    pub fn upload(gl: &Gl, pixels: &ImagePixels) -> Result<Self, GlError> {
        let size = (pixels.width, pixels.height);
        check_size(gl, "Kitty image", size)?;
        let expected = u64::from(size.0) * u64::from(size.1) * 4;
        if pixels.rgba.len() as u64 != expected {
            return Err(GlError::Other(format!(
                "Kitty image {} has {} bytes, {expected} expected",
                pixels.id,
                pixels.rgba.len()
            )));
        }
        let texture = gl.raw().texture_new(
            glow::RGBA8,
            glow::RGBA,
            size,
            glow::LINEAR,
            Some(&pixels.rgba[..]),
        )?;
        Ok(Self {
            texture,
            size,
            _not_send: PhantomData,
        })
    }

    /// Rewrites the texels with `pixels` of the same width and height, in place
    /// (`glTexSubImage2D`): no allocation, and GL orders the write after draws already issued
    /// that sample this texture, so a frame still in flight is not torn.
    pub fn update(&mut self, gl: &Gl, pixels: &ImagePixels) -> Result<(), GlError> {
        let size = (pixels.width, pixels.height);
        if size != self.size {
            return Err(GlError::Other(format!(
                "Kitty image {} is {}x{}, its texture {}x{}",
                pixels.id, size.0, size.1, self.size.0, self.size.1
            )));
        }
        let expected = u64::from(size.0) * u64::from(size.1) * 4;
        if pixels.rgba.len() as u64 != expected {
            return Err(GlError::Other(format!(
                "Kitty image {} has {} bytes, {expected} expected",
                pixels.id,
                pixels.rgba.len()
            )));
        }
        gl.raw().texture_upload_rect(
            self.texture,
            glow::RGBA,
            size.0,
            (0, 0, size.0, size.1),
            &pixels.rgba,
        )
    }

    /// GPU bytes held (4 per pixel); feeds `image_texture_bytes`.
    pub fn bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * 4
    }

    /// Frees the texture; the context must be current.
    pub fn delete(self, gl: &Gl) {
        gl.raw().texture_delete(self.texture);
    }

    /// The texture the image program samples.
    pub(crate) fn texture(&self) -> glow::NativeTexture {
        self.texture
    }

    /// Texels.
    pub(crate) fn size_px(&self) -> (u32, u32) {
        self.size
    }
}

/// One atlas's GL texture and the CPU state it was last synced from.
pub(crate) struct AtlasTexture {
    texture: glow::NativeTexture,
    side: u32,
    epoch: u32,
    modified: u64,
}

impl AtlasTexture {
    /// The texture the glyph program samples.
    pub(crate) fn texture(&self) -> glow::NativeTexture {
        self.texture
    }
}

/// The R8 and RGBA textures of one registry entry; either is None until first synced.
#[derive(Default)]
pub(crate) struct AtlasPair {
    pub(crate) r8: Option<AtlasTexture>,
    pub(crate) rgba: Option<AtlasTexture>,
}

impl AtlasPair {
    /// Deletes both textures.
    pub(crate) fn delete(self, raw: &RawGl) {
        for held in [self.r8, self.rgba].into_iter().flatten() {
            raw.texture_delete(held.texture);
        }
    }
}

/// `Gl::sync_atlas` for one slot: validates the whole view first (side, buffer length, every
/// dirty rect), then uploads nothing (`modified` unchanged), the dirty rects, or everything
/// (no texture, other side, other epoch). Returns uploaded bytes.
pub(crate) fn sync_atlas_texture(
    raw: &RawGl,
    max_side: u32,
    slot: &mut Option<AtlasTexture>,
    view: &AtlasView<'_>,
) -> Result<u64, GlError> {
    let (internal, format) = match view.format {
        AtlasFormat::R8 => (glow::R8, glow::RED),
        AtlasFormat::Rgba8 => (glow::RGBA8, glow::RGBA),
    };
    let bpp = view.format.bytes_per_pixel() as u64;
    let side = view.side;
    if side == 0 || side > max_side {
        return Err(GlError::Other(format!(
            "atlas side {side} outside 1..={max_side}"
        )));
    }
    let full = u64::from(side) * u64::from(side) * bpp;
    if view.pixels.len() as u64 != full {
        return Err(GlError::Other(format!(
            "atlas of side {side} has {} bytes, {full} expected",
            view.pixels.len()
        )));
    }
    if let Some(rect) = view
        .dirty
        .iter()
        .find(|r| u32::from(r.x) + u32::from(r.w) > side || u32::from(r.y) + u32::from(r.h) > side)
    {
        return Err(GlError::Other(format!(
            "dirty rect {rect:?} outside the {side}x{side} atlas"
        )));
    }
    match slot {
        Some(held) if held.side == side && held.epoch == view.epoch => {
            if held.modified == view.modified {
                return Ok(0);
            }
            let mut bytes = 0;
            for rect in view.dirty {
                let area = (rect.x.into(), rect.y.into(), rect.w.into(), rect.h.into());
                raw.texture_upload_rect(held.texture, format, side, area, view.pixels)?;
                bytes += u64::from(rect.w) * u64::from(rect.h) * bpp;
            }
            held.modified = view.modified;
            Ok(bytes)
        }
        _ => {
            if let Some(stale) = slot.take() {
                raw.texture_delete(stale.texture);
            }
            let texture = raw.texture_new(
                internal,
                format,
                (side, side),
                glow::NEAREST,
                Some(view.pixels),
            )?;
            *slot = Some(AtlasTexture {
                texture,
                side,
                epoch: view.epoch,
                modified: view.modified,
            });
            Ok(full)
        }
    }
}
