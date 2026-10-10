//! Per-frame counters and memory of shaded frames: draw calls, pass count, texture bytes,
//! animation-only frames, hide, path switches, context loss, resize, the unshaded fallbacks,
//! failures, and what the uniforms carry.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::{px, refresh};
use shaded::{
    at, decode, inline, library_with, scene, CURSOR_BOX, FEED, HALVES, PASSTHROUGH, TIME_RED,
};
use tililix_render::frame::FrameRenderer;
use tililix_render::shader::library::{ChainStatus, PassProgram, ShaderLibrary};
use tililix_render::testing::apis_under_test;
use tililix_render::types::{CursorStyle, FrameParams, GlError, PresentMode, RenderError};

#[test]
fn a_shaded_frame_draws_the_scene_then_n_passes_and_one_composite() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut p = fx.params(&snap);
        fx.renderer.set_present_mode(PresentMode::Direct);
        let scene_draws = fx.frame(&snap, &p).draw_calls;
        fx.renderer.set_present_mode(PresentMode::FinalPass);
        let final_pass = fx.frame(&snap, &p).draw_calls;
        assert_eq!(final_pass, scene_draws + 1, "{api:?}");
        for n in [1u32, 2, 3] {
            fx.destroy();
            let sources = vec![inline(PASSTHROUGH); n as usize];
            let (lib, chain) = library_with(&fx, &sources);
            p.shader = at(chain, 0, 0);
            let stats = fx.frame_shaded(&snap, &p, lib.programs(chain).expect("ready"));
            assert_eq!(stats.shader_passes, n, "{api:?}");
            assert_eq!(stats.draw_calls, scene_draws + n + 1, "{api:?} n={n}");
            assert_eq!(
                stats.draw_calls,
                final_pass + n,
                "{api:?}: the composite replaces the final pass"
            );
        }
    }
}

#[test]
fn shader_textures_stay_within_the_pool_scene_and_two_pass_targets() {
    for api in apis_under_test() {
        for (n, pass_targets) in [(1usize, 1u64), (3, 2)] {
            let (mut fx, _term, snap) = scene(api);
            let (lib, chain) = library_with(&fx, &vec![inline(PASSTHROUGH); n]);
            let passes = lib.programs(chain).expect("ready");
            let mut p = fx.params(&snap);
            p.top_inset_px = 34;
            p.size_px.1 += 34;
            p.shader = at(chain, 0, 0);
            let (w, h) = p.size_px;
            let full = u64::from(w) * u64::from(h) * 4;
            let cell = u64::from(w) * u64::from(h - 34) * 4;
            let held: Vec<_> = (0..3)
                .map(|_| fx.try_render_shaded(&snap, &p, passes).expect("frame"))
                .collect();
            let resident = held[2].stats.texture_bytes_resident;
            assert_eq!(
                resident,
                3 * full + (1 + pass_targets) * cell,
                "{api:?} n={n}"
            );
            assert!(resident <= (3 + 1 + pass_targets) * full);
            held.into_iter().for_each(|f| fx.reclaim(f));
        }
    }
}

#[test]
fn an_animation_only_frame_redraws_no_scene() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(TIME_RED)]);
        let passes = lib.programs(chain).expect("ready");
        let mut p = fx.params(&snap);
        p.shader = at(chain, 0, 1_000);
        let (first, img1) = fx.draw_shaded(&snap, &p, passes);
        assert_eq!(first.rows_rebuilt, 3, "{api:?}");
        p.shader = at(chain, 1, 1_250);
        let (second, img2) = fx.draw_shaded(&snap, &p, passes);
        assert_eq!(second.rows_rebuilt, 0, "{api:?}");
        assert_eq!(second.upload_instance_bytes, 0, "{api:?}");
        assert_eq!(second.upload_atlas_bytes, 0, "{api:?}");
        assert_eq!(second.draw_calls, 2, "{api:?}: one pass and the composite");
        assert!(px(&img1, (2, 2))[0] <= 1, "{api:?}: fract(1.0) = 0");
        assert!(
            (decode(px(&img2, (2, 2))[0]) - 0.25).abs() < 0.01,
            "{api:?}: fract(1.25) = 0.25, got {:?}",
            px(&img2, (2, 2))
        );
        refresh(&mut term, &mut snap, b"!");
        p.shader = at(chain, 2, 1_300);
        let third = fx.frame_shaded(&snap, &p, passes);
        assert!(
            third.rows_rebuilt >= 1 && third.draw_calls > 2,
            "{api:?}: {third:?}"
        );
    }
}

