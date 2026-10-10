//! The per-pane half of a shaded frame: the cell-area scene the first pass samples, the
//! ping-pong pass targets, the `Globals` uniform buffer, the pass loop, and the composite into
//! the presentation texture. Owner thread; the context is current for every call taking `&Gl`.
//! No `Drop`: `delete` frees, a lost context forgets.

use crate::ffi::epoxy_gl::RawGl;
use crate::gl::targets::{check_size, PresentTexture, SceneTarget};
use crate::gl::{shader_prefix, Gl, GlApi};
use crate::shader::library::{PassProgram, GLOBALS_BINDING};
use crate::shader::uniforms::STD140_SIZE;
use crate::types::{FrameKey, FrameStats, GlError, PresentMode};

/// sRGB helpers the composite's encode uses.
const COMMON: &str = include_str!("../gl/shaders/common.glsl");
/// One triangle covering the viewport.
const FULLSCREEN_VERT: &str = include_str!("../gl/shaders/final.vert.glsl");
const COMPOSITE_FRAG: &str = include_str!("../gl/shaders/composite.frag.glsl");

/// GPU bytes of a 4-byte-per-texel texture of `size`.
fn rgba_bytes(size: (u32, u32)) -> u64 {
    u64::from(size.0) * u64::from(size.1) * 4
}

/// One pass output: SRGB8_ALPHA8 (encode on write, decode on sample), linear filter,
/// clamp-to-edge, with its FBO.
struct PassTarget {
    texture: glow::NativeTexture,
    framebuffer: glow::NativeFramebuffer,
}

impl PassTarget {
    /// A target at `size` (the cell area); nothing stays allocated on failure.
    fn new(gl: &Gl, size: (u32, u32)) -> Result<Self, GlError> {
        check_size(gl, "shader pass target", size)?;
        let raw = gl.raw();
        let texture = raw.texture_new(glow::SRGB8_ALPHA8, glow::RGBA, size, glow::LINEAR, None)?;
        match raw.framebuffer_for(texture) {
            Ok(framebuffer) => Ok(Self {
                texture,
                framebuffer,
            }),
            Err(err) => {
                raw.texture_delete(texture);
                Err(err)
            }
        }
    }

    /// Frees the texture and its FBO; the context must be current.
    fn delete(self, raw: &RawGl) {
        raw.framebuffer_delete(self.framebuffer);
        raw.texture_delete(self.texture);
    }
}

/// A shaded pane's GL objects at one cell-area size: the scene (premultiplied linear, y-up,
/// sampled with linear filtering as `iChannel0`), at most two pass targets, the `Globals`
/// buffer, and the frame key of what the scene holds.
pub(crate) struct ShaderTargets {
    scene: SceneTarget,
    passes: Vec<PassTarget>,
    ubo: glow::NativeBuffer,
    size: (u32, u32),
    scene_key: Option<FrameKey>,
}

impl ShaderTargets {
    /// Scene and uniform buffer at `size` (the cell area, device px); pass targets come with
    /// `ensure_passes`.
    pub(crate) fn new(gl: &Gl, size: (u32, u32), stats: &mut FrameStats) -> Result<Self, GlError> {
        let scene = SceneTarget::new(gl, size)?;
        let raw = gl.raw();
        raw.texture_filter(scene.texture(), glow::LINEAR);
        let ubo = match raw.uniform_buffer_new(STD140_SIZE) {
            Ok(ubo) => ubo,
            Err(err) => {
                scene.delete(gl);
                return Err(err);
            }
        };
        stats.texture_allocations += 1;
        stats.texture_bytes_allocated += scene.bytes();
        Ok(Self {
            scene,
            passes: Vec::new(),
            ubo,
            size,
            scene_key: None,
        })
    }

    /// The cell area, device px.
    pub(crate) fn size_px(&self) -> (u32, u32) {
        self.size
    }

    /// The target the scene is painted into.
    pub(crate) fn scene(&self) -> &SceneTarget {
        &self.scene
    }

