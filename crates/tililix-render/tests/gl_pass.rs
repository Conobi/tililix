//! Frame passes: clears through the final pass (opaque and translucent), y-flip, draw-call
//! counts, luminance correction, colour glyph and image blending, GPU time and the final-pass
//! golden, under GLES 3.0 and GL 3.3 core on llvmpipe.

mod golden_common;

use golden_common::{assert_golden, Image, GL};

use tililix_render::gl::buffers::InstanceBuffer;
use tililix_render::gl::instances::{glyph_flags, BgInstance, GlyphInstance, ImageInstance};
use tililix_render::gl::paint::{FrameUniforms, PaintStats, Painter};
use tililix_render::gl::targets::{PresentTexture, SceneTarget};
use tililix_render::gl::textures::ImageTexture;
use tililix_render::gl::GlApi;
use tililix_render::testing::{apis_under_test, Driver, EglHarness};
use tililix_render::types::{AtlasFormat, AtlasView};
use tililix_render::types::{GridId, SrgbAlpha};
use tililix_vt::snapshot::ImagePixels;

const BLACK: SrgbAlpha = SrgbAlpha {
    rgb: [0, 0, 0],
    alpha: 1.0,
};

fn harness(api: GlApi) -> EglHarness {
    EglHarness::new(api, Driver::Software).expect("surfaceless EGL context")
}

/// Paints one frame of `size` (grid origin `origin`, cells 8×16) and reads it back top-down.
fn paint(
    h: &EglHarness,
    size: (u32, u32),
    origin: (i32, i32),
    clear: SrgbAlpha,
    grid: GridId,
    draw: impl FnOnce(&mut Painter<'_>),
) -> (Vec<u8>, PaintStats) {
    let gl = h.gl();
    let scene = SceneTarget::new(gl, size).expect("scene target");
    let out = PresentTexture::new(gl, size, 0).expect("presentation texture");
    let uniforms = FrameUniforms {
        viewport_px: size,
        grid_origin_px: origin,
        cell_px: (8, 16),
        grid,
    };
    let mut painter = Painter::begin(gl, &scene, &uniforms, clear).expect("begin");
    draw(&mut painter);
    let (fence, stats) = painter.finish(&out).expect("finish");
    let pixels = h.read_rgba(out.id(), size).expect("readback");
    gl.delete_fence(fence);
    gl.check_error().expect("no GL error");
    scene.delete(gl);
    out.delete(gl);
    (pixels, stats)
}

fn px(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

fn assert_near(actual: [u8; 4], expected: [u8; 4], tolerance: u8, what: &str) {
    let close = actual
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= tolerance);
    assert!(
        close,
        "{what}: {actual:?}, expected {expected:?} ±{tolerance}"
    );
}

fn solid(x: i16, y: i16, w: u16, h: u16, color: [u8; 4]) -> GlyphInstance {
    GlyphInstance {
        x,
        y,
        w,
        h,
        atlas_x: 0,
        atlas_y: 0,
        color,
        bg: [0; 4],
        flags: glyph_flags::SOLID,
        _pad: [0; 3],
        cell: [0; 2],
    }
}

fn image_pixels(width: u32, height: u32, rgba: Vec<u8>) -> ImagePixels {
    ImagePixels {
        id: 1,
        fingerprint: 1,
        width,
        height,
        rgba: rgba.into_boxed_slice(),
    }
}

#[test]
fn an_opaque_clear_round_trips_through_the_final_pass() {
    for api in apis_under_test() {
        let h = harness(api);
        let clear = SrgbAlpha {
            rgb: [200, 100, 50],
            alpha: 1.0,
        };
        let (pixels, stats) = paint(&h, (8, 8), (0, 0), clear, GridId(1), |_| {});
        for y in 0..8 {
            for x in 0..8 {
                assert_near(
                    px(&pixels, 8, x, y),
                    [200, 100, 50, 255],
                    1,
                    &format!("{api:?} ({x},{y})"),
                );
            }
        }
        assert_eq!(
            stats.draw_calls, 1,
            "{api:?}: a clear is no draw; the final pass is one"
        );
    }
}

#[test]
fn a_translucent_clear_comes_out_premultiplied() {
    for api in apis_under_test() {
        let h = harness(api);
        let clear = SrgbAlpha {
            rgb: [200, 100, 50],
            alpha: 0.92,
        };
        let (pixels, _) = paint(&h, (8, 8), (0, 0), clear, GridId(1), |_| {});
        assert_near(
            px(&pixels, 8, 3, 3),
            [184, 92, 46, 235],
            2,
            &format!("{api:?}"),
        );
    }
}

#[test]
fn the_final_pass_flips_the_scene_top_down() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let mut glyphs = InstanceBuffer::<GlyphInstance>::new(gl).expect("buffer");
        glyphs
            .upload(gl, &[solid(0, 0, 8, 2, [255, 0, 0, 255])])
            .expect("upload");
        let (pixels, _) = paint(&h, (8, 8), (0, 0), BLACK, GridId(1), |p| {
            p.glyphs(&glyphs, 0..1)
        });
        assert_near(
            px(&pixels, 8, 3, 0),
            [255, 0, 0, 255],
            1,
            &format!("{api:?} first row"),
        );
        assert_near(
            px(&pixels, 8, 3, 1),
            [255, 0, 0, 255],
            1,
            &format!("{api:?} second row"),
        );
        assert_near(
            px(&pixels, 8, 3, 7),
            [0, 0, 0, 255],
            1,
            &format!("{api:?} last row"),
        );
        glyphs.delete(gl);
    }
}