#[test]
fn hiding_frees_the_shader_targets_and_reveal_recreates_them() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(HALVES)]);
        let passes = lib.programs(chain).expect("ready");
        let mut p = fx.params(&snap);
        p.shader = at(chain, 0, 0);
        fx.frame_shaded(&snap, &p, passes);
        fx.hide(None);
        let memory = fx.renderer.memory();
        assert_eq!(
            (memory.textures, memory.texture_bytes, memory.instance_bytes),
            (0, 0, 0),
            "{api:?}"
        );
        let stats = fx.frame_shaded(&snap, &p, passes);
        assert_eq!(
            stats.rows_rebuilt, 3,
            "{api:?}: full rebuild after a reveal"
        );
        assert_eq!(
            fx.renderer.memory().textures,
            3,
            "{api:?}: pool + scene + one pass target"
        );
    }
}

#[test]
fn leaving_the_chain_frees_its_targets() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(HALVES)]);
        let mut p = fx.params(&snap);
        let unshaded = p.clone();
        p.shader = at(chain, 0, 0);
        fx.frame_shaded(&snap, &p, lib.programs(chain).expect("ready"));
        fx.frame(&snap, &unshaded);
        let memory = fx.renderer.memory();
        let full = u64::from(p.size_px.0) * u64::from(p.size_px.1) * 4;
        assert_eq!(memory.textures, 2, "{api:?}: pool + full-size scene");
        assert_eq!(memory.texture_bytes, 2 * full, "{api:?}");
    }
}

#[test]
fn a_lost_context_forgets_the_shader_targets_and_shading_resumes() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (mut lib, chain) = library_with(&fx, &[inline(HALVES)]);
        let mut p = fx.params(&snap);
        p.shader = at(chain, 0, 0);
        fx.frame_shaded(&snap, &p, lib.programs(chain).expect("ready"));
        fx.context_lost();
        lib.context_lost();
        let memory = fx.renderer.memory();
        assert_eq!(
            (memory.texture_bytes, memory.instance_bytes),
            (0, 0),
            "{api:?}"
        );
        assert_eq!(shaded::settle(&mut lib, fx.gl(), chain), ChainStatus::Ready);
        let stats = fx.frame_shaded(&snap, &p, lib.programs(chain).expect("ready again"));
        assert_eq!(stats.shader_passes, 1, "{api:?}");
    }
}

#[test]
fn a_resize_reallocates_the_shader_targets() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(HALVES)]);
        let passes = lib.programs(chain).expect("ready");
        let mut p = fx.params(&snap);
        p.shader = at(chain, 0, 0);
        fx.frame_shaded(&snap, &p, passes);
        p.size_px.0 += 10;
        let stats = fx.frame_shaded(&snap, &p, passes);
        assert_eq!(
            stats.texture_allocations, 3,
            "{api:?}: pool texture, scene, pass target"
        );
        let (w, h) = p.size_px;
        assert_eq!(
            fx.renderer.memory().texture_bytes,
            3 * u64::from(w) * u64::from(h) * 4,
            "{api:?}: one pool texture of each size freed"
        );
    }
}

#[test]
fn no_cell_area_or_no_pass_renders_unshaded() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(HALVES)]);
        let mut p = fx.params(&snap);
        p.shader = at(chain, 0, 0);
        let empty = fx.frame_shaded(&snap, &p, &[]);
        assert_eq!(empty.shader_passes, 0, "{api:?}: no passes");
        let mut no_cells = p.clone();
        no_cells.top_inset_px = no_cells.size_px.1;
        let header_only = fx.frame_shaded(&snap, &no_cells, lib.programs(chain).expect("ready"));
        assert_eq!(
            header_only.shader_passes, 0,
            "{api:?}: zero-height cell area"
        );
        let unshaded = FrameParams { shader: None, ..p };
        let plain = fx.frame_shaded(&snap, &unshaded, lib.programs(chain).expect("ready"));
        assert_eq!(plain.shader_passes, 0, "{api:?}: no shader frame");
    }
}

/// A frame through programs whose GL objects were deleted: a GL error, never a panic.
fn failing(
    fx: &mut fixture::Fixture,
    snap: &tililix_vt::snapshot::Snapshot,
    p: &tililix_render::types::FrameParams,
    stale: &[PassProgram],
) -> RenderError {
    match fx.try_render_shaded(snap, p, stale) {
        Err(err) => err,
        Ok(frame) => panic!("a deleted program must fail: {:?}", frame.stats),
    }
}

