//! Letter moves, warps and the moved cursor of a shaded pane: the shift sums the glyph
//! vertex stage adds, the warp passes over the text and cursor pictures, and the cursor track
//! that carries the moved cursor into the uniform blocks on the GPU, with no CPU wait.
//!
//! Owner thread; the context is current for every call taking `&Gl`. No `Drop`: `hide` frees,
//! `context_lost` forgets.

use glow::{NativeBuffer, NativeFramebuffer, NativeTexture};
use tililix_vt::snapshot::Snapshot;

use super::rows;
use crate::ffi::epoxy_gl::{RawGl, TexelFormat};
use crate::gl::targets::check_size;
use crate::gl::{Gl, GlApi};
use crate::shader::tililix::TililixFunction;
use crate::shader::uniforms::ShaderUniforms;
use crate::types::{FrameStats, GlError, SlotId};

/// Unit of `_tl_shift_in`, the shift sum the `moveLetter` wrapper adds to.
const SHIFT_IN_UNIT: u32 = 10;
/// Units of `_tl_warp_text` and `_tl_warp_cursor`, the pictures the `warp` wrapper samples.
const WARP_TEXT_UNIT: u32 = 11;
const WARP_CURSOR_UNIT: u32 = 12;
/// Byte offsets of `iCurrentCursor`, `iPreviousCursor` (`Globals`) and `tililixCursorMoved`
/// (`TililixPane`).
const CURRENT_CURSOR: u32 = 208;
const PREVIOUS_CURSOR: u32 = 224;
const CURSOR_MOVED: u32 = 48;
/// The track: this frame's moved vector, last frame's, and the previous one at the last real
/// cursor change.
const TRACK_CURRENT: u32 = 0;
const TRACK_LAST: u32 = 16;
const TRACK_PREVIOUS: u32 = 32;
const TRACK_BYTES: usize = 48;
/// One vec4.
const VEC4: u32 = 16;
/// Bytes per texel: RG32F shift sums, SRGB8_ALPHA8 pictures, the RGBA32F track texel.
const SHIFT_TEXEL_BYTES: u64 = 8;
const PICTURE_TEXEL_BYTES: u64 = 4;
const TRACK_TEXEL_BYTES: u64 = 16;

/// One frame's inputs of the move stage, built by the stack frame.
pub(crate) struct MoveFrame<'a> {
    /// The cell area, device px: the warp targets' size.
    pub(crate) cell_area: (u32, u32),
    /// Slots whose shader has `moveLetter`, list order.
    pub(crate) letters: &'a [SlotId],
    /// Slots whose shader has `warp`, list order.
    pub(crate) warps: &'a [SlotId],
    /// This frame's Ghostty uniforms: the real (unmoved) cursor.
    pub(crate) uniforms: &'a ShaderUniforms,
    /// The view: grid size and the cursor's cell.
    pub(crate) snapshot: &'a Snapshot,
    /// This frame's `Globals` and `TililixPane`, already written; the GPU copies the moved
    /// cursor into them.
    pub(crate) globals: NativeBuffer,
    pub(crate) pane: NativeBuffer,
    /// Check GL errors after every step (the diagnostic frame).
    pub(crate) diagnose: bool,
}

/// Binds everything a Tililix pass of `slot` reads for `function` at the target size `(w, h)`,
/// its program in use (`PaneStack::bind_step`); the move stage then binds its own units over it.
pub(crate) type BindStep<'b> =
    dyn FnMut(SlotId, TililixFunction, (u32, u32)) -> Result<(), GlError> + 'b;

/// A failure of the move stage; `slot` is the shader to blame, None for pane-wide targets.
#[derive(Debug)]
pub(crate) struct StepError {
    pub(crate) slot: Option<SlotId>,
    pub(crate) error: GlError,
}

impl StepError {
    /// A pane-wide failure (targets, the cursor track).
    fn pane(error: GlError) -> Self {
        Self { slot: None, error }
    }

    /// A failure of `slot`'s pass.
    fn of(slot: SlotId, error: GlError) -> Self {
        Self {
            slot: Some(slot),
            error,
        }
    }
}

/// A GL target this module frees by hand.
trait Target {
    fn delete(self, raw: &RawGl);
}

/// A float render target and its FBO, nearest filtering (complete without float filtering).
#[derive(Debug)]
struct FloatTarget {
    texture: NativeTexture,
    framebuffer: NativeFramebuffer,
}

