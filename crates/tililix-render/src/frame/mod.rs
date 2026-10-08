//! Per-pane frame building behind `FrameRenderer`: colours, per-row state and the draw order
//! over a `Snapshot`.

pub use crate::types::{FrameParams, FrameStats, RenderError, RenderedFrame};

use std::marker::PhantomData;

use tililix_vt::snapshot::Snapshot;

use crate::font::registry::GridHandle;
use crate::font::system::FontSystem;
use crate::gl::instances::ImageInstance;
use crate::gl::targets::PresentTexture;
use crate::gl::Gl;
use crate::types::{FenceHandle, GlError, PaneMemory, TargetId, UnfocusedEffects};

/// One pane's GL objects and per-row CPU state behind a swappable seam. Owner thread; the
/// context is current for every call.
pub trait FrameRenderer {
    /// Rebuilds rows in `rows_changed_since(seen)`, rows the cursor entered or left, and all
    /// rows on an epoch, metrics, default-colour, background, feature, ligature or size
    /// change or after `hide`/`context_lost`. Restarts once if the atlas resets mid-frame.
    fn render(
        &mut self,
        gl: &Gl,
        fonts: &mut FontSystem,
        grid: &GridHandle,
        snapshot: &Snapshot,
        params: &FrameParams,
    ) -> Result<RenderedFrame, RenderError>;
    /// GDK released `target`: back to the pool (deleted if its size is stale); `fence` deleted.
    fn reclaim(&mut self, gl: &Gl, target: TargetId, fence: FenceHandle);
    /// Hidden: frees the scene target, pool textures not lent to GDK except `keep`, row
    /// state, instance buffers and Kitty textures. The shared atlas is untouched.
    fn hide(&mut self, gl: &Gl, keep: Option<TargetId>);
    /// The context is gone: forget every GL handle without a GL call; the next render recreates.
    fn context_lost(&mut self);
    /// Pane disposed: deletes everything except the presentation textures still lent to
    /// GDK, which it returns; the caller deletes each when GDK releases it.
    fn destroy(&mut self, gl: &Gl) -> Vec<PresentTexture>;
    /// What the pane holds now.
    fn memory(&self) -> PaneMemory;
}

/// The GL frame renderer of one pane. Owner thread only.
pub struct Renderer {
    _not_send: PhantomData<*const ()>,
}

impl Renderer {
    /// Holds no GL object until the first `render`. Not implemented yet: returns an empty renderer.
    pub fn new() -> Self {
        Self {
            _not_send: PhantomData,
        }
    }
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

/// Not implemented yet: `render` returns `GlError::Other`, `reclaim` drops the fence handle by value,
/// `hide` and `context_lost` do nothing, `destroy` returns no texture, `memory` is zero.
impl FrameRenderer for Renderer {
    fn render(
        &mut self,
        _gl: &Gl,
        _fonts: &mut FontSystem,
        _grid: &GridHandle,
        _snapshot: &Snapshot,
        _params: &FrameParams,
    ) -> Result<RenderedFrame, RenderError> {
        Err(RenderError::Gl(GlError::Other(
            "not implemented yet".into(),
        )))
    }

    fn reclaim(&mut self, _gl: &Gl, _target: TargetId, _fence: FenceHandle) {}

    fn hide(&mut self, _gl: &Gl, _keep: Option<TargetId>) {}

    fn context_lost(&mut self) {}

    fn destroy(&mut self, _gl: &Gl) -> Vec<PresentTexture> {
        Vec::new()
    }

    fn memory(&self) -> PaneMemory {
        PaneMemory::default()
    }
}

/// Desaturates toward WCAG luminance gray, then lowers alpha; `redacted` when the opacity
/// falls below 0.2 (draw a block instead of text). Not implemented yet: returns the colour
/// unchanged and not redacted.
pub fn apply_unfocused_effects(
    rgb: [f32; 3],
    alpha: f32,
    _fx: UnfocusedEffects,
) -> ([f32; 3], f32, bool) {
    (rgb, alpha, false)
}

/// Placement geometry in device px; None when it cannot be drawn (zero or non-finite
/// sizes). Not implemented yet: returns `None`.
pub fn placement_geometry(
    _info: &tililix_vt::PlacementRenderInfo,
    _cell_px: (u32, u32),
) -> Option<ImageInstance> {
    None
}
