//! One frame's draw sequence, either into a pane's scene target followed by the final pass into
//! a presentation texture, or straight into a direct presentation texture. Every method is at
//! most one draw call; the draw order is the caller's.

use std::ops::Range;

use crate::types::{FenceHandle, GlError, GridId, PresentMode, SrgbAlpha, TargetId};

use super::buffers::InstanceBuffer;
use super::instances::{BgInstance, GlyphInstance, ImageInstance};
use super::program::Program;
use super::targets::{ColorTarget, PresentTexture, SceneTarget};
use super::textures::ImageTexture;
use super::{Gl, GlApi};

/// Per-frame inputs every program reads, device px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameUniforms {
    /// The scene target's size (and the presentation texture's).
    pub viewport_px: (u32, u32),
    /// Device px of cell (0,0)'s top-left: (0, top_inset_px).
    pub grid_origin_px: (i32, i32),
    pub cell_px: (u32, u32),
    /// Whose atlas textures the glyph program samples.
    pub grid: GridId,
}

/// One painted frame: draw calls issued (final pass included) and, when the driver measures it,
/// the previous frame's GPU time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PaintStats {
    pub draw_calls: u32,
    pub gpu_time_ns: Option<u64>,
}

/// Where a painter draws.
#[derive(Clone, Copy)]
enum Destination {
    /// A scene target or stack picture (y-up); `finish` samples a scene target into the
    /// presentation texture.
    Scene(glow::NativeTexture),
    /// A `PresentMode::Direct` presentation texture; `finish` only fences it.
    Direct(TargetId),
}

/// One frame's draw sequence. Every method is at most one draw call.
pub struct Painter<'g> {
    gl: &'g Gl,
    destination: Destination,
    size: (u32, u32),
    uniforms: FrameUniforms,
    stats: PaintStats,
    scene_open: bool,
    /// The letter-shift texture the glyph stage reads (None: letters stay in place).
    shift: Option<glow::NativeTexture>,
}

impl<'g> Painter<'g> {
    /// Binds the scene FBO and clears the whole viewport to `clear` (straight sRGB + alpha).
    pub fn begin(
        gl: &'g Gl,
        scene: &SceneTarget,
        uniforms: &FrameUniforms,
        clear: SrgbAlpha,
    ) -> Result<Self, GlError> {
        Self::open(
            gl,
            scene.framebuffer(),
            scene.size_px(),
            Destination::Scene(scene.texture()),
            uniforms,
            Some(clear),
        )
    }

    /// Binds a `PresentMode::Direct` texture's FBO and clears it to `clear`; draws land
    /// top-down, and `finish(out)` with that same texture only fences them.
    pub fn begin_direct(
        gl: &'g Gl,
        out: &PresentTexture,
        uniforms: &FrameUniforms,
        clear: SrgbAlpha,
    ) -> Result<Self, GlError> {
        if out.mode() != PresentMode::Direct {
            return Err(GlError::Other(
                "a direct frame needs an SRGB8_ALPHA8 presentation texture".to_owned(),
            ));
        }
        Self::open(
            gl,
            out.framebuffer(),
            out.size_px(),
            Destination::Direct(out.id()),
            uniforms,
            Some(clear),
        )
    }

    /// Binds a stack picture's FBO without clearing it: draws land over what it holds, as in
    /// a scene target (y-up, sRGB writes, premultiplied blending). The picture is
    /// `uniforms.viewport_px` in size. End with `end_offscreen`.
    pub(crate) fn resume(
        gl: &'g Gl,
        picture: &ColorTarget,
        uniforms: &FrameUniforms,
    ) -> Result<Self, GlError> {
        Self::open(
            gl,
            picture.framebuffer(),
            uniforms.viewport_px,
            Destination::Scene(picture.texture()),
            uniforms,
            None,
        )
    }

    /// Binds `framebuffer` (sRGB writes on) and clears it to `clear` when Some; refuses a
    /// viewport of another size.
    fn open(
        gl: &'g Gl,
        framebuffer: glow::NativeFramebuffer,
        size: (u32, u32),
        destination: Destination,
        uniforms: &FrameUniforms,
        clear: Option<SrgbAlpha>,
    ) -> Result<Self, GlError> {
        if uniforms.viewport_px != size {
            return Err(GlError::Other(format!(
                "viewport {:?} differs from the target {size:?}",
                uniforms.viewport_px
            )));
        }
        let raw = gl.raw();
        let gpu_time_ns = gl.timer_begin();
        raw.bind_framebuffer(Some(framebuffer));
        raw.viewport(size);
        if gl.caps().api == GlApi::Gl33Core {
            raw.enable(glow::FRAMEBUFFER_SRGB);
        }
        raw.blend_premultiplied();
        if let Some(clear) = clear {
            raw.clear(premultiplied_linear(clear));
        }
        raw.bind_vertex_array(Some(gl.vao()));
        Ok(Painter {
            gl,
            destination,
            size,
            uniforms: *uniforms,
            stats: PaintStats {
                draw_calls: 0,
                gpu_time_ns,
            },
            scene_open: true,
            shift: None,
        })
    }