impl FloatTarget {
    /// `texel` (RG32F, RGBA32F) at `size`; nothing stays allocated on failure.
    fn new(gl: &Gl, what: &str, texel: TexelFormat, size: (u32, u32)) -> Result<Self, GlError> {
        check_size(gl, what, size)?;
        let raw = gl.raw();
        let texture = raw.texture_new_typed(texel, size, glow::NEAREST, None)?;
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
}

impl Target for FloatTarget {
    fn delete(self, raw: &RawGl) {
        raw.framebuffer_delete(self.framebuffer);
        raw.texture_delete(self.texture);
    }
}

/// The text and cursor pictures one warp pass writes together (attachments 0 and 1):
/// SRGB8_ALPHA8, linear filtering, as the pictures the layers read.
#[derive(Debug)]
struct WarpTarget {
    text: NativeTexture,
    cursor: NativeTexture,
    framebuffer: NativeFramebuffer,
}

impl WarpTarget {
    /// Both pictures at `size`; nothing stays allocated on failure.
    fn new(gl: &Gl, size: (u32, u32)) -> Result<Self, GlError> {
        check_size(gl, "warp target", size)?;
        let raw = gl.raw();
        let picture = || raw.texture_new_typed(TexelFormat::SRGB8_ALPHA8, size, glow::LINEAR, None);
        let text = picture()?;
        let cursor = picture().inspect_err(|_| raw.texture_delete(text))?;
        match raw.framebuffer_for_many(&[text, cursor]) {
            Ok(framebuffer) => Ok(Self {
                text,
                cursor,
                framebuffer,
            }),
            Err(err) => {
                raw.texture_delete(text);
                raw.texture_delete(cursor);
                Err(err)
            }
        }
    }
}

impl Target for WarpTarget {
    fn delete(self, raw: &RawGl) {
        raw.framebuffer_delete(self.framebuffer);
        raw.texture_delete(self.text);
        raw.texture_delete(self.cursor);
    }
}

/// Two targets of one size, ping-ponged by the passes.
#[derive(Debug)]
struct Pair<T: Target> {
    size: (u32, u32),
    targets: [T; 2],
}

impl<T: Target> Pair<T> {
    /// Two targets from `make`; the first is freed when the second fails.
    fn new(
        raw: &RawGl,
        size: (u32, u32),
        make: impl Fn() -> Result<T, GlError>,
    ) -> Result<Self, GlError> {
        let first = make()?;
        match make() {
            Ok(second) => Ok(Self {
                size,
                targets: [first, second],
            }),
            Err(err) => {
                first.delete(raw);
                Err(err)
            }
        }
    }

    fn delete(self, raw: &RawGl) {
        self.targets.into_iter().for_each(|t| t.delete(raw));
    }
}

/// The cursor track: the 1×1 RGBA32F target of its pass (the context's `StackPrograms::track`),
/// the pack buffer that target is read into, and the 48-byte track.
#[derive(Debug)]
struct Track {
    target: FloatTarget,
    pack: NativeBuffer,
    buffer: NativeBuffer,
}

impl Track {
    /// Nothing stays allocated on failure.
    fn new(gl: &Gl) -> Result<Self, GlError> {
        let raw = gl.raw();
        let target = FloatTarget::new(gl, "cursor track", TexelFormat::RGBA32F, (1, 1))?;
        let buffers = raw.pack_buffer_new(VEC4).and_then(|pack| {
            raw.uniform_buffer_new(TRACK_BYTES)
                .map(|track| (pack, track))
                .inspect_err(|_| raw.buffer_delete(pack))
        });
        match buffers {
            Ok((pack, buffer)) => Ok(Self {
                target,
                pack,
                buffer,
            }),
            Err(err) => {
                target.delete(raw);
                Err(err)
            }
        }
    }

