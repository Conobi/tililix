//! The two presentation paths. `Direct` draws straight into an SRGB8_ALPHA8 texture holding
//! premultiplied linear colour, for a GSK renderer that samples our texture through GL (the
//! sample decodes it); `FinalPass` encodes the scene into premultiplied sRGB RGBA8, which any
//! renderer may download. Both must look the same once GTK has decoded them.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;

use fixture::{refresh, Fixture, KITTY_LAYERS};
use tililix_render::compat::Snapshot;
use tililix_render::frame::FrameRenderer;
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
use tililix_render::types::{FrameParams, PresentMode, SrgbAlpha};

/// Coloured text on a half-transparent background, Kitty images below the backgrounds, below
/// and above the text, a selection (alpha 0.3) and a block cursor: every blend the final pass
/// and GSK's colour conversion could disagree on.
fn translucent_scene(api: GlApi) -> (Fixture, Snapshot, FrameParams) {
    let fx = Fixture::new(api, "Fira Code", 12.0);
    let mut term = fx.kitty_terminal(5, 10);
    let mut snap = Snapshot::new();
    for layer in KITTY_LAYERS {
        refresh(&mut term, &mut snap, layer);
    }
    refresh(
        &mut term,
        &mut snap,
        b"\x1b[31mred\x1b[0m \x1b[42;30mon green\x1b[0m\r\n\x1b[7mreverse\x1b[0m done",
    );
    snap.set_selection(Some(((0, 2), (1, 4))));
    let mut params = fx.params(&snap);
    params.background = SrgbAlpha {
        rgb: [0x1e, 0x1e, 0x2e],
        alpha: 0.5,
    };
    params.cursor_visible = true;
    (fx, snap, params)
}

/// What GSK makes of a direct texture before compositing in sRGB: sampling decodes each stored
/// byte to premultiplied linear; the colour-state conversion un-premultiplies, encodes and
/// re-premultiplies (the final pass's arithmetic, done by GTK instead).
fn as_gtk_sees_it(direct: &[u8]) -> Vec<u8> {
    let decode = |b: u8| {
        let v = f64::from(b) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let encode = |v: f64| {
        if v <= 0.003_130_8 {
            v * 12.92
        } else {
            v.powf(1.0 / 2.4) * 1.055 - 0.055
        }
    };
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    direct
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| {
            let a = f64::from(px[3]) / 255.0;
            if a <= 0.0 {
                return [0; 4];
            }
            let rgb = [0, 1, 2].map(|i| byte(encode((decode(px[i]) / a).min(1.0)) * a));
            [rgb[0], rgb[1], rgb[2], px[3]]
        })
        .collect()
}

#[test]
fn direct_path_composites_like_the_final_pass() {
    for api in apis_under_test() {
        let (mut fx, snap, params) = translucent_scene(api);
        let final_frame = fx.render(&snap, &params);
        assert_eq!(
            final_frame.mode,
            PresentMode::FinalPass,
            "{api:?}: the default"
        );
        fx.reclaim(final_frame);
        let (_, encoded) = fx.draw(&snap, &params);

        fx.renderer.set_present_mode(PresentMode::Direct);
        let direct_frame = fx.render(&snap, &params);
        assert_eq!(direct_frame.mode, PresentMode::Direct, "{api:?}");
        assert!(direct_frame.stats.image_texture_bytes > 0, "{api:?}");
        fx.reclaim(direct_frame);
        let (_, direct) = fx.draw(&snap, &params);

        let seen = as_gtk_sees_it(&direct.pixels);
        let translucent = encoded
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 0 && px[3] < 255)
            .count();
        assert!(translucent > 0, "{api:?}: the scene has alpha < 1 pixels");
        let distinct: std::collections::HashSet<&[u8; 4]> =
            encoded.pixels.as_chunks::<4>().0.iter().collect();
        assert!(
            distinct.len() > 8,
            "{api:?}: text, selection and cursor drew"
        );
        let worst = seen
            .iter()
            .zip(&encoded.pixels)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        // A bottom-up texture would put the red first row last and fail here too.
        assert!(worst <= 1, "{api:?}: worst channel difference {worst}");
    }
}

#[test]
fn a_direct_frame_holds_no_scene_target() {
    for api in apis_under_test() {
        let (mut fx, snap, params) = translucent_scene(api);
        fx.frame(&snap, &params);
        assert_eq!(
            fx.renderer.memory().textures,
            2,
            "{api:?}: scene + one pool texture"
        );

        fx.renderer.set_present_mode(PresentMode::Direct);
        let stats = fx.frame(&snap, &params);
        assert!(
            stats.texture_allocations >= 1,
            "{api:?}: a texture of the other format is never reused"
        );
        let memory = fx.renderer.memory();
        assert_eq!(memory.textures, 1, "{api:?}: one SRGB8_ALPHA8 pool texture");
        let (w, h) = params.size_px;
        assert_eq!(memory.texture_bytes, u64::from(w) * u64::from(h) * 4);

        fx.renderer.set_present_mode(PresentMode::FinalPass);
        fx.frame(&snap, &params);
        assert_eq!(
            fx.renderer.memory().textures,
            2,
            "{api:?}: back to scene + pool"
        );
    }
}
