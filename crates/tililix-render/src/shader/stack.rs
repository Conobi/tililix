//! One pane's shader stack: the built-in programs, the frame plan, failure attribution, the
//! pane-sized pictures, per-slot state and the composite into the presentation texture. Owner
//! thread; the context is current for every call taking `&Gl`. No `Drop`: `delete` frees, a
//! lost context forgets.

use std::collections::BTreeMap;

use tililix_engine::readers::view::Viewport;

use crate::ffi::epoxy_gl::{RawGl, TexelFormat};
use crate::frame::SHADER_FAILURE_LIMIT;
use crate::gl::targets::{ColorTarget, PresentTexture, SceneTarget};
use crate::gl::{shader_prefix, Gl, GlApi};
use crate::shader::buffers::{BufferError, SlotBuffers};
use crate::shader::inputs::{shader_block, TILILIX_PANE_SIZE, TILILIX_SHADER_SIZE};
use crate::shader::library::{PassProgram, StackProgram, GLOBALS_BINDING, IMAGE_UNITS};
use crate::shader::tililix::{
    TililixFunction, TililixFunctions, MAX_IMAGES, TILILIX_PANE_BINDING, TILILIX_SHADER_BINDING,
};
use crate::shader::uniforms::STD140_SIZE;
use crate::types::{FrameKey, FrameStats, GlError, PresentMode, RenderError, SlotId, StackStep};

/// sRGB helpers the composite's encode uses.
const COMMON: &str = include_str!("../gl/shaders/common.glsl");
/// One triangle covering the viewport.
const FULLSCREEN_VERT: &str = include_str!("../gl/shaders/final.vert.glsl");
const LAY_FRAG: &str = include_str!("../gl/shaders/stack_lay.frag.glsl");
const LIMIT_FRAG: &str = include_str!("../gl/shaders/stack_limit.frag.glsl");
const ALPHA_FRAG: &str = include_str!("../gl/shaders/stack_alpha.frag.glsl");
const TRACK_FRAG: &str = include_str!("../gl/shaders/stack_track.frag.glsl");
const COMPOSITE_FRAG: &str = include_str!("../gl/shaders/composite.frag.glsl");

/// The built-in passes of a stack holding a Tililix step; one set per context, built outside
/// any frame by the library when a Tililix shader first links (`Gl::stack_programs` caches it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StackPrograms {
    /// Lays `u_src` (unit 0) over the bound target, clamped by `u_limit` (unit 1).
    pub(crate) lay: glow::NativeProgram,
    /// Writes `u_src`'s alpha (unit 0).
    pub(crate) alpha: glow::NativeProgram,
    /// The limit from `u_text` (unit 0), `u_cursor` (unit 1) and `opacity`.
    pub(crate) limit: glow::NativeProgram,
    pub(crate) opacity: Option<glow::NativeUniformLocation>,
    /// The moved cursor of letter moves: `u_cursor` plus the shift (`u_shift`, unit 0) of
    /// cell `u_cell`, into one float texel.
    pub(crate) track: glow::NativeProgram,
    pub(crate) track_cursor: Option<glow::NativeUniformLocation>,
    pub(crate) track_cell: Option<glow::NativeUniformLocation>,
}

impl StackPrograms {
    /// Compiles and links the four programs for `api`, samplers bound to their units; nothing
    /// stays allocated on failure.
    pub(crate) fn build(raw: &RawGl, api: GlApi) -> Result<Self, GlError> {
        let prefix = shader_prefix(api);
        let vertex = format!("{prefix}{FULLSCREEN_VERT}");
        let mut built = Vec::with_capacity(4);
        for (name, body) in [
            ("lay", LAY_FRAG),
            ("alpha", ALPHA_FRAG),
            ("limit", LIMIT_FRAG),
            ("cursor track", TRACK_FRAG),
        ] {
            match raw.program_new(&vertex, &format!("{prefix}{body}")) {
                Ok(id) => built.push(id),
                Err(err) => {
                    built.into_iter().for_each(|id| raw.program_delete(id));
                    return Err(match err {
                        GlError::Shader(log) => {
                            GlError::Shader(format!("stack {name} program, {log}"))
                        }
                        other => other,
                    });
                }
            }
        }
        let [lay, alpha, limit, track] = <[glow::NativeProgram; 4]>::try_from(built)
            .map_err(|_| GlError::Other("stack programs missing".to_owned()))?;
        for (program, samplers) in [
            (lay, &["u_src", "u_limit"][..]),
            (alpha, &["u_src"][..]),
            (limit, &["u_text", "u_cursor"][..]),
            (track, &["u_shift"][..]),
        ] {
            raw.use_program(Some(program));
            for (unit, name) in (0..).zip(samplers) {
                raw.uniform_i32(raw.uniform_location(program, name).as_ref(), unit);
            }
        }
        raw.use_program(None);
        Ok(Self {
            lay,
            alpha,
            limit,
            opacity: raw.uniform_location(limit, "u_opacity"),
            track,
            track_cursor: raw.uniform_location(track, "u_cursor"),
            track_cell: raw.uniform_location(track, "u_cell"),
        })
    }
}

/// The buffer functions, A to D.
const BUFFERS: [TililixFunction; 4] = [
    TililixFunction::BufferA,
    TililixFunction::BufferB,
    TililixFunction::BufferC,
    TililixFunction::BufferD,
];

/// What one step of a stack is, as the frame plan needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepKind {
    Ghostty,
    Tililix(TililixFunctions),
}

impl StepKind {
    /// The kind of a ready shader's programs.
    pub(crate) fn of(program: &StackProgram) -> Self {
        match program {
            StackProgram::Ghostty(_) => Self::Ghostty,
            StackProgram::Tililix(tililix) => Self::Tililix(tililix.layout().functions),
        }
    }
}

/// One draw of the front phase: step `step`, and whether its output alpha becomes the limit
/// (a Ghostty pass that a later Tililix `front()` follows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrontDraw {
    pub(crate) step: usize,
    pub(crate) alpha_to_limit: bool,
}

/// A Tililix stack frame's draws by phase; step indexes in list order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FramePlan {
    /// (step, buffer function): per step in list order, A to D.
    pub(crate) buffers: Vec<(usize, TililixFunction)>,
    pub(crate) background: Vec<usize>,
    pub(crate) cursor: Vec<usize>,
    /// Tililix `front()` steps and Ghostty passes together.
    pub(crate) front: Vec<FrontDraw>,
}

/// The draws of a frame whose steps are `kinds`: buffers, then `background()`, `cursor()` and
/// the front phase, each in list order.
pub(crate) fn plan(kinds: &[StepKind]) -> FramePlan {
    let mut plan = FramePlan::default();
    let mut tililix_front = Vec::new();
    for (step, kind) in kinds.iter().enumerate() {
        match kind {
            StepKind::Ghostty => {
                plan.front.push(FrontDraw {
                    step,
                    alpha_to_limit: false,
                });
                tililix_front.push(false);
            }
            StepKind::Tililix(functions) => {
                for buffer in BUFFERS {
                    if functions.has(buffer) {
                        plan.buffers.push((step, buffer));
                    }
                }
                if functions.has(TililixFunction::Background) {
                    plan.background.push(step);
                }
                if functions.has(TililixFunction::Cursor) {
                    plan.cursor.push(step);
                }
                if functions.has(TililixFunction::Front) {
                    plan.front.push(FrontDraw {
                        step,
                        alpha_to_limit: false,
                    });
                    tililix_front.push(true);
                }
            }
        }
    }
    for (k, draw) in plan.front.iter_mut().enumerate() {
        let ghostty = !tililix_front.get(k).copied().unwrap_or(false);
        let later = tililix_front
            .get(k + 1..)
            .is_some_and(|rest| rest.contains(&true));
        draw.alpha_to_limit = ghostty && later;
    }
    plan
}

/// Index (A = 0) of a buffer function; None for any other function.
pub(crate) fn buffer_index(function: TililixFunction) -> Option<usize> {
    BUFFERS.iter().position(|buffer| *buffer == function)
}

/// What one texture unit of a Tililix draw holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// The 1×1 transparent texture.
    Blank,
    /// The step's incoming picture (the cursor layer so far, for `cursor()`).
    Picture,
    Text,
    CursorPicture,
    /// The result of the `cursor()` steps.
    CursorLayer,
    /// The cell grid, or a 1×1 blank integer texture.
    Grid,
    /// The slot's buffer (A = 0), newest picture; blank when the file has no such buffer.
    Buffer(usize),
    Limit,
}