#[test]
fn backgrounds_sit_on_their_cells_below_the_grid_origin() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let mut bgs = InstanceBuffer::<BgInstance>::new(gl).expect("buffer");
        let run = BgInstance {
            col: 1,
            row: 0,
            span: 2,
            _pad: 0,
            color: [0, 0, 255, 255],
        };
        bgs.upload(gl, &[run]).expect("upload");
        let (pixels, _) = paint(&h, (32, 24), (0, 4), BLACK, GridId(1), |p| {
            p.backgrounds(&bgs)
        });
        assert_near(
            px(&pixels, 32, 8, 4),
            [0, 0, 255, 255],
            1,
            &format!("{api:?} run start"),
        );
        assert_near(
            px(&pixels, 32, 23, 19),
            [0, 0, 255, 255],
            1,
            &format!("{api:?} run end"),
        );
        assert_near(
            px(&pixels, 32, 8, 3),
            [0, 0, 0, 255],
            1,
            &format!("{api:?} inset strip"),
        );
        assert_near(
            px(&pixels, 32, 24, 4),
            [0, 0, 0, 255],
            1,
            &format!("{api:?} after the span"),
        );
        assert_near(
            px(&pixels, 32, 7, 4),
            [0, 0, 0, 255],
            1,
            &format!("{api:?} before the run"),
        );
        bgs.delete(gl);
    }
}

#[test]
fn every_painter_method_is_at_most_one_draw_call() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let mut bgs = InstanceBuffer::<BgInstance>::new(gl).expect("bg buffer");
        bgs.upload(
            gl,
            &[BgInstance {
                col: 0,
                row: 0,
                span: 1,
                _pad: 0,
                color: [255, 0, 0, 255],
            }],
        )
        .expect("bg upload");
        let empty = InstanceBuffer::<BgInstance>::new(gl).expect("empty buffer");
        let mut glyphs = InstanceBuffer::<GlyphInstance>::new(gl).expect("glyph buffer");
        glyphs
            .upload(
                gl,
                &[
                    solid(0, 0, 2, 2, [0, 255, 0, 255]),
                    solid(4, 4, 2, 2, [0, 0, 255, 255]),
                ],
            )
            .expect("glyph upload");
        let image =
            ImageTexture::upload(gl, &image_pixels(1, 1, vec![255, 255, 255, 255])).expect("image");
        let placement = ImageInstance {
            dest: [8.0, 8.0, 4.0, 4.0],
            src: [0.0, 0.0, 1.0, 1.0],
        };
        let (_, stats) = paint(&h, (16, 16), (0, 0), BLACK, GridId(1), |p| {
            p.backgrounds(&bgs);
            p.backgrounds(&empty);
            p.glyphs(&glyphs, 0..2);
            p.glyphs(&glyphs, 1..1);
            p.glyphs(&glyphs, 5..99);
            p.image(&image, &placement);
        });
        assert_eq!(
            stats.draw_calls, 4,
            "{api:?}: backgrounds + glyphs + image + final pass"
        );
        bgs.delete(gl);
        empty.delete(gl);
        glyphs.delete(gl);
        image.delete(gl);
    }
}

#[test]
fn a_viewport_that_is_not_the_scene_size_is_refused() {
    let h = harness(GlApi::Gles30);
    let gl = h.gl();
    let scene = SceneTarget::new(gl, (8, 8)).expect("scene target");
    let uniforms = FrameUniforms {
        viewport_px: (9, 8),
        grid_origin_px: (0, 0),
        cell_px: (8, 16),
        grid: GridId(1),
    };
    assert!(Painter::begin(gl, &scene, &uniforms, BLACK).is_err());
    scene.delete(gl);
    gl.check_error().expect("no GL error");
}

