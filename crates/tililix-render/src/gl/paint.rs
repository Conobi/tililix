//! One frame's draw sequence into the scene target and the final pass into a presentation
//! texture.

use std::convert::Infallible;
use std::marker::PhantomData;
use std::ops::Range;

use super::buffers::InstanceBuffer;
use super::instances::{BgInstance, GlyphInstance, ImageInstance};
use super::targets::{PresentTexture, SceneTarget};
use super::textures::ImageTexture;
use super::Gl;
use crate::types::{FenceHandle, GlError, GridId, SrgbAlpha};

/// Per-frame constants of every program.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameUniforms {
    pub viewport_px: (u32, u32),
    /// Device px of cell (0, 0)'s top-left: (0, top_inset_px).
    pub grid_origin_px: (i32, i32),
    pub cell_px: (u32, u32),
    pub grid: GridId,
}

/// Draw calls issued and, where a timer query exists, the frame's GPU time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PaintStats {
    pub draw_calls: u32,
    pub gpu_time_ns: Option<u64>,
}

/// One frame's draw sequence into a scene target; each method is at most one draw call.
/// Not implemented yet: no value of this type can exist.
pub struct Painter<'g> {
    never: Infallible,
    _gl: PhantomData<&'g Gl>,
}

impl<'g> Painter<'g> {
    /// Binds the scene FBO and clears the whole viewport to `clear`.
    /// Not implemented yet: returns `GlError::Other`.
    pub fn begin(
        _gl: &'g Gl,
        _scene: &SceneTarget,
        _uniforms: &FrameUniforms,
        _clear: SrgbAlpha,
    ) -> Result<Self, GlError> {
        Err(GlError::Other("not implemented yet".into()))
    }

    /// Cell background runs.
    pub fn backgrounds(&mut self, _buf: &InstanceBuffer<BgInstance>) {
        match self.never {}
    }

    /// Atlas glyphs (R8 with luminance correction against each instance's `bg`, RGBA
    /// without) and SOLID quads over `range`; both atlases of `uniforms.grid` bound.
    pub fn glyphs(&mut self, _buf: &InstanceBuffer<GlyphInstance>, _range: Range<u32>) {
        match self.never {}
    }

    /// One Kitty placement.
    pub fn image(&mut self, _tex: &ImageTexture, _inst: &ImageInstance) {
        match self.never {}
    }

    /// Final pass (future custom-shader insertion point): un-premultiply, sRGB encode,
    /// re-premultiply, y-flip into `out`, then a fence.
    pub fn finish(self, _out: &PresentTexture) -> Result<(FenceHandle, PaintStats), GlError> {
        match self.never {}
    }
}
