//! GL side: loader, capabilities, programs, buffers, targets, textures and the per-frame
//! painter. Every glow call goes through `ffi.rs`. Owner thread; the context must be current.

pub mod buffers;
pub mod instances;
pub mod paint;
pub mod targets;
pub mod textures;

use std::convert::Infallible;
use std::marker::PhantomData;

use crate::types::{AtlasView, FenceHandle, GlError, GridId};

/// The dialect of the context; picks the shaders' `#version` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlApi {
    Gl33Core,
    Gles30,
}

/// What the probe found on the context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlCaps {
    pub api: GlApi,
    pub version: (u32, u32),
    pub max_texture_size: u32,
    /// GL 3.3 core always; GLES only with EXT_disjoint_timer_query.
    pub timer_query: bool,
    pub reset_status: bool,
    pub vendor: String,
    pub renderer: String,
}

impl GlCaps {
    /// llvmpipe / softpipe / swrast: CPU thresholds are printed, not gated.
    /// Not implemented yet: returns `false`.
    pub fn is_software(&self) -> bool {
        false
    }
}

/// Robustness status; `Lost` after a context reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetStatus {
    Ok,
    Lost,
}

/// App-wide GL state: function table, caps, programs, unit geometry and the shared atlas
/// textures (one pair per GridId). The context must be current for every call. !Send.
/// Dropping a `Gl` (or any GL object) makes no GL call: release goes only through explicit
/// `delete`/`destroy`/`drop_atlas` with the owning context current.
/// Not implemented yet: no value of this type can exist.
pub struct Gl {
    never: Infallible,
    _not_send: PhantomData<*const ()>,
}

/// The error every GL constructor returns until the GL side exists.
fn not_implemented() -> GlError {
    GlError::Other("not implemented yet".into())
}

impl Gl {
    /// Symbols through libepoxy (libloading); Load / MissingSymbol / Version on failure.
    /// Not implemented yet: returns `GlError::Other`.
    pub fn load(_api: GlApi) -> Result<Gl, GlError> {
        Err(not_implemented())
    }

    /// Test seam. `lookup` must return the named entry point of the current context, or null.
    /// Not implemented yet: returns `GlError::Other`.
    #[doc(hidden)]
    pub fn load_with(
        _api: GlApi,
        _lookup: &mut dyn FnMut(&str) -> *const std::ffi::c_void,
    ) -> Result<Gl, GlError> {
        Err(not_implemented())
    }

    /// Probed once at load.
    pub fn caps(&self) -> &GlCaps {
        match self.never {}
    }

    /// Drains `glGetError`; the first error wins.
    pub fn check_error(&self) -> Result<(), GlError> {
        match self.never {}
    }

    /// `Ok` when the context cannot report resets.
    pub fn reset_status(&self) -> ResetStatus {
        match self.never {}
    }

    /// Uploads dirty rects; everything when it holds no texture for `grid` or `side`/`epoch`
    /// changed. Returns uploaded bytes.
    pub fn sync_atlas(&self, _grid: GridId, _view: &AtlasView<'_>) -> Result<u64, GlError> {
        match self.never {}
    }

    /// Deletes both atlas textures of `grid`; a no-op when it holds none.
    pub fn drop_atlas(&self, _grid: GridId) {
        match self.never {}
    }

    /// Consumes the fence.
    pub fn delete_fence(&self, _fence: FenceHandle) {
        match self.never {}
    }
}

/// `#version 330 core` or `#version 300 es` + precision lines, prepended to every source.
/// Not implemented yet: returns an empty string.
pub fn shader_prefix(_api: GlApi) -> &'static str {
    ""
}
