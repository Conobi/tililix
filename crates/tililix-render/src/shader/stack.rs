//! One pane's shader stack: the built-in programs, the frame plan, failure attribution, the
//! cell-area pictures, per-slot state and the composite into the presentation texture. Owner
//! thread; the context is current for every call taking `&Gl`. No `Drop`: `delete` frees, a
//! lost context forgets.

use std::collections::BTreeMap;

use tililix_vt::snapshot::Viewport;

use crate::ffi::epoxy_gl::RawGl;
use crate::frame::SHADER_FAILURE_LIMIT;
use crate::gl::{shader_prefix, GlApi};
use crate::shader::library::StackProgram;
use crate::shader::tililix::{TililixFunction, TililixFunctions};
use crate::types::{GlError, RenderError, SlotId};

/// One triangle covering the viewport.
const FULLSCREEN_VERT: &str = include_str!("../gl/shaders/final.vert.glsl");
const LAY_FRAG: &str = include_str!("../gl/shaders/stack_lay.frag.glsl");
const LIMIT_FRAG: &str = include_str!("../gl/shaders/stack_limit.frag.glsl");
const ALPHA_FRAG: &str = include_str!("../gl/shaders/stack_alpha.frag.glsl");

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
}

impl StackPrograms {
    /// Compiles and links the three programs for `api`, samplers bound to their units; nothing
    /// stays allocated on failure.
    pub(crate) fn build(raw: &RawGl, api: GlApi) -> Result<Self, GlError> {
        let prefix = shader_prefix(api);
        let vertex = format!("{prefix}{FULLSCREEN_VERT}");
        let mut built = Vec::with_capacity(3);
        for (name, body) in [
            ("lay", LAY_FRAG),
            ("alpha", ALPHA_FRAG),
            ("limit", LIMIT_FRAG),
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
        let [lay, alpha, limit] = <[glow::NativeProgram; 3]>::try_from(built)
            .map_err(|_| GlError::Other("stack programs missing".to_owned()))?;
        for (program, samplers) in [
            (lay, &["u_src", "u_limit"][..]),
            (alpha, &["u_src"][..]),
            (limit, &["u_text", "u_cursor"][..]),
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
            *self = Self::default();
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

    /// A frame drew: every count starts over.
    pub(crate) fn succeeded(&mut self) {
        *self = Self::default();
    }

    /// Drops the counts of slots that left the stack.
    pub(crate) fn retain(&mut self, live: &[SlotId]) {
        self.slots.retain(|slot, _| live.contains(slot));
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

#[cfg(all(test, feature = "test-egl"))]
mod gl_tests {
    use crate::testing::{apis_under_test, Driver, EglHarness};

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
    use tililix_vt::snapshot::Viewport;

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
        };
        assert_eq!(scroll_rows(live), (0, 76));
        assert_eq!(scroll_rows(Viewport { offset: 50, ..live }), (26, 76));
        let fresh = Viewport {
            total: 24,
            offset: 0,
            len: 24,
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