/// Units 0–12 of a draw of `function`, in the order of the program's samplers: layer
/// functions read the pictures and the limit (the cursor layer only in `front()`); buffers and
/// moves read only the grid and the buffers. Units 10–12 (shift sums, warp inputs) are blank
/// here: letter moves and warps bind them over the step's binding.
pub(crate) fn sources(function: TililixFunction) -> [Source; 13] {
    use Source::{Blank, Buffer, CursorLayer, CursorPicture, Grid, Limit, Picture, Text};
    let layer = |cursor_layer| {
        [
            Picture,
            Text,
            CursorPicture,
            cursor_layer,
            Grid,
            Buffer(0),
            Buffer(1),
            Buffer(2),
            Buffer(3),
            Limit,
            Blank,
            Blank,
            Blank,
        ]
    };
    match function {
        TililixFunction::Background | TililixFunction::Cursor => layer(Blank),
        TililixFunction::Front => layer(CursorLayer),
        _ => [
            Blank,
            Blank,
            Blank,
            Blank,
            Grid,
            Buffer(0),
            Buffer(1),
            Buffer(2),
            Buffer(3),
            Blank,
            Blank,
            Blank,
            Blank,
        ],
    }
}

/// When a value last changed; the first value seen records no change instant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ChangeClock<T> {
    last: Option<T>,
    changed_us: Option<i64>,
}

impl<T> Default for ChangeClock<T> {
    fn default() -> Self {
        Self {
            last: None,
            changed_us: None,
        }
    }
}

impl<T: Copy + PartialEq> ChangeClock<T> {
    /// Records `value` as seen at `now_us`; returns the instant of its last change, None while
    /// it never changed.
    pub(crate) fn observe(&mut self, value: T, now_us: i64) -> Option<i64> {
        if self.last.is_some_and(|last| last != value) {
            self.changed_us = Some(now_us);
        }
        self.last = Some(value);
        self.changed_us
    }
}

/// (rows between the view's bottom and the live bottom, history rows) of `viewport`.
pub(crate) fn scroll_rows(viewport: Viewport) -> (u32, u32) {
    let history = viewport.total.saturating_sub(viewport.len);
    let offset = history.saturating_sub(viewport.offset);
    let rows = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    (rows(offset), rows(history))
}

/// The `ShaderFailed` message of a slot that ran out of graphics memory.
pub const OUT_OF_MEMORY_MESSAGE: &str = "out of graphics memory";

/// The `ShaderFailed` message of a slot whose buffer `name` (A–D) is larger than the card
/// allows.
pub fn too_large_message(name: char) -> String {
    format!("buffer {name} is too large")
}

/// The buffer a `too_large_message` names; None for any other message.
pub fn too_large_buffer(message: &str) -> Option<char> {
    let name = message
        .strip_prefix("buffer ")?
        .strip_suffix(" is too large")?;
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(name @ 'A'..='D'), None) => Some(name),
        _ => None,
    }
}

/// A failed stack frame before it is counted.
#[derive(Debug)]
pub(crate) enum StackError {
    /// Found outside any step (or a non-GL failure).
    Render(RenderError),
    /// Found right after `slot`'s step, or its buffers could not be made.
    Step { slot: SlotId, error: GlError },
    /// `slot` can never run in this pane (a buffer over the card's texture size).
    Fatal { slot: SlotId, message: String },
}

impl From<GlError> for StackError {
    fn from(error: GlError) -> Self {
        Self::Render(RenderError::Gl(error))
    }
}

impl From<RenderError> for StackError {
    fn from(error: RenderError) -> Self {
        Self::Render(error)
    }
}

/// What a counted failure leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Below the limit: the frame's own error is returned.
    Retry,
    SlotFailed(SlotId),
    StackFailed,
}

/// Failing frames of one pane: per slot when a step was blamed, else unattributed. Any failure
/// makes the following frames check errors after every step until one succeeds. A slot blamed
/// after unattributed failures takes them over (they were most likely its own).
#[derive(Debug, Default)]
pub(crate) struct FailureTally {
    slots: BTreeMap<SlotId, u32>,
    unattributed: u32,
    diagnose: bool,
    /// The slots of the last frame's stack, list order.
    stack: Vec<SlotId>,
}

impl FailureTally {
    /// The next frame checks errors after every step.
    pub(crate) fn diagnose(&self) -> bool {
        self.diagnose
    }

    /// Counts one failing frame, blamed on `slot` or on no step; the count reaching
    /// `SHADER_FAILURE_LIMIT` gives a verdict and starts that count over.
    pub(crate) fn failed(&mut self, slot: Option<SlotId>) -> Verdict {
        self.diagnose = true;
        let Some(slot) = slot else {
            self.unattributed += 1;
            if self.unattributed < SHADER_FAILURE_LIMIT {
                return Verdict::Retry;
            }
            self.succeeded();
            return Verdict::StackFailed;
        };
        let taken = std::mem::take(&mut self.unattributed);
        let count = self.slots.entry(slot).or_insert(0);
        *count += 1 + taken;
        if *count < SHADER_FAILURE_LIMIT {
            return Verdict::Retry;
        }
        self.slots.remove(&slot);
        Verdict::SlotFailed(slot)
    }

    /// A frame drew: every count starts over (the stack's slots are kept).
    pub(crate) fn succeeded(&mut self) {
        self.slots.clear();
        self.unattributed = 0;
        self.diagnose = false;
    }

    /// Whether `steps` are the slots of the last frame's stack, in order.
    pub(crate) fn same_stack(&self, steps: &[StackStep]) -> bool {
        self.stack
            .iter()
            .copied()
            .eq(steps.iter().map(|step| step.slot))
    }

    /// Records this frame's slots. When they differ from the last frame's, drops the counts
    /// of slots that left and starts the unattributed count over (those failures belonged to
    /// another stack); returns whether they differed.
    pub(crate) fn retain(&mut self, live: &[SlotId]) -> bool {
        if self.stack == live {
            return false;
        }
        self.slots.retain(|slot, _| live.contains(slot));
        self.unattributed = 0;
        self.stack = live.to_vec();
        true
    }
}

/// The error a failed frame returns once counted: a lost context, a pool miss or a font error
/// passes through uncounted; a GL error counts against its slot (or no step) and becomes
/// `ShaderFailed` / `StackFailed` at the limit; a fatal slot error stops that slot at once.
pub(crate) fn conclude(tally: &mut FailureTally, error: StackError) -> RenderError {
    let (slot, error) = match error {
        StackError::Fatal { slot, message } => {
            return RenderError::Gl(GlError::ShaderFailed { slot, message })
        }
        StackError::Render(RenderError::Gl(error)) => (None, error),
        StackError::Render(other) => return other,
        StackError::Step { slot, error } => (Some(slot), error),
    };
    if matches!(error, GlError::ContextLost) {
        return RenderError::Gl(error);
    }
    match tally.failed(slot) {
        Verdict::Retry => RenderError::Gl(error),
        Verdict::SlotFailed(slot) => RenderError::Gl(GlError::ShaderFailed {
            slot,
            message: describe(&error),
        }),
        Verdict::StackFailed => RenderError::Gl(GlError::StackFailed(describe(&error))),
    }
}

/// What a notice says about `error`: running out of memory by name, else the GL error.
fn describe(error: &GlError) -> String {
    match error {
        GlError::Code(code) if *code == glow::OUT_OF_MEMORY => OUT_OF_MEMORY_MESSAGE.to_owned(),
        other => other.to_string(),
    }
}

/// What a Tililix stack frame's phases read besides the steps.
pub(crate) struct TililixInputs<'a> {
    pub(crate) globals: &'a [u8; STD140_SIZE],
    pub(crate) pane: &'a [u8; TILILIX_PANE_SIZE],
    /// The base picture: scheme background with tint and opacity, premultiplied linear.
    pub(crate) base: [f32; 4],
    /// The pane background's alpha: the limit where neither text nor cursor covers a pixel.
    pub(crate) opacity: f32,
    /// The cell grid's texture when a step reads it.
    pub(crate) grid: Option<glow::NativeTexture>,
}

/// The handles one frame's layer phases use, copied so the draws may read slots freely.
#[derive(Debug, Clone, Copy)]
struct Targets {
    text: glow::NativeTexture,
    cursor: glow::NativeTexture,
    pictures: [(glow::NativeTexture, glow::NativeFramebuffer); 2],
    limit: (glow::NativeTexture, glow::NativeFramebuffer),
    grid: glow::NativeTexture,
    blank: glow::NativeTexture,
}

/// What a draw binds for each `Source` besides the slot's buffers.
#[derive(Debug, Clone, Copy)]
struct Bound {
    picture: glow::NativeTexture,
    text: glow::NativeTexture,
    cursor: glow::NativeTexture,
    cursor_layer: glow::NativeTexture,
    grid: glow::NativeTexture,
    limit: glow::NativeTexture,
    blank: glow::NativeTexture,
}

