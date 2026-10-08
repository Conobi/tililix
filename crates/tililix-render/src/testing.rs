//! Surfaceless-EGL harness for GL image and counter tests; no display.

use std::convert::Infallible;
use std::marker::PhantomData;

use crate::gl::{Gl, GlApi};
use crate::types::{GlError, TargetId};

/// Which GL driver a harness loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Driver {
    /// LIBGL_ALWAYS_SOFTWARE=1 before EGL loads: llvmpipe, deterministic (goldens).
    Software,
    /// The machine's render node (hardware when present; measurement).
    Default,
}

/// Surfaceless EGL context, current on this thread; mesa_glthread=false. The first `new` of
/// a process fixes the driver. Not implemented yet: no value of this type can exist.
pub struct EglHarness {
    never: Infallible,
    _not_send: PhantomData<*const ()>,
}

impl EglHarness {
    /// Creates the context and loads `Gl` on it. Not implemented yet: returns `GlError::Other`.
    pub fn new(_api: GlApi, _driver: Driver) -> Result<Self, GlError> {
        Err(GlError::Other("not implemented yet".into()))
    }

    /// The `Gl` of this context.
    pub fn gl(&self) -> &Gl {
        match self.never {}
    }

    /// glFinish, then reads the texture top-down as premultiplied RGBA8.
    pub fn read_rgba(&self, _texture: TargetId, _size_px: (u32, u32)) -> Result<Vec<u8>, GlError> {
        match self.never {}
    }
}

/// [Gles30, Gl33Core], in that order: image tests run under both, GLES first so an update
/// run writes goldens on GLES and checks them on GL 3.3.
pub fn apis_under_test() -> [GlApi; 2] {
    [GlApi::Gles30, GlApi::Gl33Core]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gles_runs_first() {
        assert_eq!(apis_under_test(), [GlApi::Gles30, GlApi::Gl33Core]);
    }
}
