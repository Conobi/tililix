//! Shadertoy-style buffers A–D of one Tililix shader in one pane: two float textures per
//! buffer (last frame's picture and the new one), a frame counter each, and the clear rules.
//! Owner thread; the context is current for every call taking `&Gl`. No `Drop`: `delete_all`
//! frees; dropping without it forgets the handles (a lost context).

use crate::ffi::epoxy_gl::{RawGl, TexelFormat};
use crate::gl::targets::ColorTarget;
use crate::gl::Gl;
use crate::shader::tililix::{BufferPrecision, BufferSize, BufferSpec, TililixLayout};
use crate::types::GlError;

/// Buffer names, A to D.
const NAMES: [char; 4] = ['A', 'B', 'C', 'D'];

/// Why a slot's buffers could not be made.
#[derive(Debug)]
pub(crate) enum BufferError {
    /// Larger than the card's texture size: retrying cannot help.
    TooLarge(char),
    /// `GL_OUT_OF_MEMORY`, or an allocation refused: a failing frame of that slot.
    OutOfMemory,
    Gl(GlError),
}

impl From<GlError> for BufferError {
    fn from(error: GlError) -> Self {
        match error {
            GlError::Code(code) if code == glow::OUT_OF_MEMORY => Self::OutOfMemory,
            other => Self::Gl(other),
        }
    }
}

/// GL textures one `ensure` made, for the frame's counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Made {
    pub(crate) textures: u32,
    pub(crate) bytes: u64,
}

/// One buffer: both textures and which one holds the newest picture.
struct Pair {
    spec: BufferSpec,
    size: (u32, u32),
    targets: [ColorTarget; 2],
    newest: usize,
    /// Frames rendered since it was cleared.
    frames: i32,
}

impl Pair {
    /// Both textures, cleared to 0; nothing stays allocated on failure.
    fn new(gl: &Gl, spec: BufferSpec, size: (u32, u32)) -> Result<Self, BufferError> {
        let (texel, filter) = match spec.precision {
            BufferPrecision::Half => (TexelFormat::RGBA16F, glow::LINEAR),
            BufferPrecision::Full if gl.caps().float32_linear => {
                (TexelFormat::RGBA32F, glow::LINEAR)
            }
            BufferPrecision::Full => (TexelFormat::RGBA32F, glow::NEAREST),
        };
        let raw = gl.raw();
        let first = ColorTarget::float(gl, size, texel, filter)?;
        let second = match ColorTarget::float(gl, size, texel, filter) {
            Ok(second) => second,
            Err(err) => {
                first.delete(raw);
                return Err(err.into());
            }
        };
        first.clear(raw, [0.0; 4]);
        second.clear(raw, [0.0; 4]);
        if let Err(err) = gl.check_error() {
            first.delete(raw);
            second.delete(raw);
            return Err(err.into());
        }
        Ok(Self {
            spec,
            size,
            targets: [first, second],
            newest: 0,
            frames: 0,
        })
    }

    /// The texture holding the newest picture.
    fn newest(&self) -> Option<glow::NativeTexture> {
        self.targets.get(self.newest).map(ColorTarget::texture)
    }

    /// GPU bytes of both textures.
    fn bytes(&self) -> u64 {
        self.targets.iter().map(ColorTarget::bytes).sum()
    }

    /// Frees both textures; the context must be current.
    fn delete(self, raw: &RawGl) {
        let [first, second] = self.targets;
        first.delete(raw);
        second.delete(raw);
    }
}

/// One slot's buffers, by name (index 0 = A).
#[derive(Default)]
pub(crate) struct SlotBuffers {
    pairs: [Option<Pair>; 4],
}

impl SlotBuffers {
    /// Makes each buffer `layout` declares at its size for a cell area of `cell` px, cleared to
    /// 0 with its counter at 0: new ones, and those whose size or spec changed (a pane-sized
    /// buffer after a cell-area pixel change). Buffers the layout lacks are freed. A buffer
    /// wider or taller than `max_side` fails as `TooLarge` before it is made; earlier ones stay.
    pub(crate) fn ensure(
        &mut self,
        gl: &Gl,
        layout: &TililixLayout,
        cell: (u32, u32),
        max_side: u32,
    ) -> Result<Made, BufferError> {
        let raw = gl.raw();
        let mut made = Made::default();
        for ((pair, spec), name) in self.pairs.iter_mut().zip(layout.buffers).zip(NAMES) {
            let Some(spec) = spec else {
                if let Some(old) = pair.take() {
                    old.delete(raw);
                }
                continue;
            };
            let size = match spec.size {
                BufferSize::Pane => cell,
                BufferSize::Fixed { width, height } => (width, height),
            };
            if pair
                .as_ref()
                .is_some_and(|p| p.size == size && p.spec == spec)
            {
                continue;
            }
            if let Some(old) = pair.take() {
                old.delete(raw);
            }
            if size.0 > max_side || size.1 > max_side {
                return Err(BufferError::TooLarge(name));
            }
            let fresh = Pair::new(gl, spec, size)?;
            made.textures += 2;
            made.bytes += fresh.bytes();
            *pair = Some(fresh);
        }
        Ok(made)
    }

