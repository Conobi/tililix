//! Letter moves and warps of a shader stack frame: the shift sums, the glyph shift, the warp
//! passes and the moved-cursor fix-up. Neutral for now: nothing moves, no target is made and
//! every hook draws nothing, so frames are exactly those without moves.
#![expect(
    dead_code,
    reason = "the letter-move passes read these once they are drawn"
)]

use tililix_vt::snapshot::Snapshot;

use crate::gl::Gl;
use crate::shader::tililix::TililixFunction;
use crate::shader::uniforms::ShaderUniforms;
use crate::types::{FrameStats, GlError, SlotId};

/// What the move hooks of one frame read.
pub(crate) struct MoveFrame<'a> {
    /// The cell area, device px.
    pub(crate) cell_area: (u32, u32),
    /// Slots of the steps with `moveLetter`, list order.
    pub(crate) letters: &'a [SlotId],
    /// Slots of the steps with `warp`, list order.
    pub(crate) warps: &'a [SlotId],
    pub(crate) uniforms: &'a ShaderUniforms,
    pub(crate) snapshot: &'a Snapshot,
    /// This frame's `Globals` and `TililixPane`, already written.
    pub(crate) globals: glow::NativeBuffer,
    pub(crate) pane: glow::NativeBuffer,
    pub(crate) diagnose: bool,
}

/// Readies one draw of (slot, function) at a target size: `PaneStack::bind_step`.
pub(crate) type BindStep<'b> =
    dyn FnMut(SlotId, TililixFunction, (u32, u32)) -> Result<(), GlError> + 'b;

/// A failed move draw, blamed on its slot when one is known.
#[derive(Debug)]
pub(crate) struct StepError {
    pub(crate) slot: Option<SlotId>,
    pub(crate) error: GlError,
}

/// One pane's move state (targets, cursor track); holds nothing yet.
#[derive(Debug, Default)]
pub(crate) struct Moves;

impl Moves {
    /// Makes the frame's move targets. Nothing to make yet.
    pub(crate) fn begin(
        &mut self,
        _gl: &Gl,
        _frame: &MoveFrame<'_>,
        _stats: &mut FrameStats,
    ) -> Result<(), StepError> {
        Ok(())
    }

    /// Sums every `moveLetter()` step's shifts; the shift texture glyphs read and the passes
    /// drawn. No pass yet: (None, 0).
    pub(crate) fn shift(
        &mut self,
        _gl: &Gl,
        _frame: &MoveFrame<'_>,
        _bind: &mut BindStep<'_>,
    ) -> Result<(Option<glow::NativeTexture>, u32), StepError> {
        Ok((None, 0))
    }

    /// Warps (text, cursor) through every `warp()` step; the warped pictures and the passes
    /// drawn. No pass yet: `pictures` unchanged, 0.
    pub(crate) fn warp(
        &mut self,
        _gl: &Gl,
        _frame: &MoveFrame<'_>,
        _bind: &mut BindStep<'_>,
        pictures: (glow::NativeTexture, glow::NativeTexture),
    ) -> Result<((glow::NativeTexture, glow::NativeTexture), u32), StepError> {
        Ok((pictures, 0))
    }

    /// The moved-cursor fix-up; its draw calls. Nothing to fix yet: 0.
    pub(crate) fn finish(&mut self, _gl: &Gl, _frame: &MoveFrame<'_>) -> Result<u32, StepError> {
        Ok(0)
    }

    /// Textures held (none yet).
    pub(crate) fn textures(&self) -> u32 {
        0
    }

    /// GPU bytes of those textures (none yet).
    pub(crate) fn texture_bytes(&self) -> u64 {
        0
    }

    /// GPU bytes of its buffers (none yet).
    pub(crate) fn buffer_bytes(&self) -> u64 {
        0
    }

    /// A hidden pane frees its move targets (none yet).
    pub(crate) fn hide(&mut self, _gl: &Gl) {}

    /// The context is gone: forget every handle (none yet).
    pub(crate) fn context_lost(&mut self) {}
}