/// Binds units 0–12 of a draw of `function`: `bound` per source, the slot's newest buffers.
fn bind_sources(
    raw: &RawGl,
    function: TililixFunction,
    bound: &Bound,
    buffers: &[Option<glow::NativeTexture>; 4],
) {
    for (unit, source) in (0u32..).zip(sources(function)) {
        let texture = match source {
            Source::Blank => bound.blank,
            Source::Picture => bound.picture,
            Source::Text => bound.text,
            Source::CursorPicture => bound.cursor,
            Source::CursorLayer => bound.cursor_layer,
            Source::Grid => bound.grid,
            Source::Buffer(i) => buffers.get(i).copied().flatten().unwrap_or(bound.blank),
            Source::Limit => bound.limit,
        };
        raw.bind_texture_unit(unit, texture);
    }
}

/// Readies one Tililix draw of `function`: `pass` in use, the slot's `TililixShader` `block`
/// at binding 3, units 0–12 per `sources(function)`, the shader's `images` at `IMAGE_UNITS`
/// (blank past its images), `tililixPassSize` = `size`. Leaves the FBO, viewport and the
/// blocks at 1–2 as they are.
#[allow(clippy::too_many_arguments)]
fn bind_draw(
    raw: &RawGl,
    pass: PassProgram,
    images: [Option<glow::NativeTexture>; MAX_IMAGES],
    block: Option<glow::NativeBuffer>,
    function: TililixFunction,
    bound: &Bound,
    buffers: &[Option<glow::NativeTexture>; 4],
    size: (u32, u32),
) {
    raw.use_program(Some(pass.program()));
    raw.bind_uniform_buffer(TILILIX_SHADER_BINDING, block);
    bind_sources(raw, function, bound, buffers);
    for (unit, image) in IMAGE_UNITS.into_iter().zip(images) {
        raw.bind_texture_unit(unit, image.unwrap_or(bound.blank));
    }
    raw.uniform_vec2(pass.pass_size().as_ref(), [size.0 as f32, size.1 as f32]);
}

/// Lays `src` over the target `onto`, clamped by `limit` (premultiplied over).
fn lay(
    raw: &RawGl,
    programs: StackPrograms,
    onto: glow::NativeFramebuffer,
    src: glow::NativeTexture,
    limit: glow::NativeTexture,
) {
    raw.bind_framebuffer(Some(onto));
    raw.blend_premultiplied();
    raw.use_program(Some(programs.lay));
    raw.bind_texture_unit(0, src);
    raw.bind_texture_unit(1, limit);
    raw.draw_fullscreen_triangle();
    raw.disable(glow::BLEND);
}

/// Leaves what a Tililix phase set: no program, block, FBO or VAO bound, blending and sRGB
/// writes off.
fn unbind_frame_state(gl: &Gl) {
    let raw = gl.raw();
    raw.disable(glow::BLEND);
    if gl.caps().api == GlApi::Gl33Core {
        raw.disable(glow::FRAMEBUFFER_SRGB);
    }
    raw.use_program(None);
    for binding in [
        GLOBALS_BINDING,
        TILILIX_PANE_BINDING,
        TILILIX_SHADER_BINDING,
    ] {
        raw.bind_uniform_buffer(binding, None);
    }
    raw.bind_framebuffer(None);
    raw.bind_vertex_array(None);
}

/// Renderer state of one Tililix step in this pane, kept while its slot stays in the stack.
#[derive(Default)]
struct Slot {
    buffers: SlotBuffers,
    /// `now_us` of the slot's first rendered frame: the origin of `tililixLoadTime`.
    load_origin_us: Option<i64>,
    /// Its `TililixShader` block.
    block: Option<glow::NativeBuffer>,
}

impl Slot {
    /// Frees every GL object of the slot.
    fn delete(&mut self, raw: &RawGl) {
        self.buffers.delete_all(raw);
        if let Some(block) = self.block.take() {
            raw.buffer_delete(block);
        }
    }
}

/// The pane-sized targets one frame needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    /// The scene and one pass target per pass, at most two.
    Ghostty { passes: usize },
    /// Text and cursor pictures, two pictures, one cursor-layer target per `cursor()` step (at
    /// most two), the limit, the `TililixPane` block and the blank grid.
    Tililix { cursor_steps: usize },
}

/// A stack frame's last picture and its draw counts.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Drawn {
    pub(crate) last: glow::NativeTexture,
    /// Every draw of the stack, built-in passes included.
    pub(crate) draw_calls: u32,
    /// Draws of user programs (Ghostty passes and Tililix functions).
    pub(crate) user_passes: u32,
}

/// One pane's stack state (module doc). Everything pane-sized is freed on a size change.
pub(crate) struct PaneStack {
    /// Size of the targets: the whole pane, header strip included, device px.
    size: (u32, u32),
    /// Ghostty-only stacks: the scene (base, every layer, the cursor). With a Tililix step: the
    /// text picture.
    scene: Option<SceneTarget>,
    /// The cursor picture (stacks with a Tililix step).
    cursor: Option<SceneTarget>,
    /// Ping-pong pictures; the pass targets of a Ghostty-only stack.
    pictures: Vec<ColorTarget>,
    cursor_layers: Vec<ColorTarget>,
    limit: Option<ColorTarget>,
    globals: Option<glow::NativeBuffer>,
    pane_block: Option<glow::NativeBuffer>,
    /// 1×1 zero `RGBA32UI` bound as the grid when no step reads it.
    blank_uint: Option<glow::NativeTexture>,
    /// Frame key (shader half excluded) and kind (with a Tililix step) of what the scene and
    /// cursor picture hold; None until painted.
    pictures_key: Option<(FrameKey, bool)>,
    slots: BTreeMap<SlotId, Slot>,
    tally: FailureTally,
    area: ChangeClock<(u32, u32)>,
    cell: ChangeClock<(u32, u32)>,
}

impl PaneStack {
    /// Holds no GL object until the first frame.
    pub(crate) fn new() -> Self {
        Self {
            size: (0, 0),
            scene: None,
            cursor: None,
            pictures: Vec::new(),
            cursor_layers: Vec::new(),
            limit: None,
            globals: None,
            pane_block: None,
            blank_uint: None,
            pictures_key: None,
            slots: BTreeMap::new(),
            tally: FailureTally::default(),
            area: ChangeClock::default(),
            cell: ChangeClock::default(),
        }
    }

    /// Size of the targets: the whole pane, device px.
    pub(crate) fn size_px(&self) -> (u32, u32) {
        self.size
    }

    /// The picture whose texture is `texture` (a `Drawn::last`); None for any other texture.
    pub(crate) fn picture_target(&self, texture: glow::NativeTexture) -> Option<&ColorTarget> {
        self.pictures.iter().find(|p| p.texture() == texture)
    }

    /// Makes the targets `shape` needs at `size` (the whole pane) and frees the others;
    /// everything is remade on a size change.
    pub(crate) fn ensure_targets(
        &mut self,
        gl: &Gl,
        size: (u32, u32),
        shape: Shape,
        stats: &mut FrameStats,
    ) -> Result<(), GlError> {
        if self.size != size {
            self.free_targets(gl);
            self.size = size;
        }
        let raw = gl.raw();
        let (tililix, pictures, layers) = match shape {
            Shape::Ghostty { passes } => (false, passes.min(2), 0),
            Shape::Tililix { cursor_steps } => (true, 2, cursor_steps.min(2)),
        };
        if self.scene.is_none() {
            self.scene = Some(new_scene(gl, size, stats)?);
        }
        match (tililix, self.cursor.take()) {
            (true, Some(cursor)) => self.cursor = Some(cursor),
            (true, None) => self.cursor = Some(new_scene(gl, size, stats)?),
            (false, Some(cursor)) => cursor.delete(gl),
            (false, None) => {}
        }
        fit(gl, &mut self.pictures, pictures, size, stats)?;
        fit(gl, &mut self.cursor_layers, layers, size, stats)?;
        match (tililix, self.limit.take()) {
            (true, Some(limit)) => self.limit = Some(limit),
            (true, None) => {
                let limit = ColorTarget::limit(gl, size)?;
                count(stats, limit.bytes());
                self.limit = Some(limit);
            }
            (false, Some(limit)) => limit.delete(raw),
            (false, None) => {}
        }
        if self.globals.is_none() {
            self.globals = Some(raw.uniform_buffer_new(STD140_SIZE)?);
        }
        match (tililix, self.pane_block.take()) {
            (true, Some(block)) => self.pane_block = Some(block),
            (true, None) => self.pane_block = Some(raw.uniform_buffer_new(TILILIX_PANE_SIZE)?),
            (false, Some(block)) => raw.buffer_delete(block),
            (false, None) => {}
        }
        match (tililix, self.blank_uint.take()) {
            (true, Some(blank)) => self.blank_uint = Some(blank),
            (true, None) => {
                self.blank_uint = Some(raw.texture_new_typed(
                    TexelFormat::RGBA32UI,
                    (1, 1),
                    glow::NEAREST,
                    Some(&[0u8; 16][..]),
                )?)
            }
            (false, Some(blank)) => raw.texture_delete(blank),
            (false, None) => {}
        }
        Ok(())
    }

