//! A chain held in `Compiling` (the driver never finishing) leaves frames on the unshaded
//! path with nothing waiting; releasing it shades the next frame.
//!
//! The renderer has no GL call counters, so "no compile or link status query in a frame" is not
//! counted here: it holds by construction. The frame path (`FrameRenderer::render_shaded`)
//! never sees the `ShaderLibrary`, only the linked `PassProgram`s the caller hands it, and the
//! only shader build it can reach is the composite program, which the library builds outside
//! any frame and whose outcome `Gl` caches for the context's life. Every status query lives in
//! `ShaderLibrary::{request_chain, poll}`, which the caller runs from an idle.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::px;
use shaded::{at, inline, scene, without_parallel, worst_diff, HALVES};
use tililix_render::shader::library::{ChainStatus, ShaderLibrary};
use tililix_render::testing::apis_under_test;

#[test]
fn a_chain_held_compiling_leaves_frames_unshaded() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = scene(api);
        let mut lib = ShaderLibrary::new(&without_parallel(fx.gl().caps()));
        let chain = lib.request_chain(fx.gl(), &[inline(HALVES)]);
        lib.hold_compiling(chain, true);
        for _ in 0..3 {
            assert!(
                lib.poll(fx.gl()).iter().all(|(id, _)| *id != chain),
                "{api:?}"
            );
        }
        assert_eq!(lib.status(chain), ChainStatus::Compiling);
        assert!(lib.programs(chain).is_none());
        assert!(lib.is_compiling(), "{api:?}: the caller keeps polling");

        let mut p = fx.params(&snap);
        let (plain_stats, plain) = fx.draw(&snap, &p);
        p.shader = at(chain, 0, 0);
        let passes = lib.programs(chain).unwrap_or(&[]);
        let (stats, img) = fx.draw_shaded(&snap, &p, passes);
        assert_eq!(stats.shader_passes, 0, "{api:?}");
        assert_eq!(stats.draw_calls, plain_stats.draw_calls, "{api:?}");
        assert_eq!(worst_diff(&plain, &img), 0, "{api:?}");

        lib.hold_compiling(chain, false);
        assert_eq!(
            lib.poll(fx.gl()),
            vec![(chain, ChainStatus::Ready)],
            "{api:?}"
        );
        let (stats, shaded) = fx.draw_shaded(&snap, &p, lib.programs(chain).expect("ready"));
        assert_eq!(stats.shader_passes, 1, "{api:?}");
        assert_eq!(
            px(&shaded, (1, 1)),
            [0, 0, 255, 255],
            "{api:?}: shaded at last"
        );
    }
}
