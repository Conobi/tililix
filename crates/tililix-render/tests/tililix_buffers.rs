//! Buffers A–D in frames: the Shadertoy order rule, per-buffer frame counters, what a resize,
//! a hidden pane and a lost context clear, 16- vs 32-bit precision, float support, load time,
//! and slots leaving the stack.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::{px, Fixture};
use golden_common::Image;
use shaded::{at, decode, inline, library_with, scene, settle, steps, ChainStatus, BLUE_POND};
use tililix_render::compat::Snapshot;
use tililix_render::frame::FrameRenderer;
use tililix_render::gl::GlCaps;
use tililix_render::shader::library::{FailureKind, ShaderFailure, ShaderLibrary, ShaderStatus};
use tililix_render::testing::apis_under_test;
use tililix_render::types::FrameParams;

/// A counts frames; A.g reads B's previous value; B copies A's new one.
const ORDER: &str = "#pragma tililix
#pragma tililix buffer A size 1x1 precision 32
#pragma tililix buffer B size 1x1 precision 32
vec4 bufferA(vec2 fragCoord) {
    vec4 a = texelFetch(BufferA, ivec2(0), 0);
    return vec4(a.r + 1.0, texelFetch(BufferB, ivec2(0), 0).r, 0.0, 1.0);
}
vec4 bufferB(vec2 fragCoord) {
    return vec4(texelFetch(BufferA, ivec2(0), 0).r, 0.0, 0.0, 1.0);
}
vec4 background(vec2 fragCoord, vec4 picture) {
    vec4 a = texelFetch(BufferA, ivec2(0), 0);
    return vec4(a.r / 255.0, a.g / 255.0, texelFetch(BufferB, ivec2(0), 0).r / 255.0, 1.0);
}
";
/// A small counting buffer (A) and a pane-sized one (B); blue packs their frame counters
/// (`x + 16 y`).
const SMALL_AND_PANE: &str = "#pragma tililix
#pragma tililix buffer A size 1x1 precision 32
#pragma tililix buffer B precision 32
vec4 bufferA(vec2 fragCoord) {
    return texelFetch(BufferA, ivec2(0), 0) + vec4(1.0);
}
vec4 bufferB(vec2 fragCoord) {
    return texelFetch(BufferB, ivec2(0), 0) + vec4(1.0);
}
vec4 background(vec2 fragCoord, vec4 picture) {
    float a = texelFetch(BufferA, ivec2(0), 0).r;
    float b = texelFetch(BufferB, ivec2(0), 0).r;
    return vec4(a / 255.0, b / 255.0, float(tililixBufferFrame.x + 16 * tililixBufferFrame.y) / 255.0, 1.0);
}
";
/// 2049 stored at 16 and 32 bits: half floats round it to 2048.
const PRECISION: &str = "#pragma tililix
#pragma tililix buffer A size 1x1 precision 16
#pragma tililix buffer B size 1x1 precision 32
vec4 bufferA(vec2 fragCoord) { return vec4(2049.0); }
vec4 bufferB(vec2 fragCoord) { return vec4(2049.0); }
vec4 background(vec2 fragCoord, vec4 picture) {
    float a = texelFetch(BufferA, ivec2(0), 0).r - 2048.0;
    float b = texelFetch(BufferB, ivec2(0), 0).r - 2048.0;
    return vec4(a, b, 0.0, 1.0);
}
";
/// Letter moves only: they need float targets too.
const MOVE_ONLY: &str = "#pragma tililix
vec2 moveLetter(ivec2 cell) {
    return vec2(0.0);
}
";
/// Seconds since the shader first ran in the pane, tenths in red.
const LOAD_TIME: &str = "#pragma tililix
vec4 background(vec2 fragCoord, vec4 picture) {
    return vec4(tililixLoadTime / 10.0, 0.0, 0.0, 1.0);
}
";

/// The small integer a background wrote as `n / 255` into channel `c` at an empty cell.
fn count(fx: &Fixture, p: &FrameParams, img: &Image, c: usize) -> u32 {
    let value = decode(px(img, fx.center(p, 1, 15))[c]) * 255.0;
    value.round() as u32
}