    /// The scene (Ghostty-only) or text picture.
    pub(crate) fn scene(&self) -> Option<&SceneTarget> {
        self.scene.as_ref()
    }

    /// The cursor picture (stacks with a Tililix step).
    pub(crate) fn cursor_picture(&self) -> Option<&SceneTarget> {
        self.cursor.as_ref()
    }

    /// The pictures hold the frame of `key`, painted for a stack of this kind.
    pub(crate) fn pictures_hold(&self, key: FrameKey, tililix: bool) -> bool {
        self.pictures_key == Some((key, tililix))
    }

    /// The pictures now hold the frame of `key`.
    pub(crate) fn set_pictures_key(&mut self, key: FrameKey, tililix: bool) {
        self.pictures_key = Some((key, tililix));
    }

    /// The pictures hold nothing a later frame may reuse.
    pub(crate) fn forget_pictures(&mut self) {
        self.pictures_key = None;
    }

    /// The next frame checks GL errors after every step (a recent frame failed).
    pub(crate) fn diagnose(&self) -> bool {
        self.tally.diagnose()
    }

    /// Frees the state and counts of slots absent from `steps` (they left the stack). Nothing
    /// to do, and nothing allocated, while the stack's slots are unchanged.
    pub(crate) fn retain_slots(&mut self, gl: &Gl, steps: &[StackStep]) {
        if self.tally.same_stack(steps) {
            return;
        }
        let live: Vec<SlotId> = steps.iter().map(|step| step.slot).collect();
        let gone: Vec<SlotId> = self
            .slots
            .keys()
            .filter(|slot| !live.contains(slot))
            .copied()
            .collect();
        for id in gone {
            if let Some(mut slot) = self.slots.remove(&id) {
                slot.delete(gl.raw());
            }
        }
        self.tally.retain(&live);
    }

    /// A Ghostty-only stack: uploads `globals`, then each pass in order, the first sampling
    /// the scene and each later one the previous output (clear to transparent, blend ONE /
    /// ONE_MINUS_SRC_ALPHA, sRGB-encoded on write). With `diagnose`, a GL error right after a
    /// pass is blamed on its slot.
    pub(crate) fn run_ghostty(
        &self,
        gl: &Gl,
        steps: &[StackStep],
        globals: &[u8; STD140_SIZE],
        diagnose: bool,
    ) -> Result<Drawn, StackError> {
        let missing = || StackError::from(GlError::Other("shader stack targets missing".into()));
        let ubo = self.globals.ok_or_else(missing)?;
        let mut input = self.scene.as_ref().ok_or_else(missing)?.texture();
        let raw = gl.raw();
        let desktop = gl.caps().api == GlApi::Gl33Core;
        raw.uniform_buffer_write(ubo, globals);
        raw.bind_uniform_buffer(GLOBALS_BINDING, Some(ubo));
        raw.bind_vertex_array(Some(gl.vao()));
        raw.no_attribs();
        raw.viewport(self.size);
        if desktop {
            raw.enable(glow::FRAMEBUFFER_SRGB);
        }
        raw.blend_premultiplied();
        let mut passes = 0;
        let mut result = Ok(());
        for (i, step) in steps.iter().enumerate() {
            let (StackProgram::Ghostty(pass), Some(out)) = (step.program, self.pictures.get(i % 2))
            else {
                result = Err(missing());
                break;
            };
            if let Err(error) = before_step(gl, diagnose) {
                result = Err(error);
                break;
            }
            raw.bind_framebuffer(Some(out.framebuffer()));
            raw.clear([0.0; 4]);
            raw.use_program(Some(pass.program()));
            raw.bind_texture_unit(0, input);
            raw.draw_fullscreen_triangle();
            passes += 1;
            input = out.texture();
            if let Err(error) = check(gl, diagnose, step.slot) {
                result = Err(error);
                break;
            }
        }
        raw.disable(glow::BLEND);
        if desktop {
            raw.disable(glow::FRAMEBUFFER_SRGB);
        }
        raw.use_program(None);
        raw.bind_uniform_buffer(GLOBALS_BINDING, None);
        result.map(|()| Drawn {
            last: input,
            draw_calls: passes,
            user_passes: passes,
        })
    }

    /// A frame drew at `now_us`: every failure count starts over, and a slot drawn for the
    /// first time takes `now_us` as its load origin.
    pub(crate) fn succeeded(&mut self, now_us: i64) {
        self.tally.succeeded();
        for slot in self.slots.values_mut() {
            slot.load_origin_us.get_or_insert(now_us);
        }
    }

    /// Counts a failed frame (`conclude`); the next frame repaints the pictures.
    pub(crate) fn conclude(&mut self, error: StackError) -> RenderError {
        self.pictures_key = None;
        conclude(&mut self.tally, error)
    }

    /// Hidden: frees the pane-sized targets, the uniform buffers and every slot's pane-sized
    /// buffers; fixed buffers, counters and load times stay.
    pub(crate) fn hide(&mut self, gl: &Gl) {
        self.free_targets(gl);
        let raw = gl.raw();
        for slot in self.slots.values_mut() {
            slot.buffers.free_pane_sized(raw);
            if let Some(block) = slot.block.take() {
                raw.buffer_delete(block);
            }
        }
    }

    /// The pane left its stack (an unshaded frame, or disposal): frees everything, slots
    /// included; failure counts start over.
    pub(crate) fn leave(&mut self, gl: &Gl) {
        self.free_targets(gl);
        let raw = gl.raw();
        for (_, mut slot) in std::mem::take(&mut self.slots) {
            slot.delete(raw);
        }
        self.tally = FailureTally::default();
    }

    /// The context is gone: forgets every handle without a GL call; slots restart (load times,
    /// buffers). The size-change clocks stay.
    pub(crate) fn forget(&mut self) {
        *self = Self {
            area: self.area,
            cell: self.cell,
            ..Self::new()
        };
    }

    /// Textures held: targets and every slot's buffers.
    pub(crate) fn textures(&self) -> u32 {
        let own = usize::from(self.scene.is_some())
            + usize::from(self.cursor.is_some())
            + self.pictures.len()
            + self.cursor_layers.len()
            + usize::from(self.limit.is_some())
            + usize::from(self.blank_uint.is_some());
        let slots: u32 = self
            .slots
            .values()
            .map(|slot| slot.buffers.textures())
            .sum();
        u32::try_from(own).unwrap_or(u32::MAX).saturating_add(slots)
    }

    /// GPU bytes of those textures.
    pub(crate) fn texture_bytes(&self) -> u64 {
        let scenes = [&self.scene, &self.cursor]
            .into_iter()
            .flatten()
            .map(SceneTarget::bytes)
            .sum::<u64>();
        let targets = self
            .pictures
            .iter()
            .chain(&self.cursor_layers)
            .chain(&self.limit)
            .map(ColorTarget::bytes)
            .sum::<u64>();
        let slots = self
            .slots
            .values()
            .map(|slot| slot.buffers.bytes())
            .sum::<u64>();
        let blank = if self.blank_uint.is_some() {
            TexelFormat::RGBA32UI.bytes as u64
        } else {
            0
        };
        scenes + targets + slots + blank
    }

    /// GPU bytes of the uniform buffers.
    pub(crate) fn buffer_bytes(&self) -> u64 {
        let blocks = self
            .slots
            .values()
            .filter(|slot| slot.block.is_some())
            .count();
        let globals = if self.globals.is_some() {
            STD140_SIZE
        } else {
            0
        };
        let pane = if self.pane_block.is_some() {
            TILILIX_PANE_SIZE
        } else {
            0
        };
        (globals + pane + blocks * TILILIX_SHADER_SIZE) as u64
    }

    /// Each Tililix step's slot ready for this frame: its buffers made at the pane size (new,
    /// resized, or remade after `hide`), its load origin set on its first frame and its
    /// `TililixShader` block written. Run before any draw of the frame, so a failure here is
    /// blamed on its slot: a buffer over the card's size stops the slot at once, running out
    /// of memory frees its buffers and counts as a failing frame.
    pub(crate) fn prepare_slots(
        &mut self,
        gl: &Gl,
        steps: &[StackStep],
        now_us: i64,
        stats: &mut FrameStats,
    ) -> Result<(), StackError> {
        let raw = gl.raw();
        let max_side = gl.caps().max_texture_size;
        for step in steps {
            let StackProgram::Tililix(program) = step.program else {
                continue;
            };
            let slot = self.slots.entry(step.slot).or_default();
            match slot
                .buffers
                .ensure(gl, program.layout(), self.size, max_side)
            {
                Ok(made) => {
                    stats.texture_allocations += made.textures;
                    stats.texture_bytes_allocated += made.bytes;
                }
                Err(BufferError::TooLarge(name)) => {
                    return Err(StackError::Fatal {
                        slot: step.slot,
                        message: too_large_message(name),
                    })
                }
                Err(BufferError::OutOfMemory) => {
                    slot.buffers.delete_all(raw);
                    return Err(StackError::Step {
                        slot: step.slot,
                        error: GlError::Code(glow::OUT_OF_MEMORY),
                    });
                }
                Err(BufferError::Gl(error)) => {
                    return Err(StackError::Step {
                        slot: step.slot,
                        error,
                    })
                }
            }
            // Kept by `succeeded`: a slot whose first frames fail starts its clock later.
            let origin = slot.load_origin_us.unwrap_or(now_us);
            let block = match slot.block {
                Some(block) => block,
                None => {
                    let block = raw
                        .uniform_buffer_new(TILILIX_SHADER_SIZE)
                        .map_err(|error| StackError::Step {
                            slot: step.slot,
                            error,
                        })?;
                    slot.block = Some(block);
                    block
                }
            };
            raw.uniform_buffer_write(block, &shader_block(origin, slot.buffers.frames(), now_us));
        }
        Ok(())
    }