    fn delete(self, raw: &RawGl) {
        raw.buffer_delete(self.buffer);
        raw.buffer_delete(self.pack);
        self.target.delete(raw);
    }
}

/// Letter-move, warp and cursor-track state of one pane. Every frame allocates what its stack
/// needs and frees the rest.
#[derive(Debug, Default)]
pub(crate) struct Moves {
    /// cols × rows RG32F shift sums; only with `moveLetter`.
    shift: Option<Pair<FloatTarget>>,
    /// Warped picture pairs at the cell-area size; only with `warp`.
    warp: Option<Pair<WarpTarget>>,
    /// Only with `moveLetter`.
    track: Option<Track>,
    /// This frame's shift sums, once `shift` ran.
    shift_out: Option<NativeTexture>,
    /// The track holds last frame's moved cursor: the previous frame finished its letter moves.
    tracking: bool,
    /// This frame started the track from the real cursor.
    fresh: bool,
    /// The real cursor's (vector, colour, change time) at the last frame.
    seen: Option<([f32; 4], [f32; 4], f32)>,
    /// The CPU saw a real cursor change this frame (cell, shape or colour).
    changed: bool,
}

impl Moves {
    /// Before the buffers, after `Globals` and `TililixPane` are written: allocates what the
    /// frame's steps need and frees the rest. With letter moves the blocks then hold last
    /// frame's moved cursor (`iCurrentCursor`, `tililixCursorMoved`) and the previous one at
    /// the last real change (`iPreviousCursor`), so buffers, `moveLetter` and `warp` read the
    /// cursor as last drawn. Without, nothing is copied: the CPU values are exact.
    pub(crate) fn begin(
        &mut self,
        gl: &Gl,
        frame: &MoveFrame<'_>,
        stats: &mut FrameStats,
    ) -> Result<(), StepError> {
        let u = frame.uniforms;
        let seen = (
            u.current_cursor,
            u.current_cursor_color,
            u.time_cursor_change,
        );
        self.changed = self.seen.is_some_and(|last| last != seen);
        self.seen = Some(seen);
        self.shift_out = None;
        if let (Some(&slot), false) = (frame.letters.first(), gl.caps().float_targets) {
            return Err(StepError::of(
                slot,
                GlError::Other("letter moves need float render targets".to_owned()),
            ));
        }
        self.allocate(gl, frame, stats).map_err(StepError::pane)?;
        self.fresh = !self.tracking;
        self.tracking = false;
        let Some(track) = &self.track else {
            return Ok(());
        };
        let raw = gl.raw();
        if self.fresh {
            raw.uniform_buffer_write(
                track.buffer,
                &track_bytes(u.current_cursor, u.previous_cursor),
            );
        }
        for (from, to, at) in [
            (TRACK_LAST, frame.globals, CURRENT_CURSOR),
            (TRACK_PREVIOUS, frame.globals, PREVIOUS_CURSOR),
            (TRACK_LAST, frame.pane, CURSOR_MOVED),
        ] {
            raw.copy_buffer_sub_data(track.buffer, from, to, at, VEC4)
                .map_err(StepError::pane)?;
        }
        Ok(())
    }

    /// Shift targets and track with letter moves, warp targets with warps, at the frame's
    /// sizes; whatever the frame does not use is freed.
    fn allocate(
        &mut self,
        gl: &Gl,
        frame: &MoveFrame<'_>,
        stats: &mut FrameStats,
    ) -> Result<(), GlError> {
        let raw = gl.raw();
        let grid = grid_size(frame.snapshot);
        let (letters, warps) = (!frame.letters.is_empty(), !frame.warps.is_empty());
        drop_unless(&mut self.shift, raw, |p| letters && p.size == grid);
        drop_unless(&mut self.warp, raw, |p| warps && p.size == frame.cell_area);
        if !letters {
            if let Some(track) = self.track.take() {
                track.delete(raw);
            }
        }
        if letters && self.shift.is_none() {
            let make = || FloatTarget::new(gl, "shift target", TexelFormat::RG32F, grid);
            self.shift = Some(Pair::new(raw, grid, make)?);
            allocated(stats, 2, 2 * texels(grid) * SHIFT_TEXEL_BYTES);
        }
        if letters && self.track.is_none() {
            self.track = Some(Track::new(gl)?);
            allocated(stats, 1, TRACK_TEXEL_BYTES);
        }
        if warps && self.warp.is_none() {
            let make = || WarpTarget::new(gl, frame.cell_area);
            self.warp = Some(Pair::new(raw, frame.cell_area, make)?);
            allocated(stats, 4, 4 * texels(frame.cell_area) * PICTURE_TEXEL_BYTES);
        }
        Ok(())
    }

