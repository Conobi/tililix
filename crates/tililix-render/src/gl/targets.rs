//! Per-pane render targets: the linear-light scene target the final pass reads, and the
//! presentation textures GDK shows. Device px; `delete` frees them (dropping leaks them).

use std::marker::PhantomData;

use crate::ffi::epoxy_gl::{RawGl, TexelFormat};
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

    /// `new` with linear filtering: the scene of a Ghostty-only stack (as the shaded path
    /// always sampled it) and a Tililix stack's text and cursor pictures, which steps and
    /// warps sample between texels.
    pub fn linear(gl: &Gl, size_px: (u32, u32)) -> Result<Self, GlError> {
        let scene = Self::new(gl, size_px)?;
        gl.raw().texture_filter(scene.texture, glow::LINEAR);
        Ok(scene)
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

/// Most error flags read from one queue; GL keeps one per error kind.
const MAX_QUEUED_ERRORS: usize = 16;

/// The errors the GL queue holds after an allocation, the queue drained; the test seam
/// `Gl::refuse_float_textures` queues `GL_OUT_OF_MEMORY` after whatever was pending.
fn allocation_error(gl: &Gl) -> Result<(), GlError> {
    let raw = gl.raw();
    #[allow(unused_mut)]
    let mut codes: Vec<u32> = std::iter::from_fn(|| Some(raw.error()))
        .take(MAX_QUEUED_ERRORS)
        .take_while(|&code| code != glow::NO_ERROR)
        .collect();
    #[cfg(feature = "test-egl")]
    if gl.float_textures_refused() {
        codes.push(glow::OUT_OF_MEMORY);
    }
    allocation_verdict(&codes)
}

/// What the drained `codes` say of an allocation: a lost context or running out of memory
/// wherever it sits in the queue (an earlier unrelated error must not mask it), else the
/// first error.
fn allocation_verdict(codes: &[u32]) -> Result<(), GlError> {
    for wanted in [glow::CONTEXT_LOST, glow::OUT_OF_MEMORY] {
        if codes.contains(&wanted) {
            return Err(match wanted {
                glow::CONTEXT_LOST => GlError::ContextLost,
                code => GlError::Code(code),
            });
        }
    }
    codes
        .first()
        .map_or(Ok(()), |&code| Err(GlError::Code(code)))
}

/// One colour texture of a given format with its FBO, clamp-to-edge: the stack's pictures
/// (`SRGB8_ALPHA8`), its opacity limit (`R8`) and shader buffers (`RGBA16F`/`RGBA32F`).
/// Contents are undefined until drawn or cleared. No `Drop`: `delete` frees.
pub(crate) struct ColorTarget {
    texture: glow::NativeTexture,
    framebuffer: glow::NativeFramebuffer,
    size: (u32, u32),
    texel_bytes: u64,
}

impl ColorTarget {
    /// A premultiplied-linear picture of the cell area, sampled with linear filtering.
    pub(crate) fn picture(gl: &Gl, size: (u32, u32)) -> Result<Self, GlError> {
        Self::new(
            gl,
            "shader picture",
            size,
            TexelFormat::SRGB8_ALPHA8,
            glow::LINEAR,
        )
    }

    /// The opacity limit of the cell area: one 8-bit channel.
    pub(crate) fn limit(gl: &Gl, size: (u32, u32)) -> Result<Self, GlError> {
        Self::new(gl, "opacity limit", size, TexelFormat::R8, glow::LINEAR)
    }

    /// A float target (`texel` is one of the float formats) read with `filter`. The GL error
    /// queue is read right after the texture allocation, before the FBO: a refused allocation
    /// fails as `GL_OUT_OF_MEMORY` (not as an incomplete framebuffer) and leaves nothing pending.
    pub(crate) fn float(
        gl: &Gl,
        size: (u32, u32),
        texel: TexelFormat,
        filter: u32,
    ) -> Result<Self, GlError> {
        check_size(gl, "shader buffer", size)?;
        let raw = gl.raw();
        let texture = raw.texture_new_typed(texel, size, filter, None)?;
        if let Err(err) = allocation_error(gl) {
            raw.texture_delete(texture);
            return Err(err);
        }
        Self::attach(raw, texture, size, texel)
    }

    /// Texture and FBO; nothing stays allocated on failure.
    fn new(
        gl: &Gl,
        what: &str,
        size: (u32, u32),
        texel: TexelFormat,
        filter: u32,
    ) -> Result<Self, GlError> {
        check_size(gl, what, size)?;
        let raw = gl.raw();
        let texture = raw.texture_new_typed(texel, size, filter, None)?;
        Self::attach(raw, texture, size, texel)
    }

    /// `texture`'s FBO; the texture is deleted when the FBO cannot be made.
    fn attach(
        raw: &RawGl,
        texture: glow::NativeTexture,
        size: (u32, u32),
        texel: TexelFormat,
    ) -> Result<Self, GlError> {
        match raw.framebuffer_for_many(&[texture]) {
            Ok(framebuffer) => Ok(Self {
                texture,
                framebuffer,
                size,
                texel_bytes: texel.bytes as u64,
            }),
            Err(err) => {
                raw.texture_delete(texture);
                Err(err)
            }
        }
    }

    /// The texture steps sample.
    pub(crate) fn texture(&self) -> glow::NativeTexture {
        self.texture
    }

    /// The FBO draws into the texture through.
    pub(crate) fn framebuffer(&self) -> glow::NativeFramebuffer {
        self.framebuffer
    }

    /// GPU bytes of the texture.
    pub(crate) fn bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * self.texel_bytes
    }

    /// Clears the whole target to `rgba` (premultiplied linear for a picture, which desktop GL
    /// encodes only while `FRAMEBUFFER_SRGB` is on; raw numbers otherwise). Leaves the default
    /// framebuffer bound.
    pub(crate) fn clear(&self, raw: &RawGl, rgba: [f32; 4]) {
        raw.bind_framebuffer(Some(self.framebuffer));
        raw.clear(rgba);
        raw.bind_framebuffer(None);
    }

    /// Frees the texture and its FBO; the context must be current.
    pub(crate) fn delete(self, raw: &RawGl) {
        raw.framebuffer_delete(self.framebuffer);
        raw.texture_delete(self.texture);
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

#[cfg(all(test, feature = "test-egl"))]
mod gl_tests {
    use super::{ColorTarget, SceneTarget};
    use crate::ffi::epoxy_gl::TexelFormat;
    use crate::testing::{apis_under_test, Driver, EglHarness};

    #[test]
    fn color_targets_of_every_stack_format_are_complete_and_clear_to_zero() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let gl = h.gl();
            let made = [
                (ColorTarget::picture(gl, (3, 2)).expect("picture"), 4),
                (ColorTarget::limit(gl, (3, 2)).expect("limit"), 1),
                (
                    ColorTarget::float(gl, (3, 2), TexelFormat::RGBA16F, glow::LINEAR)
                        .expect("RGBA16F"),
                    8,
                ),
                (
                    ColorTarget::float(gl, (3, 2), TexelFormat::RGBA32F, glow::NEAREST)
                        .expect("RGBA32F"),
                    16,
                ),
            ];
            for (target, texel) in &made {
                assert_eq!(target.bytes(), 6 * texel, "{api:?}");
            }
            let float = &made[3].0;
            float.clear(gl.raw(), [0.0; 4]);
            gl.raw().bind_framebuffer(Some(float.framebuffer()));
            let read = gl.raw().read_rgba_f32((3, 2)).expect("float read-back");
            gl.raw().bind_framebuffer(None);
            assert_eq!(read, vec![0.0; 24], "{api:?}");
            made.into_iter().for_each(|(t, _)| t.delete(gl.raw()));
            let scene = SceneTarget::linear(gl, (3, 2)).expect("a linear scene");
            assert_eq!(scene.bytes(), 6 * 4, "{api:?}");
            scene.delete(gl);
            gl.check_error().expect("no GL error");
        }
    }

    #[test]
    fn a_target_larger_than_the_card_allows_is_refused() {
        let h = EglHarness::new(apis_under_test()[0], Driver::Software).expect("EGL");
        let max = h.gl().caps().max_texture_size;
        assert!(ColorTarget::limit(h.gl(), (max + 1, 1)).is_err());
    }
}