    /// When the pane's pixel size last changed (None: never since the first frame).
    pub(crate) fn observe_area(&mut self, size: (u32, u32), now_us: i64) -> Option<i64> {
        self.area.observe(size, now_us)
    }

    /// When the cell (font) size last changed (None: never since the first frame).
    pub(crate) fn observe_cell(&mut self, cell_px: (u32, u32), now_us: i64) -> Option<i64> {
        self.cell.observe(cell_px, now_us)
    }

    /// Writes this frame's `Globals` and `TililixPane`, once per frame before any Tililix draw
    /// (letter moves included); returns both buffers, which every later phase only binds.
    pub(crate) fn upload_tililix(
        &mut self,
        gl: &Gl,
        input: &TililixInputs<'_>,
    ) -> Result<(glow::NativeBuffer, glow::NativeBuffer), StackError> {
        let missing = || StackError::from(GlError::Other("shader uniform buffers missing".into()));
        let globals = self.globals.ok_or_else(missing)?;
        let pane = self.pane_block.ok_or_else(missing)?;
        let raw = gl.raw();
        raw.uniform_buffer_write(globals, input.globals);
        raw.uniform_buffer_write(pane, input.pane);
        Ok((globals, pane))
    }

    /// The grid texture draws bind at unit 4: `grid`, else the blank integer texture.
    pub(crate) fn grid_texture(
        &self,
        grid: Option<glow::NativeTexture>,
    ) -> Result<glow::NativeTexture, StackError> {
        grid.or(self.blank_uint)
            .ok_or_else(|| StackError::from(GlError::Other("blank grid missing".into())))
    }

    /// The (text, cursor) pictures `paint_pictures` drew this frame.
    pub(crate) fn pictures(
        &self,
    ) -> Result<(glow::NativeTexture, glow::NativeTexture), StackError> {
        let missing = || StackError::from(GlError::Other("shader pictures missing".into()));
        let text = self.scene.as_ref().ok_or_else(missing)?.texture();
        let cursor = self.cursor.as_ref().ok_or_else(missing)?.texture();
        Ok((text, cursor))
    }