    /// Frame key (shader half excluded) of what the scene holds; None until painted.
    pub(crate) fn scene_key(&self) -> Option<FrameKey> {
        self.scene_key
    }

    /// The scene now holds the frame of `key`.
    pub(crate) fn set_scene_key(&mut self, key: FrameKey) {
        self.scene_key = Some(key);
    }

    /// The next frame repaints the scene (after a failed frame).
    pub(crate) fn forget_scene(&mut self) {
        self.scene_key = None;
    }

    /// One pass target for one pass, two (ping-pong) for more; extra ones are freed.
    pub(crate) fn ensure_passes(
        &mut self,
        gl: &Gl,
        passes: usize,
        stats: &mut FrameStats,
    ) -> Result<(), GlError> {
        let wanted = passes.min(2);
        while self.passes.len() > wanted {
            if let Some(target) = self.passes.pop() {
                target.delete(gl.raw());
            }
        }
        while self.passes.len() < wanted {
            let target = PassTarget::new(gl, self.size)?;
            stats.texture_allocations += 1;
            stats.texture_bytes_allocated += rgba_bytes(self.size);
            self.passes.push(target);
        }
        Ok(())
    }

    /// Uploads `block` and draws `passes` in order: pass 1 samples the scene, each later pass
    /// the previous output; every pass clears its target to transparent and blends ONE /
    /// ONE_MINUS_SRC_ALPHA (premultiplied), sRGB-encoded on write. Returns the last output and
    /// the draw calls issued. Pre: `ensure_passes(passes.len())` ran.
    pub(crate) fn run_passes(
        &self,
        gl: &Gl,
        passes: &[PassProgram],
        block: &[u8; STD140_SIZE],
    ) -> Result<(glow::NativeTexture, u32), GlError> {
        let raw = gl.raw();
        let desktop = gl.caps().api == GlApi::Gl33Core;
        raw.uniform_buffer_write(self.ubo, block);
        raw.bind_uniform_buffer(GLOBALS_BINDING, Some(self.ubo));
        raw.bind_vertex_array(Some(gl.vao()));
        raw.no_attribs();
        raw.viewport(self.size);
        if desktop {
            raw.enable(glow::FRAMEBUFFER_SRGB);
        }
        raw.blend_premultiplied();
        let mut input = self.scene.texture();
        let mut draws = 0;
        let mut missing = false;
        for (i, pass) in passes.iter().enumerate() {
            let Some(out) = self.passes.get(i % 2) else {
                missing = true;
                break;
            };
            raw.bind_framebuffer(Some(out.framebuffer));
            raw.clear([0.0; 4]);
            raw.use_program(Some(pass.program()));
            raw.bind_texture_unit(0, input);
            raw.draw_fullscreen_triangle();
            draws += 1;
            input = out.texture;
        }
        raw.disable(glow::BLEND);
        if desktop {
            raw.disable(glow::FRAMEBUFFER_SRGB);
        }
        raw.use_program(None);
        raw.bind_uniform_buffer(GLOBALS_BINDING, None);
        if missing {
            return Err(GlError::Other("shader pass targets missing".to_owned()));
        }
        Ok((input, draws))
    }

    /// Scene and pass targets.
    pub(crate) fn textures(&self) -> u32 {
        1 + u32::try_from(self.passes.len()).unwrap_or(u32::MAX)
    }

    /// GPU bytes of the scene and pass targets.
    pub(crate) fn texture_bytes(&self) -> u64 {
        self.scene.bytes() + self.passes.len() as u64 * rgba_bytes(self.size)
    }

    /// GPU bytes of the uniform buffer.
    pub(crate) fn buffer_bytes(&self) -> u64 {
        STD140_SIZE as u64
    }

    /// Frees everything; the context must be current.
    pub(crate) fn delete(self, gl: &Gl) {
        let Self {
            scene, passes, ubo, ..
        } = self;
        let raw = gl.raw();
        passes.into_iter().for_each(|t| t.delete(raw));
        raw.buffer_delete(ubo);
        scene.delete(gl);
    }
}