/// An atlas glyph of `size` at (`x`, `y`) with `bg` the straight sRGB + alpha under it.
fn glyph(
    x: i16,
    y: i16,
    size: (u16, u16),
    atlas: (u16, u16),
    color: [u8; 4],
    bg: [u8; 4],
    flags: u8,
) -> GlyphInstance {
    GlyphInstance {
        x,
        y,
        w: size.0,
        h: size.1,
        atlas_x: atlas.0,
        atlas_y: atlas.1,
        color,
        bg,
        flags,
        _pad: [0; 3],
        cell: [0; 2],
    }
}

#[test]
fn luminance_correction_matches_gamma_blending_both_ways() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let grid = GridId(5);
        let half = vec![128u8; 16 * 16];
        let atlas = AtlasView {
            format: AtlasFormat::R8,
            side: 16,
            pixels: &half,
            dirty: &[],
            epoch: 0,
            modified: 1,
        };
        gl.sync_atlas(grid, &atlas).expect("atlas");
        let mut glyphs = InstanceBuffer::<GlyphInstance>::new(gl).expect("glyph buffer");
        let mut bgs = InstanceBuffer::<BgInstance>::new(gl).expect("bg buffer");
        // Half coverage blended as sRGB values gives mid-gray either way round. The run under
        // the glyph matches the glyph's `bg` while the clear is the opposite colour, so a shader
        // correcting against anything but the per-instance `bg` reads about 188 instead.
        let cases = [
            (
                [255, 255, 255],
                [0, 0, 0],
                [255, 255, 255],
                128u8,
                "light on dark",
            ),
            (
                [0, 0, 0],
                [255, 255, 255],
                [0, 0, 0],
                127u8,
                "dark on light",
            ),
        ];
        for (fg, bg, clear, expected, what) in cases {
            let under = [bg[0], bg[1], bg[2], 255];
            let run = BgInstance {
                col: 0,
                row: 0,
                span: 1,
                _pad: 0,
                color: under,
            };
            bgs.upload(gl, &[run]).expect("bg upload");
            let ink = glyph(0, 0, (8, 8), (0, 0), [fg[0], fg[1], fg[2], 255], under, 0);
            glyphs.upload(gl, &[ink]).expect("glyph upload");
            let clear = SrgbAlpha {
                rgb: clear,
                alpha: 1.0,
            };
            let (pixels, _) = paint(&h, (8, 8), (0, 0), clear, grid, |p| {
                p.backgrounds(&bgs);
                p.glyphs(&glyphs, 0..1);
            });
            let shown = &format!("{api:?} {what}");
            assert_near(
                px(&pixels, 8, 4, 4),
                [expected, expected, expected, 255],
                2,
                shown,
            );
        }
        glyphs.delete(gl);
        bgs.delete(gl);
        gl.drop_atlas(grid);
    }
}

#[test]
fn colour_glyphs_and_images_blend_as_linear_premultiplied() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let grid = GridId(6);
        let rgba = [128u8, 0, 0, 128].repeat(16 * 16); // premultiplied: pure red at alpha 0.5
        let atlas = AtlasView {
            format: AtlasFormat::Rgba8,
            side: 16,
            pixels: &rgba,
            dirty: &[],
            epoch: 0,
            modified: 1,
        };
        gl.sync_atlas(grid, &atlas).expect("atlas");
        let mut glyphs = InstanceBuffer::<GlyphInstance>::new(gl).expect("buffer");
        glyphs
            .upload(
                gl,
                &[glyph(
                    0,
                    0,
                    (8, 8),
                    (0, 0),
                    [255, 255, 255, 255],
                    [0, 0, 0, 255],
                    glyph_flags::COLOR_ATLAS,
                )],
            )
            .expect("upload");
        let image =
            ImageTexture::upload(gl, &image_pixels(1, 1, vec![255, 0, 0, 128])).expect("image");
        let placement = ImageInstance {
            dest: [8.0, 0.0, 8.0, 8.0],
            src: [0.0, 0.0, 1.0, 1.0],
        };
        let (pixels, _) = paint(&h, (16, 8), (0, 0), BLACK, grid, |p| {
            p.glyphs(&glyphs, 0..1);
            p.image(&image, &placement);
        });
        // Half-covered red over black is 0.5 linear: 188 once encoded (128 if blended in sRGB).
        assert_near(
            px(&pixels, 16, 4, 4),
            [188, 0, 0, 255],
            2,
            &format!("{api:?} colour glyph"),
        );
        assert_near(
            px(&pixels, 16, 12, 4),
            [188, 0, 0, 255],
            2,
            &format!("{api:?} Kitty image"),
        );
        glyphs.delete(gl);
        image.delete(gl);
        gl.drop_atlas(grid);
    }
}