    /// Readies a draw of `slot`'s `function` for the letter-move hooks: its program in use,
    /// `Globals`, `TililixPane` and the slot's `TililixShader` at 1, 2 and 3, units 0–12 per
    /// `sources(function)` (`grid` at unit 4, the slot's newest buffers, blanks elsewhere),
    /// `tililixPassSize` = `size`. No FBO or viewport change: the caller draws.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_step(
        &self,
        gl: &Gl,
        steps: &[StackStep],
        grid: glow::NativeTexture,
        slot: SlotId,
        function: TililixFunction,
        size: (u32, u32),
    ) -> Result<(), GlError> {
        let missing = || GlError::Other("shader stack step missing".into());
        let step = steps
            .iter()
            .find(|step| step.slot == slot)
            .ok_or_else(missing)?;
        let StackProgram::Tililix(program) = step.program else {
            return Err(missing());
        };
        let pass = program.pass(function).ok_or_else(missing)?;
        let state = self.slots.get(&slot).ok_or_else(missing)?;
        let raw = gl.raw();
        raw.bind_uniform_buffer(GLOBALS_BINDING, Some(self.globals.ok_or_else(missing)?));
        raw.bind_uniform_buffer(
            TILILIX_PANE_BINDING,
            Some(self.pane_block.ok_or_else(missing)?),
        );
        let blank = gl.blank_texture();
        let bound = Bound {
            picture: blank,
            text: blank,
            cursor: blank,
            cursor_layer: blank,
            grid,
            limit: blank,
            blank,
        };
        bind_draw(
            raw,
            pass,
            program.images(),
            state.block,
            function,
            &bound,
            &state.buffers.newest(),
            size,
        );
        Ok(())
    }

    /// The buffer draws of every Tililix step, in list order and A to D within a step: into
    /// the buffer's older texture, reading the grid and the slot's newest buffers (this
    /// frame's for earlier buffers, last frame's for itself and later ones), then swapped and
    /// counted, each buffer on its own. With `diagnose`, a GL error right after a draw is
    /// blamed on its slot, and that buffer keeps last frame's picture and count. Pre:
    /// `upload_tililix` ran this frame.
    pub(crate) fn run_buffers(
        &mut self,
        gl: &Gl,
        steps: &[StackStep],
        input: &TililixInputs<'_>,
        diagnose: bool,
    ) -> Result<Drawn, StackError> {
        let kinds: Vec<StepKind> = steps
            .iter()
            .map(|step| StepKind::of(&step.program))
            .collect();
        let plan = plan(&kinds);
        let blank = gl.blank_texture();
        let bound = Bound {
            picture: blank,
            text: blank,
            cursor: blank,
            cursor_layer: blank,
            grid: self.grid_texture(input.grid)?,
            limit: blank,
            blank,
        };
        self.bind_frame_state(gl)?;
        let mut drawn = Drawn {
            last: blank,
            draw_calls: 0,
            user_passes: 0,
        };
        let mut result = Ok(());
        for &(index, function) in &plan.buffers {
            if let Err(error) = self.buffer_draw(gl, steps, index, function, &bound, diagnose) {
                result = Err(error);
                break;
            }
            drawn.draw_calls += 1;
            drawn.user_passes += 1;
        }
        unbind_frame_state(gl);
        result.map(|()| drawn)
    }

    /// One buffer draw of step `index`'s `function` (`run_buffers`).
    fn buffer_draw(
        &mut self,
        gl: &Gl,
        steps: &[StackStep],
        index: usize,
        function: TililixFunction,
        bound: &Bound,
        diagnose: bool,
    ) -> Result<(), StackError> {
        let missing = || StackError::from(GlError::Other("shader buffer missing".into()));
        let step = steps.get(index).ok_or_else(missing)?;
        let StackProgram::Tililix(program) = step.program else {
            return Err(missing());
        };
        let pass = program.pass(function).ok_or_else(missing)?;
        let buffer = buffer_index(function).ok_or_else(missing)?;
        before_step(gl, diagnose)?;
        let raw = gl.raw();
        let slot = self.slots.get_mut(&step.slot).ok_or_else(missing)?;
        let size = slot.buffers.begin_draw(raw, buffer).ok_or_else(missing)?;
        bind_draw(
            raw,
            pass,
            program.images(),
            slot.block,
            function,
            bound,
            &slot.buffers.newest(),
            size,
        );
        raw.draw_fullscreen_triangle();
        check(gl, diagnose, step.slot)?;
        slot.buffers.drew(buffer);
        Ok(())
    }

    /// The layer phases of a stack holding a Tililix step, reading the (text, cursor)
    /// `pictures` as they land after letter moves and warps: the limit, the base, each
    /// `background()`, the text lay, the cursor layer and its lay, and the front steps
    /// (Tililix `front()` and Ghostty passes in list order). Binds `Globals` and `TililixPane`
    /// again but never rewrites them. Pre: `ensure_targets` with `Shape::Tililix`,
    /// `prepare_slots` and `upload_tililix` ran this frame. With `diagnose`, a GL error right
    /// after a step is blamed on its slot.
    pub(crate) fn run_tililix(
        &mut self,
        gl: &Gl,
        steps: &[StackStep],
        input: &TililixInputs<'_>,
        pictures: (glow::NativeTexture, glow::NativeTexture),
        programs: StackPrograms,
        diagnose: bool,
    ) -> Result<Drawn, StackError> {
        let targets = self.targets(gl, input.grid, pictures)?;
        let kinds: Vec<StepKind> = steps
            .iter()
            .map(|step| StepKind::of(&step.program))
            .collect();
        let plan = plan(&kinds);
        self.bind_frame_state(gl)?;
        let mut drawn = Drawn {
            last: targets.pictures[0].0,
            draw_calls: 0,
            user_passes: 0,
        };
        let result = self.tililix_draws(
            gl, steps, &plan, &targets, input, programs, diagnose, &mut drawn,
        );
        unbind_frame_state(gl);
        result.map(|last| Drawn { last, ..drawn })
    }

    /// Binds this frame's `Globals` and `TililixPane` at 1 and 2 (written by
    /// `upload_tililix`), the empty VAO, sRGB writes on desktop, blending off.
    fn bind_frame_state(&self, gl: &Gl) -> Result<(), StackError> {
        let missing = || StackError::from(GlError::Other("shader uniform buffers missing".into()));
        let raw = gl.raw();
        raw.bind_uniform_buffer(GLOBALS_BINDING, Some(self.globals.ok_or_else(missing)?));
        raw.bind_uniform_buffer(
            TILILIX_PANE_BINDING,
            Some(self.pane_block.ok_or_else(missing)?),
        );
        raw.bind_vertex_array(Some(gl.vao()));
        raw.no_attribs();
        if gl.caps().api == GlApi::Gl33Core {
            raw.enable(glow::FRAMEBUFFER_SRGB);
        }
        raw.disable(glow::BLEND);
        Ok(())
    }

    /// The handles of this frame's layer phases; an error when `ensure_targets` did not make
    /// them.
    fn targets(
        &self,
        gl: &Gl,
        grid: Option<glow::NativeTexture>,
        pictures: (glow::NativeTexture, glow::NativeTexture),
    ) -> Result<Targets, StackError> {
        let missing = || StackError::from(GlError::Other("shader stack targets missing".into()));
        let picture = |i: usize| {
            self.pictures
                .get(i)
                .map(|t| (t.texture(), t.framebuffer()))
                .ok_or_else(missing)
        };
        let limit = self.limit.as_ref().ok_or_else(missing)?;
        Ok(Targets {
            text: pictures.0,
            cursor: pictures.1,
            pictures: [picture(0)?, picture(1)?],
            limit: (limit.texture(), limit.framebuffer()),
            grid: self.grid_texture(grid)?,
            blank: gl.blank_texture(),
        })
    }

    /// The draws of `run_tililix`, in order; the last picture.
    #[allow(clippy::too_many_arguments)]
    fn tililix_draws(
        &self,
        gl: &Gl,
        steps: &[StackStep],
        plan: &FramePlan,
        t: &Targets,
        input: &TililixInputs<'_>,
        programs: StackPrograms,
        diagnose: bool,
        drawn: &mut Drawn,
    ) -> Result<glow::NativeTexture, StackError> {
        let missing = || StackError::from(GlError::Other("shader stack targets missing".into()));
        let raw = gl.raw();
        raw.viewport(self.size);
        raw.bind_framebuffer(Some(t.limit.1));
        raw.use_program(Some(programs.limit));
        raw.uniform_f32(programs.opacity.as_ref(), input.opacity);
        raw.bind_texture_unit(0, t.text);
        raw.bind_texture_unit(1, t.cursor);
        raw.draw_fullscreen_triangle();
        drawn.draw_calls += 1;

        let mut current = 0;
        raw.bind_framebuffer(Some(t.pictures[0].1));
        raw.clear(input.base);
        let bound = Bound {
            picture: t.blank,
            text: t.text,
            cursor: t.cursor,
            cursor_layer: t.blank,
            grid: t.grid,
            limit: t.limit.0,
            blank: t.blank,
        };
        for &index in &plan.background {
            let read = Bound {
                picture: t.pictures[current].0,
                ..bound
            };
            self.layer(
                gl,
                steps,
                index,
                TililixFunction::Background,
                read,
                t.pictures[current ^ 1].1,
                diagnose,
            )?;
            current ^= 1;
            drawn.draw_calls += 1;
            drawn.user_passes += 1;
        }
        lay(raw, programs, t.pictures[current].1, t.text, t.limit.0);
        drawn.draw_calls += 1;

        let cursor_layer = self.draw_cursor_layer(gl, steps, plan, t, bound, diagnose, drawn)?;
        raw.viewport(self.size);
        lay(
            raw,
            programs,
            t.pictures[current].1,
            cursor_layer,
            t.limit.0,
        );
        drawn.draw_calls += 1;

        for front in &plan.front {
            let step = steps.get(front.step).ok_or_else(missing)?;
            let (from, onto) = (t.pictures[current].0, t.pictures[current ^ 1].1);
            match step.program {
                StackProgram::Tililix(_) => {
                    let read = Bound {
                        picture: from,
                        cursor_layer,
                        ..bound
                    };
                    self.layer(
                        gl,
                        steps,
                        front.step,
                        TililixFunction::Front,
                        read,
                        onto,
                        diagnose,
                    )?;
                }
                StackProgram::Ghostty(pass) => {
                    before_step(gl, diagnose)?;
                    raw.bind_framebuffer(Some(onto));
                    raw.clear([0.0; 4]);
                    raw.blend_premultiplied();
                    raw.use_program(Some(pass.program()));
                    raw.bind_texture_unit(0, from);
                    raw.draw_fullscreen_triangle();
                    raw.disable(glow::BLEND);
                    check(gl, diagnose, step.slot)?;
                }
            }
            current ^= 1;
            drawn.draw_calls += 1;
            drawn.user_passes += 1;
            if front.alpha_to_limit {
                raw.bind_framebuffer(Some(t.limit.1));
                raw.use_program(Some(programs.alpha));
                raw.bind_texture_unit(0, t.pictures[current].0);
                raw.draw_fullscreen_triangle();
                drawn.draw_calls += 1;
            }
        }
        Ok(t.pictures[current].0)
    }

    /// The cursor layer: Tililix's cursor picture through each `cursor()` step in list order
    /// (ping-pong over the cursor-layer targets); its last texture.
    #[allow(clippy::too_many_arguments)]
    fn draw_cursor_layer(
        &self,
        gl: &Gl,
        steps: &[StackStep],
        plan: &FramePlan,
        t: &Targets,
        bound: Bound,
        diagnose: bool,
        drawn: &mut Drawn,
    ) -> Result<glow::NativeTexture, StackError> {
        let missing = || StackError::from(GlError::Other("cursor layer targets missing".into()));
        let mut layer = t.cursor;
        for (k, &index) in plan.cursor.iter().enumerate() {
            let out = self.cursor_layers.get(k % 2).ok_or_else(missing)?;
            let read = Bound {
                picture: layer,
                ..bound
            };
            self.layer(
                gl,
                steps,
                index,
                TililixFunction::Cursor,
                read,
                out.framebuffer(),
                diagnose,
            )?;
            layer = out.texture();
            drawn.draw_calls += 1;
            drawn.user_passes += 1;
        }
        Ok(layer)
    }

    /// One Tililix layer draw: step `index`'s `function` into `out` (the whole pane, blending
    /// off), reading `bound` and the slot's newest buffers, its `TililixShader` at binding 3.
    #[allow(clippy::too_many_arguments)]
    fn layer(
        &self,
        gl: &Gl,
        steps: &[StackStep],
        index: usize,
        function: TililixFunction,
        bound: Bound,
        out: glow::NativeFramebuffer,
        diagnose: bool,
    ) -> Result<(), StackError> {
        let missing = || StackError::from(GlError::Other("shader stack step missing".into()));
        let step = steps.get(index).ok_or_else(missing)?;
        let StackProgram::Tililix(program) = step.program else {
            return Err(missing());
        };
        let pass = program.pass(function).ok_or_else(missing)?;
        let slot = self.slots.get(&step.slot).ok_or_else(missing)?;
        before_step(gl, diagnose)?;
        let raw = gl.raw();
        raw.bind_framebuffer(Some(out));
        bind_draw(
            raw,
            pass,
            program.images(),
            slot.block,
            function,
            &bound,
            &slot.buffers.newest(),
            self.size,
        );
        raw.draw_fullscreen_triangle();
        check(gl, diagnose, step.slot)
    }

    /// Frees every pane-sized target and uniform buffer (not the slots).
    fn free_targets(&mut self, gl: &Gl) {
        let raw = gl.raw();
        for scene in [self.scene.take(), self.cursor.take()]
            .into_iter()
            .flatten()
        {
            scene.delete(gl);
        }
        for target in self
            .pictures
            .drain(..)
            .chain(self.cursor_layers.drain(..))
            .chain(self.limit.take())
        {
            target.delete(raw);
        }
        for buffer in [self.globals.take(), self.pane_block.take()]
            .into_iter()
            .flatten()
        {
            raw.buffer_delete(buffer);
        }
        if let Some(blank) = self.blank_uint.take() {
            raw.texture_delete(blank);
        }
        self.pictures_key = None;
    }
}

/// A pane-sized scene target, linear filtering for the steps that sample it.
fn new_scene(gl: &Gl, size: (u32, u32), stats: &mut FrameStats) -> Result<SceneTarget, GlError> {
    let scene = SceneTarget::linear(gl, size)?;
    count(stats, scene.bytes());
    Ok(scene)
}