    /// Letters this painter draws move by `shift`, a cols×rows `RG32F` texture of device-px
    /// shifts; None draws them in place. Set before the first glyph draw.
    pub(crate) fn set_shift(&mut self, shift: Option<glow::NativeTexture>) {
        self.shift = shift;
    }

    /// Cell background runs, one instanced draw; nothing when `buf` is empty.
    pub fn backgrounds(&mut self, buf: &InstanceBuffer<BgInstance>) {
        let count = buf.len();
        if count == 0 {
            return;
        }
        let gl = self.gl;
        let raw = gl.raw();
        let program = &gl.programs().bg;
        raw.use_program(Some(program.id));
        self.set_grid_uniforms(program);
        let cell = [
            self.uniforms.cell_px.0 as f32,
            self.uniforms.cell_px.1 as f32,
        ];
        raw.uniform_vec2(program.uniform("u_cell"), cell);
        buf.bind_attribs(raw, 0);
        raw.draw_quads(count);
        self.stats.draw_calls += 1;
    }

    /// Atlas glyphs (R8 with luminance correction against each instance's `bg`, RGBA without)
    /// and SOLID quads over `range`; both atlases of `uniforms.grid` bound. A range past the
    /// buffer's end is clipped to it; an empty range draws nothing. With a shift (`set_shift`),
    /// every quad not flagged STATIC moves by its anchor cell's shift.
    pub fn glyphs(&mut self, buf: &InstanceBuffer<GlyphInstance>, range: Range<u32>) {
        let end = range.end.min(buf.len());
        if range.start >= end {
            return;
        }
        let gl = self.gl;
        let raw = gl.raw();
        let program = &gl.programs().glyph;
        raw.use_program(Some(program.id));
        self.set_grid_uniforms(program);
        let (r8, rgba) = gl.atlas_textures(self.uniforms.grid);
        raw.bind_texture_unit(0, r8);
        raw.bind_texture_unit(1, rgba);
        let moves = match self.shift {
            Some(shift) => {
                raw.bind_texture_unit(2, shift);
                1
            }
            None => 0,
        };
        raw.uniform_i32(program.uniform("u_moves"), moves);
        buf.bind_attribs(raw, range.start);
        raw.draw_quads(end - range.start);
        self.stats.draw_calls += 1;
    }

    /// One Kitty placement of `tex` at `inst` (straight RGBA, linearised then premultiplied).
    pub fn image(&mut self, tex: &ImageTexture, inst: &ImageInstance) {
        let gl = self.gl;
        let raw = gl.raw();
        let program = &gl.programs().image;
        raw.use_program(Some(program.id));
        self.set_grid_uniforms(program);
        raw.uniform_vec4(program.uniform("u_dest"), inst.dest);
        raw.uniform_vec4(program.uniform("u_src"), inst.src);
        let (width, height) = tex.size_px();
        raw.uniform_vec2(
            program.uniform("u_image_size"),
            [width as f32, height as f32],
        );
        raw.bind_texture_unit(0, tex.texture());
        raw.no_attribs();
        raw.draw_quad();
        self.stats.draw_calls += 1;
    }

    /// Final pass (future custom-shader insertion point): un-premultiply, sRGB encode,
    /// re-premultiply, y-flip into `out`. A direct painter has nothing left to draw: `out` must
    /// be the texture it drew into. Then a fence (flushed, so GDK's context can wait on it).
    pub fn finish(mut self, out: &PresentTexture) -> Result<(FenceHandle, PaintStats), GlError> {
        self.end_scene();
        if out.size_px() != self.size {
            return Err(GlError::Other(format!(
                "presentation texture {:?} differs from the scene {:?}",
                out.size_px(),
                self.size
            )));
        }
        let gl = self.gl;
        let raw = gl.raw();
        match self.destination {
            Destination::Scene(scene) => {
                let program = &gl.programs().finish;
                raw.bind_framebuffer(Some(out.framebuffer()));
                raw.viewport(self.size);
                raw.use_program(Some(program.id));
                raw.bind_texture_unit(0, scene);
                raw.no_attribs();
                raw.draw_fullscreen_triangle();
                self.stats.draw_calls += 1;
            }
            Destination::Direct(drawn) if drawn == out.id() => {}
            Destination::Direct(drawn) => {
                return Err(GlError::Other(format!(
                    "direct frame drew into {drawn:?}, not {:?}",
                    out.id()
                )));
            }
        }
        raw.use_program(None);
        raw.bind_vertex_array(None);
        raw.bind_framebuffer(None);
        gl.check_error()?;
        let fence = raw.fence()?;
        Ok((FenceHandle::from_raw(fence), self.stats))
    }