#[test]
fn three_failing_shader_frames_in_a_row_fail_the_chain() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (mut doomed_lib, doomed) = library_with(&fx, &[inline(PASSTHROUGH)]);
        let (good_lib, good) = library_with(&fx, &[inline(HALVES)]);
        let stale: Vec<PassProgram> = doomed_lib.programs(doomed).expect("ready").to_vec();
        let mut p = fx.params(&snap);
        p.shader = at(doomed, 0, 0);
        fx.frame_shaded(&snap, &p, &stale);
        doomed_lib.release_chain(fx.gl(), doomed);
        let plain = |err: &RenderError| matches!(err, RenderError::Gl(e) if !e.to_string().contains("shader chain failed"));
        for attempt in 0..2 {
            let err = failing(&mut fx, &snap, &p, &stale);
            assert!(plain(&err), "{api:?} attempt {attempt}: {err}");
        }
        let mut good_p = p.clone();
        good_p.shader = at(good, 0, 0);
        fx.frame_shaded(&snap, &good_p, good_lib.programs(good).expect("ready"));
        for attempt in 0..2 {
            let err = failing(&mut fx, &snap, &p, &stale);
            assert!(
                plain(&err),
                "{api:?}: a success reset the count ({attempt}): {err}"
            );
        }
        match failing(&mut fx, &snap, &p, &stale) {
            RenderError::Gl(GlError::Shader(message)) => {
                assert!(
                    message.starts_with("shader chain failed: "),
                    "{api:?}: {message}"
                )
            }
            other => panic!("{api:?}: {other}"),
        }
        fx.frame_shaded(&snap, &good_p, good_lib.programs(good).expect("ready"));
    }
}

/// Linear (red, green, blue) at `xy`.
fn linear(img: &golden_common::Image, xy: (u32, u32)) -> [f64; 3] {
    let c = px(img, xy);
    [decode(c[0]), decode(c[1]), decode(c[2])]
}

#[test]
fn uniforms_carry_pane_time_the_cell_area_and_count_shader_frames_only() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (lib, chain) = library_with(&fx, &[inline(FEED)]);
        let passes = lib.programs(chain).expect("ready");
        let mut p = fx.params(&snap);
        p.top_inset_px = 34;
        p.size_px.1 += 34;
        let cell_height = f64::from(p.size_px.1 - 34);
        p.shader = at(chain, 0, 2_500);
        let (_, first) = fx.draw_shaded(&snap, &p, passes);
        let [frame_a, time, height] = linear(&first, (1, 40));
        assert!(
            (time * 10.0 - 2.5).abs() < 0.05,
            "{api:?}: iTime {}",
            time * 10.0
        );
        assert!(
            (height * 1000.0 - cell_height).abs() < 1.5,
            "{api:?}: iResolution.y {} for a {cell_height} px cell area",
            height * 1000.0
        );
        let unshaded = FrameParams {
            shader: None,
            ..p.clone()
        };
        fx.frame(&snap, &unshaded);
        p.shader = at(chain, 1, 2_600);
        let (_, second) = fx.draw_shaded(&snap, &p, passes);
        let [frame_b, ..] = linear(&second, (1, 40));
        assert_eq!(
            (frame_b * 255.0).round() - (frame_a * 255.0).round(),
            1.0,
            "{api:?}: iFrame counts shader frames only"
        );
    }
}

#[test]
fn the_cursor_uniform_frames_the_drawn_cursor() {
    for api in apis_under_test() {
        for style in [CursorStyle::Block, CursorStyle::Bar, CursorStyle::Underline] {
            let (mut fx, mut term, mut snap) = scene(api);
            refresh(&mut term, &mut snap, b"\x1b[2;4H");
            let (lib, chain) = library_with(&fx, &[inline(CURSOR_BOX)]);
            let mut p = fx.params(&snap);
            p.top_inset_px = 34;
            p.size_px.1 += 34;
            p.cursor_visible = true;
            p.cursor_style = style;
            p.shader = at(chain, 0, 0);
            let (_, img) = fx.draw_shaded(&snap, &p, lib.programs(chain).expect("ready"));
            let m = fx.metrics;
            let (w, h, dy) = match style {
                CursorStyle::Bar => (2, m.height, 0),
                CursorStyle::Underline => (m.width, 2, m.height - 2),
                _ => (m.width, m.height, 0),
            };
            let (x0, y0) = (3 * m.width, 34 + m.height + dy);
            let white: Vec<(u32, u32)> = (0..img.height)
                .flat_map(|y| (0..img.width).map(move |x| (x, y)))
                .filter(|&xy| px(&img, xy) == [255; 4])
                .collect();
            let expected: Vec<(u32, u32)> = (y0..y0 + h)
                .flat_map(|y| (x0..x0 + w).map(move |x| (x, y)))
                .collect();
            assert_eq!(white, expected, "{api:?} {style:?}");
        }
    }
}