/// `wanted` pictures in `targets`: extra ones freed, missing ones made.
fn fit(
    gl: &Gl,
    targets: &mut Vec<ColorTarget>,
    wanted: usize,
    size: (u32, u32),
    stats: &mut FrameStats,
) -> Result<(), GlError> {
    while targets.len() > wanted {
        if let Some(target) = targets.pop() {
            target.delete(gl.raw());
        }
    }
    while targets.len() < wanted {
        let target = ColorTarget::picture(gl, size)?;
        count(stats, target.bytes());
        targets.push(target);
    }
    Ok(())
}

/// One texture allocated this frame.
fn count(stats: &mut FrameStats, bytes: u64) {
    stats.texture_allocations += 1;
    stats.texture_bytes_allocated += bytes;
}

/// With `diagnose`, right before a user step: an error still pending comes from the built-in
/// work since the last check (pictures, the limit, lays, target allocation), so it is
/// returned unattributed rather than blamed on the step about to run.
fn before_step(gl: &Gl, diagnose: bool) -> Result<(), StackError> {
    if !diagnose {
        return Ok(());
    }
    gl.check_error().map_err(StackError::from)
}

/// With `diagnose`, a pending GL error is blamed on `slot`.
fn check(gl: &Gl, diagnose: bool, slot: SlotId) -> Result<(), StackError> {
    if !diagnose {
        return Ok(());
    }
    gl.check_error()
        .map_err(|error| StackError::Step { slot, error })
}

/// The composite program and its uniform locations; one per context.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CompositeProgram {
    id: glow::NativeProgram,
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

/// Writes all of `out` in one draw: `last` (the final pass output over the whole pane, header
/// strip included, y-up, `out`'s size) flipped, encoded for `out`'s mode. Returns the draw
/// calls issued.
pub(crate) fn composite(
    gl: &Gl,
    out: &PresentTexture,
    last: glow::NativeTexture,
) -> Result<u32, GlError> {
    #[cfg(feature = "test-egl")]
    if gl.take_composite_failure() {
        return Err(GlError::Code(glow::INVALID_OPERATION));
    }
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

#[cfg(all(test, feature = "test-egl"))]
mod gl_tests {
    use crate::testing::{apis_under_test, Driver, EglHarness};

    #[test]
    fn an_error_pending_before_a_step_is_blamed_on_no_step() {
        use super::{before_step, check, StackError};
        use crate::types::{GlError, RenderError, SlotId};

        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let raw = h.gl().raw();
            raw.enable(0xFFFF);
            assert!(
                before_step(h.gl(), false).is_ok(),
                "{api:?}: only when diagnosing"
            );
            assert!(
                matches!(
                    before_step(h.gl(), true),
                    Err(StackError::Render(RenderError::Gl(GlError::Code(0x0500))))
                ),
                "{api:?}: built-in work's error, unattributed"
            );
            assert!(
                check(h.gl(), true, SlotId(1)).is_ok(),
                "{api:?}: the step starts clean"
            );
        }
    }

    #[test]
    fn a_failing_buffer_leaves_the_counters_in_step_with_the_contents() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use super::{PaneStack, Shape, StackError, TililixInputs};
        use crate::shader::inputs::TILILIX_PANE_SIZE;
        use crate::shader::library::{ShaderLibrary, ShaderStatus, StackProgram};
        use crate::shader::source::validate;
        use crate::shader::tililix::TililixFunction;
        use crate::shader::uniforms::STD140_SIZE;
        use crate::types::{FrameStats, SlotId, StackStep};

        const TWO: &str = "#pragma tililix
#pragma tililix buffer A size 1x1 precision 32
#pragma tililix buffer B size 1x1 precision 32
vec4 bufferA(vec2 p) { return vec4(1.0); }
vec4 bufferB(vec2 p) { return vec4(2.0); }
vec4 background(vec2 p, vec4 c) { return c; }
";
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let gl = h.gl();
            let mut lib = ShaderLibrary::new(gl.caps());
            let source = Arc::new(validate(TWO.as_bytes().to_vec()).expect("valid"));
            let id = lib.request(gl, &source);
            let deadline = Instant::now() + Duration::from_secs(20);
            while lib.status(id) == ShaderStatus::Compiling {
                assert!(Instant::now() < deadline, "{api:?}: still compiling");
                lib.poll(gl);
                std::thread::sleep(Duration::from_millis(2));
            }
            let program = lib.program(id).expect("ready");
            let StackProgram::Tililix(tililix) = program else {
                panic!("a Tililix program");
            };
            let slot = SlotId(1);
            let steps = [StackStep { slot, program }];
            let mut stack = PaneStack::new();
            let mut stats = FrameStats::default();
            stack
                .ensure_targets(gl, (8, 8), Shape::Tililix { cursor_steps: 0 }, &mut stats)
                .expect("targets");
            stack
                .prepare_slots(gl, &steps, 0, &mut stats)
                .expect("slots");
            let (globals, pane) = ([0u8; STD140_SIZE], [0u8; TILILIX_PANE_SIZE]);
            let input = TililixInputs {
                globals: &globals,
                pane: &pane,
                base: [0.0; 4],
                opacity: 1.0,
                grid: None,
            };
            stack.upload_tililix(gl, &input).expect("uniforms");
            let newest = |stack: &PaneStack| stack.slots[&slot].buffers.newest();
            let before = newest(&stack);
            // Buffer B's program is gone: its draw fails after A drew.
            let b = tililix.pass(TililixFunction::BufferB).expect("bufferB");
            gl.raw().program_delete(b.program());
            let drawn = stack.run_buffers(gl, &steps, &input, true);
            assert!(
                matches!(drawn, Err(StackError::Step { slot: s, .. }) if s == slot),
                "{api:?}: {drawn:?}"
            );
            let after = newest(&stack);
            assert_eq!(
                stack.slots[&slot].buffers.frames()[..2],
                [1, 0],
                "{api:?}: A drew one frame, B none"
            );
            assert_ne!(
                after[0], before[0],
                "{api:?}: A's new picture is its newest"
            );
            assert_eq!(after[1], before[1], "{api:?}: B keeps last frame's picture");
            stack.leave(gl);
        }
    }

    #[test]
    fn the_stack_programs_build_once_per_context() {
        for api in apis_under_test() {
            let h = EglHarness::new(api, Driver::Software).expect("surfaceless EGL context");
            let first = h.gl().stack_programs().expect("built");
            assert_eq!(h.gl().stack_programs().expect("cached"), first, "{api:?}");
            assert!(first.opacity.is_some(), "{api:?}: u_opacity is active");
            h.gl().check_error().expect("no GL error");
        }
    }
}

#[cfg(test)]
mod plan_tests {
    use super::*;
    use crate::shader::source::validate;
    use tililix_engine::readers::view::Viewport;
    use tililix_engine::storage::LineId;

    const BUFFER_A: &str = "vec4 bufferA(vec2 p) { return vec4(0.0); }\n";
    const BUFFER_B: &str = "vec4 bufferB(vec2 p) { return vec4(0.0); }\n";
    const BACKGROUND: &str = "vec4 background(vec2 p, vec4 c) { return c; }\n";
    const CURSOR: &str = "vec4 cursor(vec2 p, vec4 c) { return c; }\n";
    const FRONT: &str = "vec4 front(vec2 p, vec4 c) { return c; }\n";

    /// The functions `validate` finds in a marked file defining `bodies`.
    fn functions(bodies: &[&str]) -> TililixFunctions {
        let text = format!("#pragma tililix\n{}", bodies.concat());
        validate(text.into_bytes())
            .expect("valid Tililix text")
            .tililix()
            .expect("marked")
            .functions
    }

    #[test]
    fn the_plan_orders_buffers_then_layers_and_interleaves_ghostty_in_front() {
        let kinds = [
            StepKind::Tililix(functions(&[BUFFER_B, BUFFER_A, BACKGROUND, FRONT])),
            StepKind::Ghostty,
            StepKind::Tililix(functions(&[CURSOR, FRONT])),
            StepKind::Ghostty,
        ];
        let plan = plan(&kinds);
        assert_eq!(
            plan.buffers,
            vec![(0, TililixFunction::BufferA), (0, TililixFunction::BufferB)]
        );
        assert_eq!(plan.background, vec![0]);
        assert_eq!(plan.cursor, vec![2]);
        let draw = |step, alpha_to_limit| FrontDraw {
            step,
            alpha_to_limit,
        };
        assert_eq!(
            plan.front,
            vec![
                draw(0, false),
                draw(1, true),
                draw(2, false),
                draw(3, false)
            ]
        );
    }

