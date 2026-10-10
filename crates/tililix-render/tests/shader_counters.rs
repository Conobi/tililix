//! Per-frame counters and memory of shaded frames: draw calls, pass count, texture bytes,
//! animation-only frames, hide, path switches, context loss, resize, the unshaded fallbacks,
//! failures, and what the uniforms carry.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use shaded::{at, inline, library_with, scene, PASSTHROUGH};
use tililix_render::frame::FrameRenderer;
use tililix_render::testing::apis_under_test;
use tililix_render::types::PresentMode;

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
            assert_eq!(stats.draw_calls, final_pass + n, "{api:?}: the composite replaces the final pass");
        }
    }
}