    /// Ends a frame drawn into a scene target that a later pass reads (a shader chain): no
    /// final pass, no fence. A direct painter has no scene to hand on and is refused.
    pub(crate) fn end_offscreen(mut self) -> Result<PaintStats, GlError> {
        if matches!(self.destination, Destination::Direct(_)) {
            return Err(GlError::Other(
                "a direct frame has no scene to hand on".to_owned(),
            ));
        }
        self.end_scene();
        let raw = self.gl.raw();
        raw.use_program(None);
        raw.bind_vertex_array(None);
        raw.bind_framebuffer(None);
        Ok(self.stats)
    }

    /// Viewport size and grid origin for the program about to draw.
    fn set_grid_uniforms(&self, program: &Program) {
        let raw = self.gl.raw();
        let (width, height) = self.size;
        raw.uniform_vec2(program.uniform("u_viewport"), [width as f32, height as f32]);
        let flip = match self.destination {
            Destination::Scene(_) => 1.0,
            Destination::Direct(_) => -1.0,
        };
        raw.uniform_f32(program.uniform("u_flip_y"), flip);
        let (x, y) = self.uniforms.grid_origin_px;
        raw.uniform_vec2(program.uniform("u_grid_origin"), [x as f32, y as f32]);
    }

    /// Leaves scene drawing: GPU timer stopped, blending and (desktop GL) sRGB writes off. Idempotent.
    fn end_scene(&mut self) {
        if !self.scene_open {
            return;
        }
        self.scene_open = false;
        self.gl.timer_end();
        let raw = self.gl.raw();
        raw.disable(glow::BLEND);
        if self.gl.caps().api == GlApi::Gl33Core {
            raw.disable(glow::FRAMEBUFFER_SRGB);
        }
    }
}

// No `Drop` for `Painter` (no GL wrapper calls GL when dropped). A painter abandoned before
// `finish` leaves blending, sRGB writes, program, VAO and FBO bound in our own context only;
// the next `begin` sets the FBO, viewport, sRGB writes, blending and VAO again, and the GPU
// timer ends the abandoned frame's still-active query before starting a new one.

/// Straight sRGB + alpha to premultiplied linear, as the scene target stores colour. Alpha is
/// clamped to 0..=1; a non-finite alpha counts as opaque.
pub(crate) fn premultiplied_linear(color: SrgbAlpha) -> [f32; 4] {
    let alpha = if color.alpha.is_finite() {
        color.alpha.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let channel = |c: u8| {
        let v = f32::from(c) / 255.0;
        let lin = if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        };
        lin * alpha
    };
    let [r, g, b] = color.rgb;
    [channel(r), channel(g), channel(b), alpha]
}

#[cfg(test)]
mod tests {
    use super::premultiplied_linear;
    use crate::types::SrgbAlpha;

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn opaque_white_and_black_are_unchanged() {
        assert!(close(
            premultiplied_linear(SrgbAlpha {
                rgb: [255; 3],
                alpha: 1.0
            }),
            [1.0; 4]
        ));
        assert!(close(
            premultiplied_linear(SrgbAlpha {
                rgb: [0; 3],
                alpha: 1.0
            }),
            [0.0, 0.0, 0.0, 1.0]
        ));
    }

    #[test]
    fn mid_gray_is_linearised_then_premultiplied() {
        let c = premultiplied_linear(SrgbAlpha {
            rgb: [128; 3],
            alpha: 0.5,
        });
        let lin = 0.215_861 * 0.5;
        assert!(close(c, [lin, lin, lin, 0.5]), "{c:?}");
    }

    #[test]
    fn alpha_is_clamped_and_nan_is_opaque() {
        assert_eq!(
            premultiplied_linear(SrgbAlpha {
                rgb: [0; 3],
                alpha: 1.5
            })[3],
            1.0
        );
        assert_eq!(
            premultiplied_linear(SrgbAlpha {
                rgb: [0; 3],
                alpha: -0.2
            })[3],
            0.0
        );
        assert_eq!(
            premultiplied_linear(SrgbAlpha {
                rgb: [0; 3],
                alpha: f32::NAN
            })[3],
            1.0
        );
    }
}