    #[test]
    fn a_ghostty_only_stack_plans_its_passes_alone() {
        let plan = plan(&[StepKind::Ghostty, StepKind::Ghostty]);
        assert!(plan.buffers.is_empty() && plan.background.is_empty() && plan.cursor.is_empty());
        assert_eq!(
            plan.front,
            vec![
                FrontDraw {
                    step: 0,
                    alpha_to_limit: false
                },
                FrontDraw {
                    step: 1,
                    alpha_to_limit: false
                }
            ]
        );
    }

    #[test]
    fn layers_read_the_pictures_and_only_front_reads_the_cursor_layer() {
        for function in [TililixFunction::Background, TililixFunction::Cursor] {
            let units = sources(function);
            assert_eq!(
                &units[..3],
                &[Source::Picture, Source::Text, Source::CursorPicture]
            );
            assert_eq!(units[3], Source::Blank, "{function:?}");
            assert_eq!(units[9], Source::Limit);
            assert_eq!(
                &units[10..],
                &[Source::Blank; 3],
                "{function:?}: moves bind 10–12"
            );
        }
        assert_eq!(sources(TililixFunction::Front)[3], Source::CursorLayer);
    }

    #[test]
    fn buffers_and_moves_read_only_the_grid_and_the_buffers() {
        for function in [
            TililixFunction::BufferA,
            TililixFunction::BufferD,
            TililixFunction::MoveLetter,
            TililixFunction::Warp,
        ] {
            assert_eq!(
                sources(function),
                [
                    Source::Blank,
                    Source::Blank,
                    Source::Blank,
                    Source::Blank,
                    Source::Grid,
                    Source::Buffer(0),
                    Source::Buffer(1),
                    Source::Buffer(2),
                    Source::Buffer(3),
                    Source::Blank,
                    Source::Blank,
                    Source::Blank,
                    Source::Blank
                ],
                "{function:?}"
            );
        }
    }

    #[test]
    fn a_change_clock_records_changes_after_the_first_value() {
        let mut clock = ChangeClock::default();
        assert_eq!(clock.observe((80, 24), 1_000), None);
        assert_eq!(clock.observe((80, 24), 2_000), None);
        assert_eq!(clock.observe((81, 24), 3_000), Some(3_000));
        assert_eq!(clock.observe((81, 24), 4_000), Some(3_000));
    }

    #[test]
    fn scroll_rows_count_history_and_the_distance_to_the_live_bottom() {
        let live = Viewport {
            total: 100,
            offset: 76,
            len: 24,
            exact: true,
            base: LineId::ORIGIN,
            width: 80,
            top: None,
        };
        assert_eq!(scroll_rows(live), (0, 76));
        assert_eq!(scroll_rows(Viewport { offset: 50, ..live }), (26, 76));
        let fresh = Viewport {
            total: 24,
            offset: 0,
            len: 24,
            exact: true,
            base: LineId::ORIGIN,
            width: 80,
            top: None,
        };
        assert_eq!(scroll_rows(fresh), (0, 0));
    }

    #[test]
    fn buffer_functions_index_a_to_d() {
        assert_eq!(buffer_index(TililixFunction::BufferA), Some(0));
        assert_eq!(buffer_index(TililixFunction::BufferD), Some(3));
        assert_eq!(buffer_index(TililixFunction::Front), None);
    }
}

#[cfg(test)]
mod failure_tests {
    use super::*;

    fn slot(n: u64) -> SlotId {
        SlotId(n)
    }

    #[test]
    fn three_unattributed_failures_stop_the_stack() {
        let mut tally = FailureTally::default();
        assert!(!tally.diagnose());
        assert_eq!(tally.failed(None), Verdict::Retry);
        assert!(tally.diagnose(), "the next frame checks after every step");
        assert_eq!(tally.failed(None), Verdict::Retry);
        assert_eq!(tally.failed(None), Verdict::StackFailed);
    }

    #[test]
    fn a_failure_blamed_after_an_unattributed_one_stops_that_slot_on_the_third_frame() {
        let mut tally = FailureTally::default();
        assert_eq!(tally.failed(None), Verdict::Retry);
        assert_eq!(tally.failed(Some(slot(1))), Verdict::Retry);
        assert_eq!(tally.failed(Some(slot(1))), Verdict::SlotFailed(slot(1)));
    }

    #[test]
    fn counts_are_per_slot() {
        let mut tally = FailureTally::default();
        for blamed in [1, 2, 1, 2] {
            assert_eq!(tally.failed(Some(slot(blamed))), Verdict::Retry, "{blamed}");
        }
        assert_eq!(tally.failed(Some(slot(1))), Verdict::SlotFailed(slot(1)));
        assert_eq!(tally.failed(Some(slot(2))), Verdict::SlotFailed(slot(2)));
    }

    #[test]
    fn a_success_starts_every_count_over() {
        let mut tally = FailureTally::default();
        tally.failed(Some(slot(1)));
        tally.failed(Some(slot(1)));
        tally.succeeded();
        assert!(!tally.diagnose());
        assert_eq!(tally.failed(Some(slot(1))), Verdict::Retry);
    }

    #[test]
    fn a_new_slot_set_starts_the_unattributed_count_over() {
        let mut tally = FailureTally::default();
        assert!(tally.retain(&[slot(1)]));
        tally.failed(None);
        tally.failed(None);
        assert!(!tally.retain(&[slot(1)]), "the same stack");
        assert!(tally.retain(&[slot(2)]), "another stack");
        assert_eq!(tally.failed(None), Verdict::Retry);
        assert_eq!(tally.failed(None), Verdict::Retry);
        assert_eq!(tally.failed(None), Verdict::StackFailed);
    }

    #[test]
    fn a_success_keeps_the_stack_it_drew() {
        let mut tally = FailureTally::default();
        tally.retain(&[slot(1), slot(2)]);
        tally.failed(None);
        tally.succeeded();
        assert!(!tally.retain(&[slot(1), slot(2)]));
    }

    #[test]
    fn a_slot_leaving_the_stack_loses_its_count() {
        let mut tally = FailureTally::default();
        tally.failed(Some(slot(1)));
        tally.failed(Some(slot(1)));
        tally.retain(&[slot(2)]);
        assert_eq!(tally.failed(Some(slot(1))), Verdict::Retry);
    }

    #[test]
    fn a_lost_context_and_a_pool_miss_pass_uncounted() {
        let mut tally = FailureTally::default();
        for _ in 0..5 {
            let lost = StackError::Step {
                slot: slot(1),
                error: GlError::ContextLost,
            };
            assert!(matches!(
                conclude(&mut tally, lost),
                RenderError::Gl(GlError::ContextLost)
            ));
        }
        let missed = StackError::Render(RenderError::PoolExhausted);
        assert!(matches!(
            conclude(&mut tally, missed),
            RenderError::PoolExhausted
        ));
        assert!(!tally.diagnose(), "nothing was counted");
    }

    #[test]
    fn out_of_memory_is_named_and_a_too_large_buffer_stops_at_once() {
        let mut tally = FailureTally::default();
        let oom = || StackError::Step {
            slot: slot(4),
            error: GlError::Code(glow::OUT_OF_MEMORY),
        };
        for _ in 0..2 {
            assert!(matches!(
                conclude(&mut tally, oom()),
                RenderError::Gl(GlError::Code(_))
            ));
        }
        match conclude(&mut tally, oom()) {
            RenderError::Gl(GlError::ShaderFailed { slot: s, message }) => {
                assert_eq!((s, message.as_str()), (slot(4), OUT_OF_MEMORY_MESSAGE));
            }
            other => panic!("{other:?}"),
        }
        let fatal = StackError::Fatal {
            slot: slot(5),
            message: too_large_message('C'),
        };
        match conclude(&mut tally, fatal) {
            RenderError::Gl(GlError::ShaderFailed { slot: s, message }) => {
                assert_eq!((s, too_large_buffer(&message)), (slot(5), Some('C')));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn unattributed_failures_end_as_stack_failed_with_the_last_error() {
        let mut tally = FailureTally::default();
        let error = || StackError::from(GlError::Code(glow::INVALID_OPERATION));
        conclude(&mut tally, error());
        conclude(&mut tally, error());
        assert!(matches!(
            conclude(&mut tally, error()),
            RenderError::Gl(GlError::StackFailed(message)) if message.contains("0x502")
        ));
    }

    #[test]
    fn too_large_messages_round_trip_and_nothing_else_parses() {
        for name in ['A', 'B', 'C', 'D'] {
            assert_eq!(too_large_buffer(&too_large_message(name)), Some(name));
        }
        for other in [
            OUT_OF_MEMORY_MESSAGE,
            "buffer E is too large",
            "buffer AB is too large",
            "",
        ] {
            assert_eq!(too_large_buffer(other), None, "{other:?}");
        }
    }
}

#[cfg(test)]
mod composite_tests {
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
            for name in ["u_pass", "u_encode"] {
                assert!(fragment.contains(name), "{api:?}: {name}");
            }
        }
    }
}
