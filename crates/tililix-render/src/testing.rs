//! Surfaceless-EGL test harness (feature `test-egl`): a GL context current on the test's thread
//! with no display, the crate's `Gl` loaded through libepoxy on it, and readback of
//! presentation textures.

use std::num::NonZeroU32;
use std::sync::OnceLock;

use crate::ffi::egl_harness::SurfacelessContext;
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

/// The driver the process's first harness chose: Mesa reads its environment once.
static DRIVER: OnceLock<Driver> = OnceLock::new();

/// Pins Mesa's environment on first use (`mesa_glthread=false` always, so GL submission stays on
/// the calling thread); refuses a different driver later in the same process.
fn fix_driver(driver: Driver) -> Result<(), GlError> {
    let fixed = *DRIVER.get_or_init(|| {
        if driver == Driver::Software {
            std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
        }
        std::env::set_var("mesa_glthread", "false");
        driver
    });
    if fixed == driver {
        Ok(())
    } else {
        Err(GlError::Other(format!(
            "this process already uses the {fixed:?} EGL driver, not {driver:?}"
        )))
    }
}

/// Surfaceless EGL context, current on this thread; mesa_glthread=false. The first `new`
/// of a process fixes the driver. One live harness per thread: creating a second makes its
/// context current instead, and dropping any harness leaves the thread with no current
/// context, even when a newer harness's context was the current one.
pub struct EglHarness {
    gl: Gl,
    _context: SurfacelessContext,
}

impl EglHarness {
    /// A context for `api` on `driver`, current on the calling thread, with `Gl` loaded on it.
    pub fn new(api: GlApi, driver: Driver) -> Result<Self, GlError> {
        fix_driver(driver)?;
        let context = SurfacelessContext::new(api)?;
        let gl = Gl::load(api)?;
        Ok(Self {
            gl,
            _context: context,
        })
    }

    /// The `Gl` loaded on this harness's context.
    pub fn gl(&self) -> &Gl {
        &self.gl
    }

    /// glFinish, then reads the texture top-down as premultiplied RGBA8.
    pub fn read_rgba(&self, texture: TargetId, size_px: (u32, u32)) -> Result<Vec<u8>, GlError> {
        let raw = self.gl.raw();
        raw.finish();
        let name = NonZeroU32::new(texture.gl_name)
            .ok_or_else(|| GlError::Other("texture name 0".to_owned()))?;
        let framebuffer = raw.framebuffer_for(glow::NativeTexture(name))?;
        raw.bind_framebuffer(Some(framebuffer));
        let pixels = raw.read_rgba(size_px);
        raw.bind_framebuffer(None);
        raw.framebuffer_delete(framebuffer);
        pixels
    }

    /// The live program and texture names among the first 512 of each, to compare before and
    /// after: equal sets mean nothing was left behind.
    pub fn live_names(&self) -> (Vec<u32>, Vec<u32>) {
        let raw = self.gl.raw();
        let names = || (1..=512).filter_map(NonZeroU32::new);
        let programs = names().filter(|n| raw.is_program(glow::NativeProgram(*n)));
        let textures = names().filter(|n| raw.is_texture(glow::NativeTexture(*n)));
        (
            programs.map(NonZeroU32::get).collect(),
            textures.map(NonZeroU32::get).collect(),
        )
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
