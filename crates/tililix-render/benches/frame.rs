//! Local profiling of GL frame building (gates nothing): a full rebuild and an unchanged
//! frame of a 200×50 pane on the machine's GL driver.

#[path = "../tests/font_common/mod.rs"]
mod font_common;

use criterion::{criterion_group, criterion_main, Criterion};
use tililix_render::compat::testing::Term;
use tililix_render::font::system::FontSystem;
use tililix_render::frame::{FrameRenderer, Renderer};
use tililix_render::gl::GlApi;
use tililix_render::testing::{Driver, EglHarness};
use tililix_render::types::{
    CursorStyle, FontRenderOptions, FontSpec, FrameParams, SearchColors, SrgbAlpha,
    UnfocusedEffects,
};

/// 50 rows of a 200-column code line with ligature pairs.
fn screen() -> Vec<u8> {
    let line = "fn main() -> Result<(), Box<dyn Error>> { let x = a != b && c >= d; } // ==> ";
    let row: String = line.chars().cycle().take(200).collect();
    let rows: Vec<&str> = std::iter::repeat_n(row.as_str(), 50).collect();
    rows.join("\r\n").into_bytes()
}

fn frames(c: &mut Criterion) {
    font_common::init();
    let harness = EglHarness::new(GlApi::Gles30, Driver::Default).expect("surfaceless EGL context");
    let gl = harness.gl();
    let mut fonts = FontSystem::new();
    fonts.set_max_texture_size(gl.caps().max_texture_size);
    let spec = FontSpec::new("Fira Code", 11.0, 96.0, 1.0, FontRenderOptions::default());
    let grid = fonts.acquire(&spec).expect("bundled font");
    let m = fonts.metrics(&grid);
    let feature_set = fonts.intern_features(&grid, &[], true);
    let mut term = Term::new(50, 200, (8, 16), [0xcd, 0xd6, 0xf4], [0x1e, 0x1e, 0x2e]);
    term.feed(&screen());
    let snap = term.snapshot();
    let mut params = FrameParams {
        size_px: (200 * m.width, 50 * m.height),
        scale: 1.0,
        top_inset_px: 0,
        focused: true,
        cursor_visible: true,
        cursor_style: CursorStyle::Block,
        selection_color: SrgbAlpha {
            rgb: [0x66, 0x99, 0xff],
            alpha: 0.3,
        },
        hovered_url: Vec::new(),
        unfocused: UnfocusedEffects::default(),
        background: SrgbAlpha {
            rgb: [0x1e, 0x1e, 0x2e],
            alpha: 1.0,
        },
        ligatures: true,
        feature_set,
        preedit: None,
        search_colors: SearchColors::default(),
        shader: None,
    };
    let mut renderer = Renderer::new();
    let draw = |renderer: &mut Renderer, fonts: &mut FontSystem, params: &FrameParams| {
        let frame = renderer
            .render(gl, fonts, &grid, &snap, params)
            .expect("frame");
        renderer.reclaim(gl, frame.texture, frame.fence);
    };
    // A background change is a frame-wide input: every row rebuilds.
    c.bench_function("frame_full_rebuild_200x50", |b| {
        b.iter(|| {
            params.background.rgb[0] ^= 1;
            draw(&mut renderer, &mut fonts, &params);
        })
    });
    c.bench_function("frame_unchanged_200x50", |b| {
        b.iter(|| draw(&mut renderer, &mut fonts, &params))
    });
    renderer.destroy(gl).into_iter().for_each(|t| t.delete(gl));
}

criterion_group!(benches, frames);
criterion_main!(benches);
