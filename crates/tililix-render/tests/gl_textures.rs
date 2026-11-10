//! GL textures and buffers: atlas uploads (dirty rects, full uploads, contents), malformed atlas
//! views, scene and presentation targets, Kitty images, instance buffers and fences, under
//! GLES 3.0 and GL 3.3 core on llvmpipe.

use tililix_render::gl::buffers::InstanceBuffer;
use tililix_render::gl::instances::{BgInstance, GlyphInstance};
use tililix_render::gl::paint::{FrameUniforms, Painter};
use tililix_render::gl::targets::{PresentTexture, SceneTarget};
use tililix_render::gl::textures::ImageTexture;
use tililix_render::gl::GlApi;
use tililix_render::testing::{apis_under_test, Driver, EglHarness};
use tililix_render::types::SrgbAlpha;
use tililix_render::types::{AtlasFormat, AtlasRect, AtlasView, GridId};
use tililix_vt::snapshot::ImagePixels;

fn harness(api: GlApi) -> EglHarness {
    EglHarness::new(api, Driver::Software).expect("surfaceless EGL context")
}

#[test]
fn instance_buffers_count_what_they_upload() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let mut glyphs = InstanceBuffer::<GlyphInstance>::new(gl).expect("glyph buffer");
        assert!(glyphs.is_empty(), "{api:?}: a new buffer is empty");
        assert_eq!(
            glyphs
                .upload(gl, &[GlyphInstance::default(); 10])
                .expect("upload"),
            280,
            "{api:?}"
        );
        assert_eq!(
            (glyphs.len(), glyphs.bytes(), glyphs.is_empty()),
            (10, 280, false),
            "{api:?}"
        );
        assert_eq!(glyphs.upload(gl, &[]).expect("empty upload"), 0, "{api:?}");
        assert_eq!(
            (glyphs.len(), glyphs.bytes(), glyphs.is_empty()),
            (0, 0, true),
            "{api:?}"
        );
        let mut bgs = InstanceBuffer::<BgInstance>::new(gl).expect("bg buffer");
        assert_eq!(
            bgs.upload(gl, &[BgInstance::default(); 3]).expect("upload"),
            36,
            "{api:?}"
        );
        glyphs.delete(gl);
        bgs.delete(gl);
        gl.check_error().expect("no GL error");
    }
}

#[test]
fn targets_report_ids_sizes_and_bytes() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let pool: Vec<PresentTexture> = (0..3u8)
            .map(|slot| PresentTexture::new(gl, (40, 30), slot).expect("presentation texture"))
            .collect();
        for (slot, texture) in pool.iter().enumerate() {
            assert_eq!(texture.id().slot as usize, slot, "{api:?}");
            assert_eq!(texture.size_px(), (40, 30), "{api:?}");
            assert_eq!(texture.bytes(), 40 * 30 * 4, "{api:?}");
        }
        let names: std::collections::HashSet<u32> = pool.iter().map(|t| t.id().gl_name).collect();
        assert_eq!(
            names.len(),
            3,
            "{api:?}: every pool texture is its own GL texture"
        );
        let scene = SceneTarget::new(gl, (40, 30)).expect("scene target");
        assert_eq!(
            (scene.size_px(), scene.bytes()),
            ((40, 30), 4800),
            "{api:?}"
        );
        assert!(
            SceneTarget::new(gl, (0, 30)).is_err(),
            "{api:?}: zero width"
        );
        let too_big = gl.caps().max_texture_size + 1;
        assert!(
            PresentTexture::new(gl, (too_big, 1), 0).is_err(),
            "{api:?}: above GL_MAX_TEXTURE_SIZE"
        );
        scene.delete(gl);
        for texture in pool {
            texture.delete(gl);
        }
        gl.check_error().expect("no GL error");
    }
}

fn view<'a>(
    format: AtlasFormat,
    side: u32,
    pixels: &'a [u8],
    dirty: &'a [AtlasRect],
    epoch: u32,
    modified: u64,
) -> AtlasView<'a> {
    AtlasView {
        format,
        side,
        pixels,
        dirty,
        epoch,
        modified,
    }
}

fn image_pixels(width: u32, height: u32, rgba: Vec<u8>) -> ImagePixels {
    ImagePixels {
        id: 7,
        fingerprint: 1,
        width,
        height,
        rgba: rgba.into_boxed_slice(),
    }
}

