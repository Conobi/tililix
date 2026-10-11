//! One pane's shader stack: the built-in programs, the frame plan, failure attribution, the
//! cell-area pictures, per-slot state and the composite into the presentation texture. Owner
//! thread; the context is current for every call taking `&Gl`. No `Drop`: `delete` frees, a
//! lost context forgets.

use crate::ffi::epoxy_gl::RawGl;
use crate::gl::{shader_prefix, GlApi};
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