    /// Each buffer's newest picture (what draws after its own read this frame); None for a
    /// buffer the file lacks.
    pub(crate) fn newest(&self) -> [Option<glow::NativeTexture>; 4] {
        std::array::from_fn(|i| {
            self.pairs
                .get(i)
                .and_then(Option::as_ref)
                .and_then(Pair::newest)
        })
    }

    /// Frames rendered since each buffer was cleared (0 for a buffer the file lacks).
    pub(crate) fn frames(&self) -> [i32; 4] {
        std::array::from_fn(|i| {
            self.pairs
                .get(i)
                .and_then(Option::as_ref)
                .map_or(0, |pair| pair.frames)
        })
    }

    /// Binds the texture buffer `index`'s next picture is drawn into (the older one) with the
    /// viewport at its size; its size, None for a buffer the file lacks. `drew` after a draw
    /// that succeeded; after a failed one, the buffer keeps last frame's picture and count.
    pub(crate) fn begin_draw(&self, raw: &RawGl, index: usize) -> Option<(u32, u32)> {
        let pair = self.pairs.get(index)?.as_ref()?;
        let target = pair.targets.get(pair.newest ^ 1)?;
        raw.bind_framebuffer(Some(target.framebuffer()));
        raw.viewport(pair.size);
        Some(pair.size)
    }

    /// The picture just drawn for buffer `index` becomes its newest, and its counter takes
    /// one more frame: contents and counter move together.
    pub(crate) fn drew(&mut self, index: usize) {
        if let Some(pair) = self.pairs.get_mut(index).and_then(Option::as_mut) {
            pair.newest ^= 1;
            pair.frames = pair.frames.saturating_add(1);
        }
    }

    /// A hidden pane: frees the pane-sized buffers (they restart from 0 when shown), keeps the
    /// fixed ones and their counters.
    pub(crate) fn free_pane_sized(&mut self, raw: &RawGl) {
        for pair in &mut self.pairs {
            if pair
                .as_ref()
                .is_some_and(|p| p.spec.size == BufferSize::Pane)
            {
                if let Some(old) = pair.take() {
                    old.delete(raw);
                }
            }
        }
    }

    /// Frees every buffer.
    pub(crate) fn delete_all(&mut self, raw: &RawGl) {
        for pair in &mut self.pairs {
            if let Some(old) = pair.take() {
                old.delete(raw);
            }
        }
    }

    /// Textures held (two per buffer).
    pub(crate) fn textures(&self) -> u32 {
        2 * self.pairs.iter().flatten().count() as u32
    }

    /// GPU bytes held.
    pub(crate) fn bytes(&self) -> u64 {
        self.pairs.iter().flatten().map(Pair::bytes).sum()
    }
}

#[cfg(all(test, feature = "test-egl"))]
mod gl_tests {
    use super::*;
    use crate::shader::source::validate;
    use crate::testing::{apis_under_test, Driver, EglHarness};

    /// A fixed 2×2 32-bit buffer A and a pane-sized 16-bit buffer B.
    const TWO_BUFFERS: &str = "#pragma tililix\n#pragma tililix buffer A size 2x2 precision 32\n\
        vec4 bufferA(vec2 p) { return vec4(0.0); }\n\
        vec4 bufferB(vec2 p) { return vec4(0.0); }\n\
        vec4 background(vec2 p, vec4 c) { return c; }\n";

    fn layout(text: &str) -> TililixLayout {
        *validate(text.as_bytes().to_vec())
            .expect("valid Tililix text")
            .tililix()
            .expect("marked")
    }

    /// Buffer `index`'s newest picture, read back as floats.
    fn read_newest(gl: &Gl, buffers: &SlotBuffers, index: usize) -> Vec<f32> {
        let pair = buffers.pairs[index].as_ref().expect("made");
        let target = &pair.targets[pair.newest];
        gl.raw().bind_framebuffer(Some(target.framebuffer()));
        let read = gl.raw().read_rgba_f32(pair.size).expect("read-back");
        gl.raw().bind_framebuffer(None);
        read
    }

