//! Per-pane render targets: the linear-light scene target the final pass reads, and the
//! presentation textures GDK shows. Device px; `delete` frees them (dropping leaks them).

use std::marker::PhantomData;

use crate::types::{GlError, PresentMode, TargetId};

use super::Gl;

/// Refuses zero sizes and sides above the context's `GL_MAX_TEXTURE_SIZE`.
pub(crate) fn check_size(gl: &Gl, what: &str, size: (u32, u32)) -> Result<(), GlError> {
    let max = gl.caps().max_texture_size;
    if size.0 == 0 || size.1 == 0 || size.0 > max || size.1 > max {
        return Err(GlError::Other(format!(
            "{what} size {}x{} outside 1..={max}",
            size.0, size.1
        )));
    }
    Ok(())
}

/// GPU bytes of a 4-byte-per-texel texture of `size`.
fn rgba_bytes(size: (u32, u32)) -> u64 {
    u64::from(size.0) * u64::from(size.1) * 4
}

/// Linear-light SRGB8_ALPHA8 scene target (+ FBO); premultiplied linear colour.
pub struct SceneTarget {
    texture: glow::NativeTexture,
    framebuffer: glow::NativeFramebuffer,
    size: (u32, u32),
    _not_send: PhantomData<*const ()>,
}

impl SceneTarget {
    /// Allocates the target at `size_px`; contents are undefined until a painter clears them.
    pub fn new(gl: &Gl, size_px: (u32, u32)) -> Result<Self, GlError> {
        check_size(gl, "scene target", size_px)?;
        let raw = gl.raw();
        let texture =
            raw.texture_new(glow::SRGB8_ALPHA8, glow::RGBA, size_px, glow::NEAREST, None)?;
        match raw.framebuffer_for(texture) {
            Ok(framebuffer) => Ok(Self {
                texture,
                framebuffer,
                size: size_px,
                _not_send: PhantomData,
            }),
            Err(err) => {
                raw.texture_delete(texture);
                Err(err)
            }
        }
    }

    /// Device px.
    pub fn size_px(&self) -> (u32, u32) {
        self.size
    }

    /// GPU bytes held (4 per pixel).
    pub fn bytes(&self) -> u64 {
        rgba_bytes(self.size)
    }

    /// Frees the texture and its FBO; the context must be current.
    pub fn delete(self, gl: &Gl) {
        let raw = gl.raw();
        raw.framebuffer_delete(self.framebuffer);
        raw.texture_delete(self.texture);
    }

    /// The texture the final pass samples.
    pub(crate) fn texture(&self) -> glow::NativeTexture {
        self.texture
    }

    /// The FBO a painter draws into.
    pub(crate) fn framebuffer(&self) -> glow::NativeFramebuffer {
        self.framebuffer
    }
}

/// Presentation texture (+ FBO) handed to GDK: RGBA8 premultiplied sRGB for
/// `PresentMode::FinalPass`, SRGB8_ALPHA8 premultiplied linear for `PresentMode::Direct`.
pub struct PresentTexture {
    texture: glow::NativeTexture,
    framebuffer: glow::NativeFramebuffer,
    size: (u32, u32),
    slot: u8,
    mode: PresentMode,
    _not_send: PhantomData<*const ()>,
}

impl PresentTexture {
    /// A `PresentMode::FinalPass` texture: `with_mode(gl, size_px, slot, FinalPass)`.
    pub fn new(gl: &Gl, size_px: (u32, u32), slot: u8) -> Result<Self, GlError> {
        Self::with_mode(gl, size_px, slot, PresentMode::FinalPass)
    }

    /// Allocates pool slot `slot` at `size_px` in `mode`'s format; top-down rows once drawn.
    pub fn with_mode(
        gl: &Gl,
        size_px: (u32, u32),
        slot: u8,
        mode: PresentMode,
    ) -> Result<Self, GlError> {
        check_size(gl, "presentation texture", size_px)?;
        let raw = gl.raw();
        let format = match mode {
            PresentMode::FinalPass => glow::RGBA8,
            PresentMode::Direct => glow::SRGB8_ALPHA8,
        };
        let texture = raw.texture_new(format, glow::RGBA, size_px, glow::NEAREST, None)?;
        match raw.framebuffer_for(texture) {
            Ok(framebuffer) => Ok(Self {
                texture,
                framebuffer,
                size: size_px,
                slot,
                mode,
                _not_send: PhantomData,
            }),
            Err(err) => {
                raw.texture_delete(texture);
                Err(err)
            }
        }
    }

    /// GL texture name and pool slot, as GDK's texture builder and the release queue see them.
    pub fn id(&self) -> TargetId {
        TargetId {
            gl_name: self.texture.0.get(),
            slot: self.slot,
        }
    }

    /// Device px.
    pub fn size_px(&self) -> (u32, u32) {
        self.size
    }

    /// GPU bytes held (4 per pixel).
    pub fn bytes(&self) -> u64 {
        rgba_bytes(self.size)
    }

    /// The encoding this texture holds, fixed at allocation.
    pub fn mode(&self) -> PresentMode {
        self.mode
    }

    /// Frees the texture and its FBO; the context must be current and GDK done with it.
    pub fn delete(self, gl: &Gl) {
        let raw = gl.raw();
        raw.framebuffer_delete(self.framebuffer);
        raw.texture_delete(self.texture);
    }

    /// The FBO the final pass (or a direct frame) writes.
    pub(crate) fn framebuffer(&self) -> glow::NativeFramebuffer {
        self.framebuffer
    }
}