    /// After the buffers: the shift sums cleared to 0, then one pass per `moveLetter` step in
    /// list order, each adding its result to the previous sum. Returns the sums for the glyph
    /// stage (None without letter moves) and the passes drawn. In a diagnostic frame, an error
    /// pending before a pass is blamed on no slot, one found after it on its slot.
    pub(crate) fn shift(
        &mut self,
        gl: &Gl,
        frame: &MoveFrame<'_>,
        bind: &mut BindStep<'_>,
    ) -> Result<(Option<NativeTexture>, u32), StepError> {
        let Some(shift) = self.shift.as_ref().filter(|_| !frame.letters.is_empty()) else {
            return Ok((None, 0));
        };
        let raw = gl.raw();
        raw.bind_vertex_array(Some(gl.vao()));
        raw.no_attribs();
        raw.disable(glow::BLEND);
        raw.viewport(shift.size);
        raw.bind_framebuffer(Some(shift.targets[0].framebuffer));
        raw.clear([0.0; 4]);
        let mut read = 0;
        let mut failed = None;
        for &slot in frame.letters {
            if let Err(err) = drain_before_pass(gl, frame) {
                failed = Some(err);
                break;
            }
            let write = 1 - read;
            raw.bind_framebuffer(Some(shift.targets[write].framebuffer));
            if let Err(err) = bind(slot, TililixFunction::MoveLetter, shift.size) {
                failed = Some(StepError::of(slot, err));
                break;
            }
            raw.bind_texture_unit(SHIFT_IN_UNIT, shift.targets[read].texture);
            raw.draw_fullscreen_triangle();
            read = write;
            if frame.diagnose {
                if let Err(err) = gl.check_error() {
                    failed = Some(StepError::of(slot, err));
                    break;
                }
            }
        }
        raw.use_program(None);
        raw.bind_framebuffer(None);
        if let Some(err) = failed {
            return Err(err);
        }
        self.shift_out = Some(shift.targets[read].texture);
        Ok((self.shift_out, count(frame.letters.len())))
    }

    /// After the pictures: one pass per `warp` step in list order, each reading the previous
    /// (text, cursor) pictures where its `warp` says and writing both. Returns the pictures
    /// every later step reads (`pictures` itself without warps) and the passes drawn. Errors
    /// are attributed as in `shift`.
    pub(crate) fn warp(
        &mut self,
        gl: &Gl,
        frame: &MoveFrame<'_>,
        bind: &mut BindStep<'_>,
        pictures: (NativeTexture, NativeTexture),
    ) -> Result<((NativeTexture, NativeTexture), u32), StepError> {
        let Some(warp) = self.warp.as_ref().filter(|_| !frame.warps.is_empty()) else {
            return Ok((pictures, 0));
        };
        let raw = gl.raw();
        let desktop = gl.caps().api == GlApi::Gl33Core;
        raw.bind_vertex_array(Some(gl.vao()));
        raw.no_attribs();
        raw.disable(glow::BLEND);
        if desktop {
            raw.enable(glow::FRAMEBUFFER_SRGB);
        }
        raw.viewport(warp.size);
        let mut input = pictures;
        let mut failed = None;
        for (i, &slot) in frame.warps.iter().enumerate() {
            if let Err(err) = drain_before_pass(gl, frame) {
                failed = Some(err);
                break;
            }
            let out = &warp.targets[i % 2];
            raw.bind_framebuffer(Some(out.framebuffer));
            if let Err(err) = bind(slot, TililixFunction::Warp, warp.size) {
                failed = Some(StepError::of(slot, err));
                break;
            }
            raw.bind_texture_unit(WARP_TEXT_UNIT, input.0);
            raw.bind_texture_unit(WARP_CURSOR_UNIT, input.1);
            raw.draw_fullscreen_triangle();
            input = (out.text, out.cursor);
            if frame.diagnose {
                if let Err(err) = gl.check_error() {
                    failed = Some(StepError::of(slot, err));
                    break;
                }
            }
        }
        if desktop {
            raw.disable(glow::FRAMEBUFFER_SRGB);
        }
        raw.use_program(None);
        raw.bind_framebuffer(None);
        match failed {
            Some(err) => Err(err),
            None => Ok((input, count(frame.warps.len()))),
        }
    }

