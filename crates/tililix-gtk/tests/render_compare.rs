//! Back-to-back Cairo vs GL frame CPU on the same scenes, one process, one sitting: the gate
//! before the Cairo renderer is deleted. No baseline is stored; both sides run here.

mod cairo_runner;
#[path = "../../tililix-render/tests/font_common/mod.rs"]
mod font_common;
#[path = "../../tililix-render/tests/gl_runner/mod.rs"]
mod gl_runner;
#[path = "../../tililix-render/tests/scene_common/mod.rs"]
mod scene_common;

use cairo_runner::CairoRunner;
use gl_runner::GlRunner;
use scene_common::{run_scene, SceneId, SceneRenderer};
use tililix_render::gl::GlApi;

/// GL p95 at most this fraction of Cairo p95 on the same scene.
const LIMITS: [(SceneId, f64); 3] = [
    (SceneId::Sgr200x50, 1.0),
    (SceneId::Unicode200x50, 1.0),
    (SceneId::Flood4x, 0.5),
];

#[test]
#[ignore = "gate: cargo test --release -p tililix-gtk --features test-egl --test render_compare -- --ignored --nocapture --test-threads=1"]
fn gl_beats_cairo_back_to_back() {
    let mut gl = GlRunner::new(GlApi::Gles30).expect("GL context on the render node");
    assert!(
        !gl.is_software(),
        "render_compare gates on a hardware GL driver; found {}",
        gl.driver()
    );
    let mut cairo = CairoRunner::new();
    // Both sides measure the same frames: Cairo's shorter budget for both.
    gl.set_frame_budget(cairo.frame_budget());
    for (id, limit) in LIMITS {
        let c = run_scene(id, 1, &mut cairo).remove(0);
        let g = run_scene(id, 1, &mut gl).remove(0);
        c.print();
        g.print();
        let ratio = g.p95_ns as f64 / c.p95_ns.max(1) as f64;
        println!(
            "compare scene={id:?} gl_p95={:.3}ms cairo_p95={:.3}ms ratio={ratio:.2} limit={limit}",
            g.p95_ns as f64 / 1e6,
            c.p95_ns as f64 / 1e6
        );
        assert!(
            ratio <= limit,
            "{id:?}: GL p95 is {ratio:.2} × Cairo p95, limit {limit}"
        );
    }
}