#[test]
fn the_first_sync_uploads_the_whole_atlas() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let r8 = vec![0u8; 64 * 64];
        let uploaded = gl.sync_atlas(GridId(1), &view(AtlasFormat::R8, 64, &r8, &[], 0, 1));
        assert_eq!(uploaded.expect("r8 sync"), 4096, "{api:?}");
        let rgba = vec![0u8; 32 * 32 * 4];
        let uploaded = gl.sync_atlas(GridId(1), &view(AtlasFormat::Rgba8, 32, &rgba, &[], 0, 1));
        assert_eq!(uploaded.expect("rgba sync"), 4096, "{api:?}");
        gl.drop_atlas(GridId(1));
        gl.check_error().expect("no GL error");
    }
}

#[test]
fn a_dirty_sync_uploads_only_the_listed_rects() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let grid = GridId(2);
        let atlas = vec![0u8; 16 * 16];
        assert_eq!(
            gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &atlas, &[], 0, 1))
                .expect("full"),
            256
        );
        let dirty = [
            AtlasRect {
                x: 2,
                y: 3,
                w: 4,
                h: 5,
            },
            AtlasRect {
                x: 10,
                y: 0,
                w: 2,
                h: 2,
            },
        ];
        let uploaded = gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &atlas, &dirty, 0, 2));
        assert_eq!(uploaded.expect("dirty sync"), 20 + 4, "{api:?}");
        let again = gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &atlas, &dirty, 0, 2));
        assert_eq!(
            again.expect("unchanged"),
            0,
            "{api:?}: same `modified` uploads nothing"
        );
        gl.drop_atlas(grid);
        gl.check_error().expect("no GL error");
    }
}

#[test]
fn an_epoch_side_or_drop_change_uploads_everything() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let grid = GridId(3);
        let small = vec![0u8; 16 * 16];
        let large = vec![0u8; 32 * 32];
        assert_eq!(
            gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &small, &[], 0, 1))
                .expect("first"),
            256
        );
        let reset = gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &small, &[], 1, 2));
        assert_eq!(
            reset.expect("epoch bump"),
            256,
            "{api:?}: a reset re-uploads in full"
        );
        let grown = gl.sync_atlas(grid, &view(AtlasFormat::R8, 32, &large, &[], 1, 3));
        assert_eq!(
            grown.expect("growth"),
            1024,
            "{api:?}: a growth re-uploads in full"
        );
        gl.drop_atlas(grid);
        let after_drop = gl.sync_atlas(grid, &view(AtlasFormat::R8, 32, &large, &[], 1, 3));
        assert_eq!(
            after_drop.expect("after drop"),
            1024,
            "{api:?}: a dropped grid has no texture"
        );
        gl.drop_atlas(grid);
        gl.check_error().expect("no GL error");
    }
}

#[test]
fn malformed_atlas_views_are_refused_before_any_gl_call() {
    let h = harness(GlApi::Gles30);
    let gl = h.gl();
    let grid = GridId(4);
    let short = vec![0u8; 100];
    assert!(
        gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &short, &[], 0, 1))
            .is_err(),
        "short buffer"
    );
    assert!(
        gl.sync_atlas(grid, &view(AtlasFormat::R8, 0, &[], &[], 0, 1))
            .is_err(),
        "zero side"
    );
    let too_big = gl.caps().max_texture_size + 1;
    assert!(
        gl.sync_atlas(grid, &view(AtlasFormat::R8, too_big, &[], &[], 0, 1))
            .is_err(),
        "side above max"
    );
    let pixels = vec![0u8; 256];
    gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &pixels, &[], 0, 1))
        .expect("valid full upload");
    let outside = [AtlasRect {
        x: 12,
        y: 0,
        w: 8,
        h: 1,
    }];
    assert!(
        gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &pixels, &outside, 0, 2))
            .is_err(),
        "rect past the edge"
    );
    let below = [AtlasRect {
        x: 0,
        y: 15,
        w: 1,
        h: 2,
    }];
    assert!(
        gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &pixels, &below, 0, 3))
            .is_err(),
        "rect past the bottom"
    );
    gl.drop_atlas(grid);
    gl.check_error()
        .expect("validation runs before any GL call");
}

#[test]
fn kitty_images_update_in_place_and_refuse_another_size() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let mut image =
            ImageTexture::upload(gl, &image_pixels(2, 1, vec![255; 8])).expect("upload");
        image
            .update(gl, &image_pixels(2, 1, vec![0; 8]))
            .expect("same size");
        assert!(
            image.update(gl, &image_pixels(1, 2, vec![0; 8])).is_err(),
            "{api:?}: other size"
        );
        assert!(
            image.update(gl, &image_pixels(2, 1, vec![0; 7])).is_err(),
            "{api:?}: short"
        );
        assert_eq!(image.bytes(), 8);
        gl.check_error().expect("no GL error");
        image.delete(gl);
    }
}

