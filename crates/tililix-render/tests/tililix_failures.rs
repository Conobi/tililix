//! Failing stack frames: a step's GL error is blamed on its slot (`ShaderFailed`), a failure no
//! step explains stops the whole stack (`StackFailed`), allocation failures count against their
//! slot, and a success, another stack or an unshaded frame starts the counts over.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::Fixture;
use shaded::{at, inline, library_with, scene, steps, BLUE_POND, HALVES, PASSTHROUGH};
use tililix_render::compat::Snapshot;
use tililix_render::shader::stack::OUT_OF_MEMORY_MESSAGE;
use tililix_render::testing::apis_under_test;
use tililix_render::types::{FrameParams, GlError, RenderError, StackStep};

/// The error of a frame that must fail.
fn failure(fx: &mut Fixture, snap: &Snapshot, p: &FrameParams, steps: &[StackStep]) -> RenderError {
    match fx.try_render_shaded(snap, p, steps) {
        Err(err) => err,
        Ok(frame) => {
            let stats = frame.stats;
            fx.reclaim(frame);
            panic!("the frame must fail: {stats:?}");
        }
    }
}

/// A frame error that stopped nothing yet.
fn retry(err: &RenderError) -> bool {
    matches!(err, RenderError::Gl(e)
        if !matches!(e, GlError::ShaderFailed { .. } | GlError::StackFailed(_)))
}

/// A Ghostty step whose program was deleted, so binding it is a GL error. Call it after every
/// library the test keeps was made: no program created later may reuse the deleted name.
fn stale_step(fx: &Fixture) -> StackStep {
    let (mut lib, chain) = library_with(fx, &[inline(PASSTHROUGH)]);
    let step = steps(&lib, &chain).expect("ready")[0];
    shaded::release_chain(&mut lib, fx.gl(), &chain);
    step
}

#[test]
fn a_step_error_is_blamed_on_its_own_slot() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (good_lib, good) = library_with(&fx, &[inline(HALVES)]);
        let stale = stale_step(&fx);
        let mut stack = steps(&good_lib, &good).expect("ready");
        stack.push(stale);
        let mut p = fx.params(&snap);
        p.shader = at(&good, 0, 0);
        for frame in 0..2 {
            let err = failure(&mut fx, &snap, &p, &stack);
            assert!(retry(&err), "{api:?} frame {frame}: {err}");
        }
        match failure(&mut fx, &snap, &p, &stack) {
            RenderError::Gl(GlError::ShaderFailed { slot, .. }) => {
                assert_eq!(slot, stale.slot, "{api:?}: the good step is not blamed")
            }
            other => panic!("{api:?}: {other}"),
        }
    }
}

#[test]
fn a_failure_no_step_explains_stops_the_whole_stack() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(HALVES)]);
        let stack = steps(&lib, &chain).expect("ready");
        let mut p = fx.params(&snap);
        p.shader = at(&chain, 0, 0);
        fx.gl().fail_composites(3);
        for frame in 0..2 {
            let err = failure(&mut fx, &snap, &p, &stack);
            assert!(retry(&err), "{api:?} frame {frame}: {err}");
        }
        let err = failure(&mut fx, &snap, &p, &stack);
        assert!(
            matches!(err, RenderError::Gl(GlError::StackFailed(_))),
            "{api:?}: {err}"
        );
        let stats = fx.frame_shaded(&snap, &p, &stack);
        assert_eq!(
            stats.shader_passes, 1,
            "{api:?}: renders once the cause is gone"
        );
    }
}

#[test]
fn a_success_another_stack_or_an_unshaded_frame_starts_the_counts_over() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (good_lib, good) = library_with(&fx, &[inline(HALVES)]);
        let stale = stale_step(&fx);
        let good_steps = steps(&good_lib, &good).expect("ready");
        let failing = vec![good_steps[0], stale];
        let mut p = fx.params(&snap);
        let unshaded = p.clone();
        p.shader = at(&good, 0, 0);
        let twice = |fx: &mut Fixture, stack: &[StackStep]| {
            for _ in 0..2 {
                let err = failure(fx, &snap, &p, stack);
                assert!(retry(&err), "{api:?}: {err}");
            }
        };

        twice(&mut fx, &failing);
        fx.frame_shaded(&snap, &p, &good_steps);
        twice(&mut fx, &failing);

        let moved = StackStep {
            slot: shaded::fresh_slot(),
            ..stale
        };
        let other = vec![good_steps[0], moved];
        twice(&mut fx, &other);

        fx.frame(&snap, &unshaded);
        twice(&mut fx, &other);
        assert!(
            matches!(failure(&mut fx, &snap, &p, &other), RenderError::Gl(GlError::ShaderFailed { slot, .. }) if slot == moved.slot),
            "{api:?}"
        );
    }
}

/// One small buffer and a front step.
const BUFFERED: &str = "#pragma tililix
#pragma tililix buffer A size 4x4
vec4 bufferA(vec2 fragCoord) { return vec4(1.0); }
vec4 front(vec2 fragCoord, vec4 picture) { return picture; }
";

#[test]
fn an_allocation_failure_stops_its_shader_on_the_third_frame() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(BLUE_POND), inline(BUFFERED)]);
        let stack = steps(&lib, &chain).expect("ready");
        let mut p = fx.params(&snap);
        p.shader = at(&chain, 0, 0);
        fx.gl().refuse_float_textures(true);
        for frame in 0..2 {
            let err = failure(&mut fx, &snap, &p, &stack);
            assert!(
                matches!(err, RenderError::Gl(GlError::Code(0x0505))),
                "{api:?} frame {frame}: {err}"
            );
        }
        let err = failure(&mut fx, &snap, &p, &stack);
        fx.gl().refuse_float_textures(false);
        match err {
            RenderError::Gl(GlError::ShaderFailed { slot, message }) => {
                assert_eq!(
                    slot, chain.slots[1],
                    "{api:?}: the buffered shader, not the pond"
                );
                assert_eq!(message, OUT_OF_MEMORY_MESSAGE);
            }
            other => panic!("{api:?}: {other}"),
        }
        let stats = fx.frame_shaded(&snap, &p, &stack);
        assert_eq!(
            stats.shader_passes, 3,
            "{api:?}: buffer A, background, front"
        );
    }
}

#[test]
fn stack_programs_that_fail_to_build_stop_the_stack_at_once() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(BLUE_POND)]);
        let stack = steps(&lib, &chain).expect("ready");
        let mut p = fx.params(&snap);
        p.shader = at(&chain, 0, 0);
        fx.gl().break_stack_programs();
        let err = failure(&mut fx, &snap, &p, &stack);
        assert!(
            matches!(&err, RenderError::Gl(GlError::StackFailed(m)) if m.contains("stack programs")),
            "{api:?}: {err}"
        );
    }
}