#[test]
fn gpu_time_arrives_one_frame_late() {
    for api in apis_under_test() {
        let h = harness(api);
        if !h.gl().caps().timer_query {
            println!("{api:?}: no timer query, GPU time not measured");
            continue;
        }
        let (_, first) = paint(&h, (8, 8), (0, 0), BLACK, GridId(1), |_| {});
        let (_, second) = paint(&h, (8, 8), (0, 0), BLACK, GridId(1), |_| {});
        assert_eq!(
            first.gpu_time_ns, None,
            "{api:?}: nothing to report on the first frame"
        );
        assert!(
            second.gpu_time_ns.is_some(),
            "{api:?}: the first frame's time after its readback"
        );
    }
}

fn bg(col: u16, row: u16, span: u16, rgb: [u8; 3]) -> BgInstance {
    BgInstance {
        col,
        row,
        span,
        _pad: 0,
        color: [rgb[0], rgb[1], rgb[2], 255],
    }
}

/// 16² coverage: a vertical ramp at (0,0) 6×10 and a checker at (8,0) 6×10.
fn golden_r8_atlas() -> Vec<u8> {
    let mut atlas = vec![0u8; 16 * 16];
    for y in 0..10 {
        for x in 0..6 {
            atlas[y * 16 + x] = (y * 25) as u8;
            atlas[y * 16 + 8 + x] = if (x + y) % 2 == 0 { 255 } else { 0 };
        }
    }
    atlas
}

/// 16² premultiplied RGBA: a 4×4 checker of opaque red and half-transparent blue at (0,0).
fn golden_rgba_atlas() -> Vec<u8> {
    let mut atlas = vec![0u8; 16 * 16 * 4];
    for y in 0..4 {
        for x in 0..4 {
            let texel = if (x + y) % 2 == 0 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 128, 128]
            };
            atlas[(y * 16 + x) * 4..(y * 16 + x) * 4 + 4].copy_from_slice(&texel);
        }
    }
    atlas
}

/// Premultiplied `pixel` over an opaque `backdrop`, as GSK composites it.
fn over(pixel: [u8; 4], backdrop: [u8; 3]) -> [u8; 4] {
    let keep = 1.0 - f32::from(pixel[3]) / 255.0;
    let c = |i: usize| (f32::from(pixel[i]) + f32::from(backdrop[i]) * keep).round() as u8;
    [c(0), c(1), c(2), 255]
}

#[test]
fn final_pass_golden() {
    // An update run (TILILIX_UPDATE_GOLDENS=1) writes on the first call (GLES 3.0) and compares
    // the GL 3.3 core image against it.
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let grid = GridId(9);
        let r8 = golden_r8_atlas();
        let r8_view = AtlasView {
            format: AtlasFormat::R8,
            side: 16,
            pixels: &r8,
            dirty: &[],
            epoch: 0,
            modified: 1,
        };
        gl.sync_atlas(grid, &r8_view).expect("r8 atlas");
        let rgba = golden_rgba_atlas();
        let rgba_view = AtlasView {
            format: AtlasFormat::Rgba8,
            side: 16,
            pixels: &rgba,
            dirty: &[],
            epoch: 0,
            modified: 1,
        };
        gl.sync_atlas(grid, &rgba_view).expect("rgba atlas");
        let mut bgs = InstanceBuffer::<BgInstance>::new(gl).expect("bg buffer");
        bgs.upload(
            gl,
            &[bg(1, 0, 3, [200, 60, 60]), bg(4, 1, 2, [60, 180, 90])],
        )
        .expect("bg upload");
        let mut glyphs = InstanceBuffer::<GlyphInstance>::new(gl).expect("glyph buffer");
        glyphs
            .upload(
                gl,
                &[
                    solid(0, -8, 4, 4, [255, 0, 0, 255]), // y-flip marker in the inset strip
                    // light ramp on the red run, dark checker on the green run, colour glyph on the clear
                    glyph(
                        9,
                        2,
                        (6, 10),
                        (0, 0),
                        [255, 255, 255, 255],
                        [200, 60, 60, 255],
                        0,
                    ),
                    glyph(
                        33,
                        18,
                        (6, 10),
                        (8, 0),
                        [20, 20, 20, 255],
                        [60, 180, 90, 255],
                        0,
                    ),
                    glyph(
                        50,
                        2,
                        (4, 4),
                        (0, 0),
                        [255, 255, 255, 255],
                        [40, 42, 54, 235],
                        glyph_flags::COLOR_ATLAS,
                    ),
                    solid(16, 16, 32, 16, [100, 150, 250, 102]), // selection at alpha 0.4
                ],
            )
            .expect("glyph upload");
        let image_rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128,
        ];
        let image = ImageTexture::upload(gl, &image_pixels(2, 2, image_rgba)).expect("image");
        let placement = ImageInstance {
            dest: [40.0, 20.0, 8.0, 8.0],
            src: [0.0, 0.0, 2.0, 2.0],
        };
        let clear = SrgbAlpha {
            rgb: [40, 42, 54],
            alpha: 0.92,
        };
        let (pixels, stats) = paint(&h, (64, 48), (0, 8), clear, grid, |p| {
            p.backgrounds(&bgs);
            p.glyphs(&glyphs, 0..4);
            p.image(&image, &placement);
            p.glyphs(&glyphs, 4..5);
        });
        assert_eq!(stats.draw_calls, 5, "{api:?}");
        assert_near(
            px(&pixels, 64, 1, 1),
            [255, 0, 0, 255],
            1,
            &format!("{api:?} y-flip marker top-left"),
        );
        let corner = px(&pixels, 64, 63, 47);
        assert_near(
            corner,
            [37, 39, 50, 235],
            2,
            &format!("{api:?} premultiplied translucent clear"),
        );
        assert_near(
            over(corner, [255, 255, 255]),
            [57, 59, 70, 255],
            2,
            &format!("{api:?} over white"),
        );
        assert_golden(
            "gl",
            "final_pass",
            &Image {
                width: 64,
                height: 48,
                channels: 4,
                pixels,
            },
            GL,
        );
        bgs.delete(gl);
        glyphs.delete(gl);
        image.delete(gl);
        gl.drop_atlas(grid);
    }
}