/// Draws `how_many` frames of the ready chain in `lib` from `first_ms`, 16 ms apart; the last one.
fn frames(
    fx: &mut Fixture,
    snap: &Snapshot,
    p: &mut FrameParams,
    lib: &ShaderLibrary,
    chain: &shaded::Chain,
    first_ms: u64,
    how_many: u64,
) -> Image {
    let stack = steps(lib, chain).expect("ready");
    let mut last = None;
    for n in 0..how_many {
        p.shader = at(chain, first_ms + n, first_ms + n * 16);
        last = Some(fx.draw_shaded(snap, p, &stack).1);
    }
    last.expect("at least one frame")
}

#[test]
fn a_buffer_reads_the_new_earlier_buffers_and_the_previous_later_ones() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(ORDER)]);
        let mut p = fx.params(&snap);
        for n in 1..=3u32 {
            let img = frames(&mut fx, &snap, &mut p, &lib, &chain, u64::from(n) * 100, 1);
            let read = (
                count(&fx, &p, &img, 0),
                count(&fx, &p, &img, 1),
                count(&fx, &p, &img, 2),
            );
            assert_eq!(
                read,
                (n, n - 1, n),
                "{api:?} frame {n}: (A, B seen by A, B)"
            );
        }
    }
}

#[test]
fn a_resize_clears_pane_sized_buffers_only_and_counters_follow() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(SMALL_AND_PANE)]);
        let mut p = fx.params(&snap);
        let img = frames(&mut fx, &snap, &mut p, &lib, &chain, 0, 2);
        assert_eq!(
            (count(&fx, &p, &img, 0), count(&fx, &p, &img, 1)),
            (2, 2),
            "{api:?}"
        );
        assert_eq!(
            count(&fx, &p, &img, 2),
            1 + 16,
            "{api:?}: both counters read 1 on frame 2"
        );
        p.size_px.0 += fx.metrics.width;
        let img = frames(&mut fx, &snap, &mut p, &lib, &chain, 10, 1);
        assert_eq!(
            (count(&fx, &p, &img, 0), count(&fx, &p, &img, 1)),
            (3, 1),
            "{api:?}"
        );
        assert_eq!(
            count(&fx, &p, &img, 2),
            2,
            "{api:?}: A counts on, B restarted at 0"
        );
    }
}

#[test]
fn a_hidden_pane_frees_pane_sized_buffers_and_keeps_small_ones() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(SMALL_AND_PANE)]);
        let mut p = fx.params(&snap);
        frames(&mut fx, &snap, &mut p, &lib, &chain, 0, 2);
        fx.hide(None);
        let memory = fx.renderer.memory();
        assert_eq!(
            (memory.textures, memory.texture_bytes),
            (2, 2 * 16),
            "{api:?}: buffer A's two texels"
        );
        let img = frames(&mut fx, &snap, &mut p, &lib, &chain, 10, 1);
        assert_eq!(
            (count(&fx, &p, &img, 0), count(&fx, &p, &img, 1)),
            (3, 1),
            "{api:?}"
        );
    }
}

#[test]
fn a_lost_context_clears_every_buffer_and_restarts_load_time() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (mut lib, chain) = library_with(&fx, &[inline(SMALL_AND_PANE)]);
        let (mut timed_lib, timed) = library_with(&fx, &[inline(LOAD_TIME)]);
        let mut p = fx.params(&snap);
        frames(&mut fx, &snap, &mut p, &lib, &chain, 0, 2);
        frames(&mut fx, &snap, &mut p, &timed_lib, &timed, 1_000, 1);
        fx.context_lost();
        lib.context_lost();
        timed_lib.context_lost();
        assert_eq!(settle(&mut lib, fx.gl(), &chain), ChainStatus::Ready);
        assert_eq!(settle(&mut timed_lib, fx.gl(), &timed), ChainStatus::Ready);
        let img = frames(&mut fx, &snap, &mut p, &lib, &chain, 5_000, 1);
        assert_eq!(
            (count(&fx, &p, &img, 0), count(&fx, &p, &img, 1)),
            (1, 1),
            "{api:?}"
        );
        let img = frames(&mut fx, &snap, &mut p, &timed_lib, &timed, 9_000, 1);
        assert_eq!(
            px(&img, fx.center(&p, 1, 15))[0],
            0,
            "{api:?}: load time starts over"
        );
    }
}

#[test]
fn half_floats_round_where_full_floats_keep_the_value() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(PRECISION)]);
        let mut p = fx.params(&snap);
        let img = frames(&mut fx, &snap, &mut p, &lib, &chain, 0, 1);
        assert_eq!(px(&img, fx.center(&p, 1, 15)), [0, 255, 0, 255], "{api:?}");
    }
}

