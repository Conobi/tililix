//! Images embedded in a Tililix shader: exact values at texel centres, `REPEAT` past u = 1,
//! rgba8 and indexed texels decoded from sRGB to linear light (alpha kept as stored),
//! one upload shared by every pane holding the shader, freed with its last reference, and a
//! fresh upload after a lost context.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;
#[path = "gl_runner/shaded.rs"]
mod shaded;

use fixture::{px, refresh, Fixture};
use golden_common::Image;
use shaded::{at, corpus, decode, release_chain, request_chain, settle, steps, ChainStatus};
use tililix_render::compat::testing::Term;
use tililix_render::compat::Snapshot;
use tililix_render::gl::GlApi;
use tililix_render::shader::library::ShaderLibrary;
use tililix_render::testing::apis_under_test;
use tililix_render::types::FrameParams;

/// Texel (x, y) of `image_probe.glsl`'s image: 16 (4y + x) + 8.
fn texel(x: u32, y: u32) -> f64 {
    f64::from(16 * (4 * y + x) + 8)
}

/// 3 × 20 empty cells, cursor hidden: nothing drawn over the background.
fn blank_scene(api: GlApi) -> (Fixture, Term, Snapshot) {
    let fx = Fixture::new(api, "Fira Code", 12.0);
    let mut term = fx.terminal(3, 20);
    let mut snap = Snapshot::new();
    refresh(&mut term, &mut snap, b"\x1b[?25l");
    (fx, term, snap)
}

/// Each centre of rows 0–2, columns 0–7 holds texel (column mod 4, row), to within the sRGB
/// round trip.
fn assert_probe(fx: &Fixture, p: &FrameParams, img: &Image, what: &str) {
    for row in 0..3 {
        for col in 0..8 {
            let got = decode(px(img, fx.center(p, row, col))[0]) * 255.0;
            let want = texel(col % 4, row);
            assert!(
                (got - want).abs() < 1.5,
                "{what}: cell ({row}, {col}) reads {got:.2}, the texel is {want}"
            );
        }
    }
}

#[test]
fn an_embedded_image_reads_exact_texels_and_repeats() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = blank_scene(api);
        let mut lib = ShaderLibrary::new(fx.gl().caps());
        let chain = request_chain(&mut lib, fx.gl(), &[corpus("image_probe.glsl")]);
        assert_eq!(
            settle(&mut lib, fx.gl(), &chain),
            ChainStatus::Ready,
            "{api:?}"
        );
        let mut p = fx.params(&snap);
        p.shader = at(&chain, 1, 0);
        let (_, img) = fx.draw_shaded(&snap, &p, &steps(&lib, &chain).expect("ready"));
        assert_probe(&fx, &p, &img, &format!("{api:?}"));
    }
}

#[test]
fn panes_share_one_upload_and_a_lost_context_uploads_again() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = blank_scene(api);
        let mut lib = ShaderLibrary::new(fx.gl().caps());
        let first = request_chain(&mut lib, fx.gl(), &[corpus("image_probe.glsl")]);
        let second = request_chain(&mut lib, fx.gl(), &[corpus("image_probe.glsl")]);
        assert_eq!(
            settle(&mut lib, fx.gl(), &first),
            ChainStatus::Ready,
            "{api:?}"
        );
        assert_eq!(first.shaders, second.shaders, "{api:?}: one entry");
        assert_eq!(lib.live_images(), 1, "{api:?}");

        fx.context_lost();
        lib.context_lost();
        assert_eq!(lib.live_images(), 0, "{api:?}: forgotten with the context");
        assert_eq!(
            settle(&mut lib, fx.gl(), &second),
            ChainStatus::Ready,
            "{api:?}"
        );
        assert_eq!(lib.live_images(), 1, "{api:?}: uploaded again");
        let mut p = fx.params(&snap);
        p.shader = at(&second, 1, 0);
        let (_, img) = fx.draw_shaded(&snap, &p, &steps(&lib, &second).expect("ready"));
        assert_probe(&fx, &p, &img, &format!("{api:?} after the loss"));

        release_chain(&mut lib, fx.gl(), &first);
        assert_eq!(lib.live_images(), 1, "{api:?}: still held");
        release_chain(&mut lib, fx.gl(), &second);
        assert_eq!(
            lib.live_images(),
            0,
            "{api:?}: freed with the last reference"
        );
        fx.gl().check_error().expect("no GL error");
    }
}

#[test]
fn rgba8_texels_sample_as_linear_light_and_show_unchanged() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = blank_scene(api);
        let mut lib = ShaderLibrary::new(fx.gl().caps());
        let chain = request_chain(&mut lib, fx.gl(), &[corpus("image_rgba_probe.glsl")]);
        assert_eq!(
            settle(&mut lib, fx.gl(), &chain),
            ChainStatus::Ready,
            "{api:?}"
        );
        let mut p = fx.params(&snap);
        p.shader = at(&chain, 1, 0);
        let (_, img) = fx.draw_shaded(&snap, &p, &steps(&lib, &chain).expect("ready"));
        let rgb = |col| {
            let [r, g, b, _] = px(&img, fx.center(&p, 0, col));
            [r, g, b]
        };
        // The background returns what it sampled; the sRGB target encodes it back, so a
        // texel decoded to linear on sampling shows with its stored bytes.
        for (col, stored) in [(0, [0x00, 0x80, 0xff]), (1, [0xbc, 0x40, 0x20])] {
            let shown = rgb(col);
            assert!(
                shown.iter().zip(stored).all(|(a, b)| a.abs_diff(b) <= 1),
                "{api:?}: texel {col} shows {shown:02x?}, stored {stored:02x?}"
            );
        }
        let [alpha_second, alpha_first, _] = rgb(2).map(|byte| decode(byte) * 255.0);
        assert!(
            (alpha_second - 128.0).abs() < 1.5 && (alpha_first - 255.0).abs() < 1.5,
            "{api:?}: alpha samples as stored, read {alpha_second:.2} and {alpha_first:.2}"
        );
    }
}

#[test]
fn indexed_texels_show_their_palette_colours() {
    const PALETTE: [[u8; 3]; 5] = [
        [0x00, 0x80, 0xff],
        [0xbc, 0x40, 0x20],
        [0x33, 0xcc, 0x66],
        [0xf0, 0xe0, 0x10],
        [0x10, 0x18, 0x20],
    ];
    const INDICES: [usize; 16] = [0, 1, 2, 3, 4, 4, 3, 2, 1, 0, 2, 4, 1, 3, 0, 4];
    for api in apis_under_test() {
        let (mut fx, _term, snap) = blank_scene(api);
        let mut lib = ShaderLibrary::new(fx.gl().caps());
        let chain = request_chain(&mut lib, fx.gl(), &[corpus("image_indexed_probe.glsl")]);
        assert_eq!(
            settle(&mut lib, fx.gl(), &chain),
            ChainStatus::Ready,
            "{api:?}"
        );
        let mut p = fx.params(&snap);
        p.shader = at(&chain, 1, 0);
        let (_, img) = fx.draw_shaded(&snap, &p, &steps(&lib, &chain).expect("ready"));
        // As with rgba8: sampled as linear light, encoded back by the sRGB target.
        for (col, index) in (0..).zip(INDICES) {
            let [r, g, b, _] = px(&img, fx.center(&p, 0, col));
            let want = PALETTE[index];
            assert!(
                [r, g, b].iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1),
                "{api:?}: texel {col} shows {:02x?}, palette entry {index} is {want:02x?}",
                [r, g, b]
            );
        }
    }
}