#[test]
fn an_unfinished_frame_leaves_the_next_one_clean() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let scene = SceneTarget::new(gl, (8, 8)).expect("scene target");
        let wrong = PresentTexture::new(gl, (4, 4), 1).expect("presentation texture");
        let uniforms = FrameUniforms {
            viewport_px: (8, 8),
            grid_origin_px: (0, 0),
            cell_px: (8, 16),
            grid: GridId(1),
        };
        {
            let _abandoned = Painter::begin(gl, &scene, &uniforms, BLACK).expect("begin");
        }
        let refused = Painter::begin(gl, &scene, &uniforms, BLACK).expect("begin after a drop");
        assert!(refused.finish(&wrong).is_err(), "{api:?}: size mismatch");
        gl.check_error()
            .expect("abandoned frames leave no GL error");
        let clear = SrgbAlpha {
            rgb: [200, 100, 50],
            alpha: 1.0,
        };
        let (pixels, _) = paint(&h, (8, 8), (0, 0), clear, GridId(1), |_| {});
        assert_near(
            px(&pixels, 8, 3, 3),
            [200, 100, 50, 255],
            1,
            &format!("{api:?}"),
        );
        scene.delete(gl);
        wrong.delete(gl);
    }
}

#[test]
fn atlas_reads_past_the_edge_clamp_to_the_last_texel() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let grid = GridId(10);
        let mut coverage = vec![0u8; 16 * 16];
        for y in 0..16 {
            coverage[y * 16 + 15] = 255;
        }
        let atlas = AtlasView {
            format: AtlasFormat::R8,
            side: 16,
            pixels: &coverage,
            dirty: &[],
            epoch: 0,
            modified: 1,
        };
        gl.sync_atlas(grid, &atlas).expect("atlas");
        let mut glyphs = InstanceBuffer::<GlyphInstance>::new(gl).expect("buffer");
        let white = [255, 255, 255, 255];
        let past_edge = glyph(0, 0, (4, 4), (14, 0), white, [0, 0, 0, 255], 0);
        glyphs.upload(gl, &[past_edge]).expect("upload");
        let (pixels, _) = paint(&h, (8, 8), (0, 0), BLACK, grid, |p| p.glyphs(&glyphs, 0..1));
        assert_near(
            px(&pixels, 8, 0, 1),
            [0, 0, 0, 255],
            1,
            &format!("{api:?} texel 14"),
        );
        assert_near(
            px(&pixels, 8, 1, 1),
            [255, 255, 255, 255],
            1,
            &format!("{api:?} texel 15"),
        );
        for x in 2..4 {
            let what = format!("{api:?} column {x}, past the edge");
            assert_near(px(&pixels, 8, x, 1), [255, 255, 255, 255], 1, &what);
        }
        glyphs.delete(gl);
        gl.drop_atlas(grid);
    }
}