/// True for a frame error that has not (yet) failed the chain.
fn not_yet_failed(err: &RenderError) -> bool {
    matches!(err, RenderError::Gl(e) if !e.to_string().contains("shader chain failed"))
}

/// True for the error that fails the chain.
fn chain_failed(err: &RenderError) -> bool {
    matches!(err, RenderError::Gl(GlError::Shader(m)) if m.starts_with("shader chain failed: "))
}

#[test]
fn failures_of_another_chain_or_before_an_unshaded_frame_do_not_count() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut lib = ShaderLibrary::new(fx.gl().caps());
        let a = lib.request_chain(fx.gl(), &[inline(PASSTHROUGH)]);
        let b = lib.request_chain(fx.gl(), &[inline(HALVES)]);
        assert_eq!(shaded::settle(&mut lib, fx.gl(), a), ChainStatus::Ready);
        let stale: Vec<PassProgram> = lib.programs(a).expect("ready").to_vec();
        let mut pa = fx.params(&snap);
        let unshaded = pa.clone();
        pa.shader = at(a, 0, 0);
        let mut pb = pa.clone();
        pb.shader = at(b, 0, 0);
        fx.frame_shaded(&snap, &pa, &stale);
        lib.release_chain(fx.gl(), a);

        for _ in 0..2 {
            assert!(
                not_yet_failed(&failing(&mut fx, &snap, &pa, &stale)),
                "{api:?}"
            );
        }
        for attempt in 0..2 {
            let err = failing(&mut fx, &snap, &pb, &stale);
            assert!(
                not_yet_failed(&err),
                "{api:?}: another chain starts over ({attempt}): {err}"
            );
        }
        assert!(
            chain_failed(&failing(&mut fx, &snap, &pb, &stale)),
            "{api:?}"
        );

        for _ in 0..2 {
            assert!(
                not_yet_failed(&failing(&mut fx, &snap, &pa, &stale)),
                "{api:?}"
            );
        }
        fx.frame(&snap, &unshaded);
        for attempt in 0..2 {
            let err = failing(&mut fx, &snap, &pa, &stale);
            assert!(
                not_yet_failed(&err),
                "{api:?}: an unshaded frame starts over ({attempt}): {err}"
            );
        }
        assert!(
            chain_failed(&failing(&mut fx, &snap, &pa, &stale)),
            "{api:?}"
        );
    }
}

#[test]
fn a_composite_that_fails_to_build_is_not_retried_and_fails_the_chains() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let (mut lib, chain) = library_with(&fx, &[inline(HALVES)]);
        let passes: Vec<PassProgram> = lib.programs(chain).expect("ready").to_vec();
        let mut p = fx.params(&snap);
        p.shader = at(chain, 0, 0);
        fx.gl().break_composite();
        let before = fx.gl().composite_attempts();
        for frame in 0..3 {
            let stats = fx.frame_shaded(&snap, &p, &passes);
            assert_eq!(stats.shader_passes, 0, "{api:?} frame {frame}: unshaded");
        }
        assert_eq!(
            fx.gl().composite_attempts(),
            before + 1,
            "{api:?}: one failed build, then the cached failure"
        );
        let failed = |status: &ChainStatus| {
            matches!(status, ChainStatus::Failed { file: 0, log }
                if log.iter().any(|l| l.contains("composite")))
        };
        let changes = lib.poll(fx.gl());
        assert!(
            changes.iter().any(|(id, s)| *id == chain && failed(s)),
            "{api:?}: {changes:?}"
        );
        assert!(lib.programs(chain).is_none(), "{api:?}");
        assert!(
            lib.composite_failed(chain),
            "{api:?}: told apart from a pass failure"
        );
        let mut other = ShaderLibrary::new(fx.gl().caps());
        let next = other.request_chain(fx.gl(), &[inline(PASSTHROUGH)]);
        assert!(
            failed(&shaded::settle(&mut other, fx.gl(), next)),
            "{api:?}"
        );
        assert_eq!(
            fx.gl().composite_attempts(),
            before + 1,
            "{api:?}: still cached"
        );
    }
}