    #[test]
    fn buffers_are_made_once_cleared_to_zero_with_counters_at_zero() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let gl = h.gl();
            let mut buffers = SlotBuffers::default();
            let made = buffers
                .ensure(gl, &layout(TWO_BUFFERS), (40, 30), 4096)
                .expect("made");
            let bytes = 2 * (2 * 2 * 16) + 2 * (40 * 30 * 8);
            assert_eq!(made, Made { textures: 4, bytes }, "{api:?}");
            assert_eq!((buffers.textures(), buffers.bytes()), (4, bytes));
            assert_eq!(buffers.frames(), [0; 4]);
            assert_eq!(read_newest(gl, &buffers, 0), vec![0.0; 16], "{api:?}");
            let again = buffers.ensure(gl, &layout(TWO_BUFFERS), (40, 30), 4096);
            assert_eq!(again.expect("kept"), Made::default(), "{api:?}");
            buffers.delete_all(gl.raw());
            assert_eq!(buffers.textures(), 0);
            gl.check_error().expect("no GL error");
        }
    }

    #[test]
    fn a_draw_goes_to_the_older_texture_and_drew_makes_it_the_newest() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let gl = h.gl();
            let mut buffers = SlotBuffers::default();
            buffers
                .ensure(gl, &layout(TWO_BUFFERS), (40, 30), 4096)
                .expect("made");
            let before = buffers.newest()[0];
            assert_eq!(buffers.begin_draw(gl.raw(), 0), Some((2, 2)));
            gl.raw().clear([0.25, 0.5, 0.75, 1.0]);
            gl.raw().bind_framebuffer(None);
            assert_eq!(buffers.newest()[0], before, "{api:?}: not yet swapped");
            buffers.drew(0);
            assert_ne!(buffers.newest()[0], before, "{api:?}");
            assert_eq!(buffers.frames(), [1, 0, 0, 0], "{api:?}: only A counted");
            assert_eq!(
                read_newest(gl, &buffers, 0),
                [0.25, 0.5, 0.75, 1.0].repeat(4)
            );
            assert_eq!(buffers.begin_draw(gl.raw(), 2), None, "no buffer C");
            buffers.delete_all(gl.raw());
        }
    }

    #[test]
    fn a_cell_area_change_remakes_only_the_pane_sized_buffer() {
        let h = EglHarness::new(apis_under_test()[0], Driver::Software).expect("EGL");
        let gl = h.gl();
        let mut buffers = SlotBuffers::default();
        buffers
            .ensure(gl, &layout(TWO_BUFFERS), (40, 30), 4096)
            .expect("made");
        for _ in 0..2 {
            buffers.drew(0);
            buffers.drew(1);
        }
        assert_eq!(buffers.frames(), [2, 2, 0, 0]);
        let made = buffers
            .ensure(gl, &layout(TWO_BUFFERS), (41, 30), 4096)
            .expect("remade");
        assert_eq!(
            made,
            Made {
                textures: 2,
                bytes: 2 * 41 * 30 * 8
            }
        );
        assert_eq!(
            buffers.frames(),
            [2, 0, 0, 0],
            "the small buffer keeps counting"
        );
        buffers.delete_all(gl.raw());
    }

    #[test]
    fn hiding_keeps_fixed_buffers_only() {
        let h = EglHarness::new(apis_under_test()[0], Driver::Software).expect("EGL");
        let gl = h.gl();
        let mut buffers = SlotBuffers::default();
        buffers
            .ensure(gl, &layout(TWO_BUFFERS), (40, 30), 4096)
            .expect("made");
        buffers.drew(0);
        buffers.drew(1);
        buffers.free_pane_sized(gl.raw());
        assert_eq!((buffers.textures(), buffers.bytes()), (2, 2 * 2 * 2 * 16));
        assert_eq!(buffers.frames(), [1, 0, 0, 0]);
        assert!(buffers.newest()[1].is_none());
        buffers.delete_all(gl.raw());
    }

    #[test]
    fn a_buffer_over_the_card_size_is_too_large() {
        let h = EglHarness::new(apis_under_test()[0], Driver::Software).expect("EGL");
        let gl = h.gl();
        let mut buffers = SlotBuffers::default();
        let made = buffers.ensure(gl, &layout(TWO_BUFFERS), (40, 30), 32);
        assert!(matches!(made, Err(BufferError::TooLarge('B'))), "{made:?}");
        assert_eq!(buffers.textures(), 2, "buffer A was made before B failed");
        buffers.delete_all(gl.raw());
    }

    #[test]
    fn an_allocation_out_of_memory_frees_the_texture_and_drains_the_queue() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let gl = h.gl();
            gl.refuse_float_textures(true);
            // Pending before the allocation: an unrelated error must not mask running out.
            gl.raw().enable(0xFFFF);
            let mut buffers = SlotBuffers::default();
            let made = buffers.ensure(gl, &layout(TWO_BUFFERS), (40, 30), 4096);
            gl.refuse_float_textures(false);
            assert!(
                matches!(made, Err(BufferError::OutOfMemory)),
                "{api:?}: {made:?}"
            );
            assert_eq!(buffers.textures(), 0, "{api:?}");
            gl.check_error().expect("the allocation drained the queue");
        }
    }

    #[test]
    fn refused_allocations_report_out_of_memory_and_hold_nothing() {
        let h = EglHarness::new(apis_under_test()[0], Driver::Software).expect("EGL");
        let gl = h.gl();
        gl.refuse_float_textures(true);
        let mut buffers = SlotBuffers::default();
        let made = buffers.ensure(gl, &layout(TWO_BUFFERS), (40, 30), 4096);
        gl.refuse_float_textures(false);
        assert!(matches!(made, Err(BufferError::OutOfMemory)), "{made:?}");
        assert_eq!(buffers.textures(), 0);
    }
}