#[test]
fn kitty_images_upload_once_and_check_their_pixels() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let image = ImageTexture::upload(gl, &image_pixels(3, 2, vec![255; 24])).expect("upload");
        assert_eq!(image.bytes(), 24, "{api:?}");
        assert!(
            ImageTexture::upload(gl, &image_pixels(3, 2, vec![255; 23])).is_err(),
            "{api:?}: short"
        );
        assert!(
            ImageTexture::upload(gl, &image_pixels(0, 0, Vec::new())).is_err(),
            "{api:?}: empty"
        );
        image.delete(gl);
        gl.check_error().expect("no GL error");
    }
}

#[test]
fn a_finished_frame_hands_out_a_live_fence() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let scene = SceneTarget::new(gl, (8, 8)).expect("scene target");
        let out = PresentTexture::new(gl, (8, 8), 0).expect("presentation texture");
        let uniforms = FrameUniforms {
            viewport_px: (8, 8),
            grid_origin_px: (0, 0),
            cell_px: (8, 16),
            grid: GridId(1),
        };
        let painter = Painter::begin(
            gl,
            &scene,
            &uniforms,
            SrgbAlpha {
                rgb: [0, 0, 0],
                alpha: 1.0,
            },
        )
        .expect("begin");
        let (fence, _) = painter.finish(&out).expect("finish");
        assert_ne!(
            fence.raw(),
            0,
            "{api:?}: glFenceSync returned a sync object"
        );
        gl.delete_fence(fence);
        scene.delete(gl);
        out.delete(gl);
        gl.check_error().expect("deleting the fence is clean");
    }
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

/// Draws the whole R8 atlas of `grid` 1:1 in white over opaque black and reads it back.
fn draw_atlas_r8(h: &EglHarness, grid: GridId, side: u16) -> Vec<u8> {
    let gl = h.gl();
    let size = (u32::from(side), u32::from(side));
    let scene = SceneTarget::new(gl, size).expect("scene target");
    let out = PresentTexture::new(gl, size, 0).expect("presentation texture");
    let mut glyphs = InstanceBuffer::<GlyphInstance>::new(gl).expect("buffer");
    let quad = GlyphInstance {
        x: 0,
        y: 0,
        w: side,
        h: side,
        atlas_x: 0,
        atlas_y: 0,
        color: [255, 255, 255, 255],
        bg: [0, 0, 0, 255],
        flags: 0,
        _pad: [0; 3],
        cell: [0; 2],
    };
    glyphs.upload(gl, &[quad]).expect("upload");
    let uniforms = FrameUniforms {
        viewport_px: size,
        grid_origin_px: (0, 0),
        cell_px: (8, 16),
        grid,
    };
    let mut painter = Painter::begin(
        gl,
        &scene,
        &uniforms,
        SrgbAlpha {
            rgb: [0, 0, 0],
            alpha: 1.0,
        },
    )
    .expect("begin");
    painter.glyphs(&glyphs, 0..1);
    let (fence, _) = painter.finish(&out).expect("finish");
    let pixels = h.read_rgba(out.id(), size).expect("readback");
    gl.delete_fence(fence);
    glyphs.delete(gl);
    scene.delete(gl);
    out.delete(gl);
    pixels
}

#[test]
fn only_dirty_rect_contents_reach_the_texture() {
    for api in apis_under_test() {
        let h = harness(api);
        let gl = h.gl();
        let grid = GridId(8);
        let mut atlas = vec![0u8; 16 * 16];
        gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &atlas, &[], 0, 1))
            .expect("full");
        for y in 3..8 {
            for x in 2..6 {
                atlas[y * 16 + x] = 200;
            }
        }
        atlas[12 * 16 + 12] = 255; // written on the CPU, never listed as dirty
        let dirty = [AtlasRect {
            x: 2,
            y: 3,
            w: 4,
            h: 5,
        }];
        gl.sync_atlas(grid, &view(AtlasFormat::R8, 16, &atlas, &dirty, 0, 2))
            .expect("dirty");
        let pixels = draw_atlas_r8(&h, grid, 16);
        assert_near(
            px(&pixels, 16, 3, 4),
            [200, 200, 200, 255],
            2,
            &format!("{api:?} inside the rect"),
        );
        assert_near(
            px(&pixels, 16, 5, 7),
            [200, 200, 200, 255],
            2,
            &format!("{api:?} rect corner"),
        );
        assert_eq!(
            px(&pixels, 16, 12, 12),
            [0, 0, 0, 255],
            "{api:?}: an unlisted texel stays old"
        );
        assert_eq!(
            px(&pixels, 16, 6, 7),
            [0, 0, 0, 255],
            "{api:?}: right of the rect"
        );
        gl.drop_atlas(grid);
    }
}
