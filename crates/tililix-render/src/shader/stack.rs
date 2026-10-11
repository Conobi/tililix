//! One pane's shader stack: the built-in programs, the frame plan, failure attribution, the
//! cell-area pictures, per-slot state and the composite into the presentation texture. Owner
//! thread; the context is current for every call taking `&Gl`. No `Drop`: `delete` frees, a
//! lost context forgets.

use tililix_vt::snapshot::Viewport;

use crate::ffi::epoxy_gl::RawGl;
use crate::gl::{shader_prefix, GlApi};
use crate::shader::library::StackProgram;
use crate::shader::tililix::{TililixFunction, TililixFunctions};
use crate::types::GlError;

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