/// The composite program and its uniform locations; one per context.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CompositeProgram {
    id: glow::NativeProgram,
    inset: Option<glow::NativeUniformLocation>,
    background: Option<glow::NativeUniformLocation>,
    encode: Option<glow::NativeUniformLocation>,
}

impl CompositeProgram {
    /// Compiles and links the composite for `api`, `u_pass` bound to unit 0.
    pub(crate) fn build(raw: &RawGl, api: GlApi) -> Result<Self, GlError> {
        let (vertex, fragment) = composite_sources(api);
        let id = raw
            .program_new(&vertex, &fragment)
            .map_err(|err| match err {
                GlError::Shader(log) => GlError::Shader(format!("composite program, {log}")),
                other => other,
            })?;
        raw.use_program(Some(id));
        raw.uniform_i32(raw.uniform_location(id, "u_pass").as_ref(), 0);
        raw.use_program(None);
        Ok(Self {
            id,
            inset: raw.uniform_location(id, "u_inset"),
            background: raw.uniform_location(id, "u_background"),
            encode: raw.uniform_location(id, "u_encode"),
        })
    }
}

/// The composite's vertex and fragment sources for `api`.
fn composite_sources(api: GlApi) -> (String, String) {
    let prefix = shader_prefix(api);
    (
        format!("{prefix}{FULLSCREEN_VERT}"),
        format!("{prefix}{COMMON}\n{COMPOSITE_FRAG}"),
    )
}

/// Writes all of `out` in one draw: the header strip `[0, inset)` in `background`
/// (premultiplied linear), below it `last` (the final pass output, y-up) flipped, encoded for
/// `out`'s mode. Returns the draw calls issued.
pub(crate) fn composite(
    gl: &Gl,
    out: &PresentTexture,
    last: glow::NativeTexture,
    inset: u32,
    background: [f32; 4],
) -> Result<u32, GlError> {
    let program = gl.composite_program()?;
    let raw = gl.raw();
    let direct = out.mode() == PresentMode::Direct;
    let srgb_writes = direct && gl.caps().api == GlApi::Gl33Core;
    raw.bind_framebuffer(Some(out.framebuffer()));
    raw.viewport(out.size_px());
    if srgb_writes {
        raw.enable(glow::FRAMEBUFFER_SRGB);
    }
    raw.bind_vertex_array(Some(gl.vao()));
    raw.no_attribs();
    raw.clear([0.0; 4]);
    raw.use_program(Some(program.id));
    raw.uniform_i32(
        program.inset.as_ref(),
        i32::try_from(inset).unwrap_or(i32::MAX),
    );
    raw.uniform_vec4(program.background.as_ref(), background);
    raw.uniform_i32(program.encode.as_ref(), i32::from(!direct));
    raw.bind_texture_unit(0, last);
    raw.draw_fullscreen_triangle();
    if srgb_writes {
        raw.disable(glow::FRAMEBUFFER_SRGB);
    }
    raw.use_program(None);
    raw.bind_vertex_array(None);
    raw.bind_framebuffer(None);
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::{composite_sources, COMPOSITE_FRAG};
    use crate::gl::GlApi;

    #[test]
    fn the_composite_sources_carry_one_version_line_and_the_srgb_helpers() {
        assert!(!COMPOSITE_FRAG.contains("#version"));
        for api in [GlApi::Gl33Core, GlApi::Gles30] {
            let (vertex, fragment) = composite_sources(api);
            assert_eq!(vertex.matches("#version").count(), 1, "{api:?}");
            assert_eq!(fragment.matches("#version").count(), 1, "{api:?}");
            assert!(fragment.contains("vec3 unlinearize("), "{api:?}");
            for name in ["u_pass", "u_inset", "u_background", "u_encode"] {
                assert!(fragment.contains(name), "{api:?}: {name}");
            }
        }
    }
}