    /// After the warps, with letter moves: one built-in pass writes the real cursor vector
    /// plus its lead cell's shift; the GPU copies it into `iCurrentCursor` and
    /// `tililixCursorMoved` (and `iPreviousCursor` after a real change), so the layers and
    /// Ghostty passes read the cursor where it is drawn. Returns the draw calls (0 or 1).
    pub(crate) fn finish(&mut self, gl: &Gl, frame: &MoveFrame<'_>) -> Result<u32, StepError> {
        let (Some(track), Some(shift)) = (self.track.as_ref(), self.shift_out) else {
            return Ok(0);
        };
        let program = gl.stack_programs().map_err(StepError::pane)?;
        let raw = gl.raw();
        raw.bind_framebuffer(Some(track.target.framebuffer));
        raw.viewport((1, 1));
        raw.disable(glow::BLEND);
        raw.bind_vertex_array(Some(gl.vao()));
        raw.no_attribs();
        raw.use_program(Some(program.track));
        raw.bind_texture_unit(0, shift);
        raw.uniform_vec4(program.track_cursor.as_ref(), frame.uniforms.current_cursor);
        let cell =
            cursor_lead(frame.snapshot).map_or([-1.0, -1.0], |(col, row)| [col as f32, row as f32]);
        raw.uniform_vec2(program.track_cell.as_ref(), cell);
        raw.draw_fullscreen_triangle();
        let read = raw.read_pixels_to_buffer(track.pack, (1, 1));
        raw.use_program(None);
        raw.bind_framebuffer(None);
        read.map_err(StepError::pane)?;
        let copy = |src, from, dst, at| {
            raw.copy_buffer_sub_data(src, from, dst, at, VEC4)
                .map_err(StepError::pane)
        };
        copy(track.pack, 0, track.buffer, TRACK_CURRENT)?;
        if self.changed && !self.fresh {
            copy(track.buffer, TRACK_LAST, track.buffer, TRACK_PREVIOUS)?;
        }
        copy(track.buffer, TRACK_CURRENT, frame.globals, CURRENT_CURSOR)?;
        copy(track.buffer, TRACK_PREVIOUS, frame.globals, PREVIOUS_CURSOR)?;
        copy(track.buffer, TRACK_CURRENT, frame.pane, CURSOR_MOVED)?;
        copy(track.buffer, TRACK_CURRENT, track.buffer, TRACK_LAST)?;
        if frame.diagnose {
            gl.check_error().map_err(StepError::pane)?;
        }
        self.tracking = true;
        Ok(1)
    }

    /// GL textures held.
    pub(crate) fn textures(&self) -> u32 {
        2 * u32::from(self.shift.is_some())
            + 4 * u32::from(self.warp.is_some())
            + u32::from(self.track.is_some())
    }

    /// GPU bytes of those textures.
    pub(crate) fn texture_bytes(&self) -> u64 {
        self.shift
            .as_ref()
            .map_or(0, |p| 2 * texels(p.size) * SHIFT_TEXEL_BYTES)
            + self
                .warp
                .as_ref()
                .map_or(0, |p| 4 * texels(p.size) * PICTURE_TEXEL_BYTES)
            + self.track.as_ref().map_or(0, |_| TRACK_TEXEL_BYTES)
    }

    /// GPU bytes of the pack buffer and the track.
    pub(crate) fn buffer_bytes(&self) -> u64 {
        self.track
            .as_ref()
            .map_or(0, |_| u64::from(VEC4) + TRACK_BYTES as u64)
    }

    /// Hidden, or a frame without a Tililix step: frees every target and the track; the next
    /// frame with letter moves starts the track again from the real cursor, so nothing moved
    /// before the pause reaches the uniform blocks.
    pub(crate) fn hide(&mut self, gl: &Gl) {
        let raw = gl.raw();
        if let Some(pair) = self.shift.take() {
            pair.delete(raw);
        }
        if let Some(pair) = self.warp.take() {
            pair.delete(raw);
        }
        if let Some(track) = self.track.take() {
            track.delete(raw);
        }
        self.shift_out = None;
        self.tracking = false;
    }