#[test]
fn without_float_targets_a_shader_with_buffers_fails_and_others_run() {
    for api in apis_under_test() {
        let (fx, _term, _snap) = scene(api);
        let caps = GlCaps {
            float_targets: false,
            ..fx.gl().caps().clone()
        };
        let mut lib = ShaderLibrary::new(&caps);
        let buffered = lib.request(fx.gl(), &inline(ORDER));
        let moving = lib.request(fx.gl(), &inline(MOVE_ONLY));
        let plain = lib.request(fx.gl(), &inline(BLUE_POND));
        for refused in [buffered, moving] {
            assert!(
                matches!(
                    shaded::settle_shader(&mut lib, fx.gl(), refused),
                    ShaderStatus::Failed(ShaderFailure {
                        kind: FailureKind::NeedsFloatBuffers,
                        ..
                    })
                ),
                "{api:?}"
            );
        }
        assert_eq!(
            shaded::settle_shader(&mut lib, fx.gl(), plain),
            ShaderStatus::Ready,
            "{api:?}"
        );
    }
}

#[test]
fn load_time_runs_from_the_slots_first_frame_and_a_fresh_slot_restarts_it() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (mut lib, chain) = library_with(&fx, &[inline(LOAD_TIME)]);
        let mut p = fx.params(&snap);
        let first = frames(&mut fx, &snap, &mut p, &lib, &chain, 1_000, 1);
        assert_eq!(px(&first, fx.center(&p, 1, 15))[0], 0, "{api:?}");
        p.shader = at(&chain, 1, 2_000);
        let (_, later) = fx.draw_shaded(&snap, &p, &steps(&lib, &chain).expect("ready"));
        let tenths = decode(px(&later, fx.center(&p, 1, 15))[0]) * 10.0;
        assert!(
            (tenths - 1.0).abs() < 0.05,
            "{api:?}: one second later reads {tenths}"
        );
        let fresh = shaded::request_chain(&mut lib, fx.gl(), &[inline(LOAD_TIME)]);
        let img = frames(&mut fx, &snap, &mut p, &lib, &fresh, 9_000, 1);
        assert_eq!(
            px(&img, fx.center(&p, 1, 15))[0],
            0,
            "{api:?}: a fresh slot starts at 0"
        );
    }
}

#[test]
fn a_slot_leaving_the_stack_frees_its_buffers() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(ORDER), inline(BLUE_POND)]);
        let mut p = fx.params(&snap);
        frames(&mut fx, &snap, &mut p, &lib, &chain, 0, 1);
        let with = fx.renderer.memory().texture_bytes;
        let only_pond = shaded::Chain {
            shaders: chain.shaders[1..].to_vec(),
            slots: chain.slots[1..].to_vec(),
        };
        frames(&mut fx, &snap, &mut p, &lib, &only_pond, 10, 1);
        assert_eq!(
            with - fx.renderer.memory().texture_bytes,
            2 * 2 * 16,
            "{api:?}: A and B, two texels each"
        );
    }
}

/// A koi-style state buffer: 32 × 32, 32-bit, counting frames in every texel.
const KOI_STATE: &str = "#pragma tililix
#pragma tililix buffer A size 32x32 precision 32
vec4 bufferA(vec2 fragCoord) {
    return texelFetch(BufferA, ivec2(fragCoord), 0) + vec4(1.0);
}
vec4 background(vec2 fragCoord, vec4 picture) {
    return vec4(texelFetch(BufferA, ivec2(31, 31), 0).r / 255.0, 0.0, 0.0, 1.0);
}
";

#[test]
fn a_frame_with_no_cell_area_keeps_small_buffers() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(KOI_STATE)]);
        let mut p = fx.params(&snap);
        frames(&mut fx, &snap, &mut p, &lib, &chain, 0, 2);
        let mut collapsed = p.clone();
        collapsed.top_inset_px = collapsed.size_px.1;
        collapsed.shader = at(&chain, 2, 32);
        fx.draw_shaded(&snap, &collapsed, &steps(&lib, &chain).expect("ready"));
        let img = frames(&mut fx, &snap, &mut p, &lib, &chain, 10, 1);
        assert_eq!(
            count(&fx, &p, &img, 0),
            3,
            "{api:?}: the koi state survived the collapsed frame"
        );
    }
}