    /// The context is gone: forgets every handle without a GL call.
    pub(crate) fn context_lost(&mut self) {
        self.shift = None;
        self.warp = None;
        self.track = None;
        self.shift_out = None;
        self.tracking = false;
    }
}

/// In a diagnostic frame, right before a user pass: an error still pending comes from built-in
/// work since the last check (pictures, Kitty images, the grid upload, targets), so it is
/// returned unattributed rather than blamed on the pass about to run.
fn drain_before_pass(gl: &Gl, frame: &MoveFrame<'_>) -> Result<(), StepError> {
    if !frame.diagnose {
        return Ok(());
    }
    gl.check_error().map_err(StepError::pane)
}

/// Frees `slot`'s pair unless `keep` accepts it.
fn drop_unless<T: Target>(
    slot: &mut Option<Pair<T>>,
    raw: &RawGl,
    keep: impl Fn(&Pair<T>) -> bool,
) {
    if slot.as_ref().is_some_and(|p| !keep(p)) {
        if let Some(pair) = slot.take() {
            pair.delete(raw);
        }
    }
}

/// (cols, rows) of the view.
fn grid_size(snapshot: &Snapshot) -> (u32, u32) {
    (count(snapshot.cols()), count(snapshot.rows()))
}

/// The cursor's lead cell (col, row): its own, or the first half of the wide character whose
/// second half it is on; None outside the grid.
fn cursor_lead(snapshot: &Snapshot) -> Option<(u32, u32)> {
    let c = snapshot
        .cursor()
        .filter(|c| c.row < snapshot.rows() && c.col < snapshot.cols())?;
    let col = rows::lead_col(snapshot.screen().row(c.row), c.col);
    Some((count(col), count(c.row)))
}

/// The track's first content: current and last = the real cursor, previous = Ghostty's.
fn track_bytes(current: [f32; 4], previous: [f32; 4]) -> [u8; TRACK_BYTES] {
    let mut out = [0; TRACK_BYTES];
    for (k, v) in [current, current, previous].iter().flatten().enumerate() {
        out[4 * k..4 * k + 4].copy_from_slice(&v.to_ne_bytes());
    }
    out
}

/// Records `textures` new textures of `bytes` in the frame's counters.
fn allocated(stats: &mut FrameStats, textures: u32, bytes: u64) {
    stats.texture_allocations += textures;
    stats.texture_bytes_allocated += bytes;
}

fn texels(size: (u32, u32)) -> u64 {
    u64::from(size.0) * u64::from(size.1)
}

/// Saturating `usize` to `u32`.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader::inputs::TILILIX_PANE_MEMBERS;
    use crate::shader::uniforms::STD140_MEMBERS;

    #[test]
    fn cursor_offsets_match_the_member_tables() {
        assert!(STD140_MEMBERS.contains(&("iCurrentCursor", CURRENT_CURSOR as usize)));
        assert!(STD140_MEMBERS.contains(&("iPreviousCursor", PREVIOUS_CURSOR as usize)));
        assert!(TILILIX_PANE_MEMBERS.contains(&("tililixCursorMoved", CURSOR_MOVED as usize)));
    }

    #[test]
    fn the_track_starts_at_the_real_cursor() {
        let bytes = track_bytes([1.0, 2.0, 3.0, 4.0], [5.0, 6.0, 7.0, 8.0]);
        let floats: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_ne_bytes(*b))
            .collect();
        assert_eq!(
            floats,
            [1.0, 2.0, 3.0, 4.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]
        );
    }
}

#[cfg(all(test, feature = "test-egl"))]
mod gl_tests {
    use tililix_vt::Terminal;

    use super::*;
    use crate::gl::shader_prefix;
    use crate::shader::inputs::TILILIX_PANE_SIZE;
    use crate::shader::uniforms::STD140_SIZE;
    use crate::testing::{apis_under_test, Driver, EglHarness};

    const AREA: (u32, u32) = (80, 40);
    /// One triangle covering the viewport.
    const VERT: &str = include_str!("../gl/shaders/final.vert.glsl");

    /// A `rows` × `cols` view, cursor at its origin.
    fn view(rows: usize, cols: usize) -> Snapshot {
        let mut term = Terminal::new(rows, cols, 0).expect("terminal");
        let mut snap = Snapshot::new();
        let render = term.render_handle();
        {
            let mut guard = render.lock();
            term.begin_snapshot(&mut guard, &mut snap);
            guard.finish_snapshot(&mut snap);
        }
        snap
    }

    /// `Globals` and `TililixPane` stand-ins.
    fn blocks(raw: &RawGl) -> (NativeBuffer, NativeBuffer) {
        (
            raw.uniform_buffer_new(STD140_SIZE).expect("globals"),
            raw.uniform_buffer_new(TILILIX_PANE_SIZE).expect("pane"),
        )
    }

    /// A pass writing (3, −4) everywhere, standing in for a Tililix program.
    fn constant(h: &EglHarness) -> glow::NativeProgram {
        let prefix = shader_prefix(h.gl().caps().api);
        let fragment =
            "layout(location = 0) out vec4 o;\nvoid main() { o = vec4(3.0, -4.0, 0.0, 0.0); }\n";
        h.gl()
            .raw()
            .program_new(&format!("{prefix}{VERT}"), &format!("{prefix}{fragment}"))
            .expect("program")
    }

    fn frame<'a>(
        snapshot: &'a Snapshot,
        uniforms: &'a ShaderUniforms,
        letters: &'a [SlotId],
        warps: &'a [SlotId],
        (globals, pane): (NativeBuffer, NativeBuffer),
    ) -> MoveFrame<'a> {
        MoveFrame {
            cell_area: AREA,
            letters,
            warps,
            uniforms,
            snapshot,
            globals,
            pane,
            diagnose: true,
        }
    }

    #[test]
    fn letter_moves_hold_two_shift_targets_and_the_track() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let (gl, raw) = (h.gl(), h.gl().raw());
            let (snap, u, ubo) = (view(4, 10), ShaderUniforms::default(), blocks(raw));
            let program = constant(&h);
            let mut bind = |_: SlotId, _: TililixFunction, _: (u32, u32)| -> Result<(), GlError> {
                raw.use_program(Some(program));
                Ok(())
            };
            let mut moves = Moves::default();
            let mut stats = FrameStats::default();
            let letters = [SlotId(1), SlotId(2)];
            let f = frame(&snap, &u, &letters, &[], ubo);
            moves.begin(gl, &f, &mut stats).expect("begin");
            let (shift, draws) = moves.shift(gl, &f, &mut bind).expect("shift");
            assert!(shift.is_some(), "{api:?}");
            assert_eq!(draws, 2, "{api:?}");
            assert_eq!(
                (
                    moves.textures(),
                    moves.texture_bytes(),
                    moves.buffer_bytes()
                ),
                (3, 2 * 40 * 8 + 16, 64),
                "{api:?}"
            );
            assert_eq!(stats.texture_allocations, 3, "{api:?}");
            gl.check_error().expect("no GL error");
            let none = frame(&snap, &u, &[], &[], ubo);
            moves.begin(gl, &none, &mut stats).expect("begin");
            assert_eq!(moves.shift(gl, &none, &mut bind).expect("shift"), (None, 0));
            assert_eq!(
                moves.textures(),
                0,
                "{api:?}: a frame without moves frees them"
            );
        }
    }

    #[test]
    fn hide_frees_everything_and_context_loss_forgets_it() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let (gl, raw) = (h.gl(), h.gl().raw());
            let (snap, u, ubo) = (view(4, 10), ShaderUniforms::default(), blocks(raw));
            let slots = [SlotId(1)];
            let f = frame(&snap, &u, &slots, &slots, ubo);
            let mut moves = Moves::default();
            moves
                .begin(gl, &f, &mut FrameStats::default())
                .expect("begin");
            assert_eq!(moves.textures(), 7, "{api:?}");
            moves.hide(gl);
            assert_eq!((moves.textures(), moves.buffer_bytes()), (0, 0), "{api:?}");
            moves
                .begin(gl, &f, &mut FrameStats::default())
                .expect("begin");
            assert_eq!(moves.textures(), 7, "{api:?}: recreated after hide");
            moves.context_lost();
            assert_eq!(moves.textures(), 0, "{api:?}");
            gl.check_error().expect("no GL error");
        }
    }

    #[test]
    fn warps_write_the_picture_pairs_in_turn() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let (gl, raw) = (h.gl(), h.gl().raw());
            let (snap, u, ubo) = (view(4, 10), ShaderUniforms::default(), blocks(raw));
            let program = constant(&h);
            let mut bind = |_: SlotId, _: TililixFunction, _: (u32, u32)| -> Result<(), GlError> {
                raw.use_program(Some(program));
                Ok(())
            };
            let picture = || {
                raw.texture_new_typed(TexelFormat::SRGB8_ALPHA8, AREA, glow::LINEAR, None)
                    .expect("picture")
            };
            let pictures = (picture(), picture());
            let warps = [SlotId(1), SlotId(2), SlotId(3)];
            let f = frame(&snap, &u, &[], &warps, ubo);
            let mut moves = Moves::default();
            moves
                .begin(gl, &f, &mut FrameStats::default())
                .expect("begin");
            assert_eq!(
                (moves.textures(), moves.texture_bytes()),
                (4, 4 * 80 * 40 * 4),
                "{api:?}"
            );
            let (out, draws) = moves.warp(gl, &f, &mut bind, pictures).expect("warp");
            assert_eq!(draws, 3, "{api:?}");
            assert_ne!(out, pictures, "{api:?}: the last warp wrote a warp target");
            gl.check_error().expect("no GL error");
            let none = frame(&snap, &u, &[], &[], ubo);
            moves
                .begin(gl, &none, &mut FrameStats::default())
                .expect("begin");
            assert_eq!(
                moves.warp(gl, &none, &mut bind, pictures).expect("warp"),
                (pictures, 0)
            );
            assert_eq!(moves.textures(), 0, "{api:?}");
        }
    }

    #[test]
    fn the_track_pass_runs_and_copies_without_gl_errors() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let (gl, raw) = (h.gl(), h.gl().raw());
            let (snap, u, ubo) = (view(4, 10), ShaderUniforms::default(), blocks(raw));
            let program = constant(&h);
            let mut bind = |_: SlotId, _: TililixFunction, _: (u32, u32)| -> Result<(), GlError> {
                raw.use_program(Some(program));
                Ok(())
            };
            let letters = [SlotId(1)];
            let f = frame(&snap, &u, &letters, &[], ubo);
            let mut moves = Moves::default();
            for _ in 0..2 {
                moves
                    .begin(gl, &f, &mut FrameStats::default())
                    .expect("begin");
                moves.shift(gl, &f, &mut bind).expect("shift");
                assert_eq!(moves.finish(gl, &f).expect("finish"), 1, "{api:?}");
            }
            gl.check_error().expect("no GL error");
            let none = frame(&snap, &u, &[], &[], ubo);
            moves
                .begin(gl, &none, &mut FrameStats::default())
                .expect("begin");
            assert_eq!(moves.finish(gl, &none).expect("finish"), 0, "{api:?}");
        }
    }

    #[test]
    fn an_error_pending_before_a_move_pass_is_blamed_on_no_slot() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let (gl, raw) = (h.gl(), h.gl().raw());
            let (snap, u, ubo) = (view(4, 10), ShaderUniforms::default(), blocks(raw));
            let program = constant(&h);
            let mut bind = |_: SlotId, _: TililixFunction, _: (u32, u32)| -> Result<(), GlError> {
                raw.use_program(Some(program));
                Ok(())
            };
            let picture = || {
                raw.texture_new_typed(TexelFormat::SRGB8_ALPHA8, AREA, glow::LINEAR, None)
                    .expect("picture")
            };
            let pictures = (picture(), picture());
            let slots = [SlotId(1)];
            let f = frame(&snap, &u, &slots, &slots, ubo);
            let mut moves = Moves::default();
            moves
                .begin(gl, &f, &mut FrameStats::default())
                .expect("begin");
            // Left by earlier built-in work (pictures, images, the grid upload).
            raw.enable(0xFFFF);
            let shift = moves.shift(gl, &f, &mut bind).map(|_| ());
            assert!(
                matches!(shift, Err(StepError { slot: None, .. })),
                "{api:?}: shift {shift:?}"
            );
            raw.enable(0xFFFF);
            let warp = moves.warp(gl, &f, &mut bind, pictures).map(|_| ());
            assert!(
                matches!(warp, Err(StepError { slot: None, .. })),
                "{api:?}: warp {warp:?}"
            );
            gl.check_error().expect("the pending errors were drained");
        }
    }

    #[test]
    fn the_track_program_is_one_per_context() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let programs = h.gl().stack_programs().expect("stack programs");
            assert_eq!(
                (
                    programs.track_cursor.is_some(),
                    programs.track_cell.is_some()
                ),
                (true, true),
                "{api:?}"
            );
            assert_eq!(h.gl().stack_programs().expect("cached"), programs);
        }
    }
}
