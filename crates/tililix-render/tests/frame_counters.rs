//! Per-frame counters of the GL frame: draw-call budget, upload bytes, the presentation pool
//! and texture memory, Kitty textures.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;

use fixture::{highlight, refresh, Fixture, KITTY_LAYERS};
use tililix_render::compat::testing::Term;
use tililix_render::compat::Snapshot;
use tililix_render::frame::FrameRenderer;
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
use tililix_render::types::RenderError;

fn setup(api: GlApi, rows: usize, cols: usize, bytes: &[u8]) -> (Fixture, Term, Snapshot) {
    let fx = Fixture::new(api, "Fira Code", 12.0);
    let mut term = fx.terminal(rows, cols);
    let mut snap = Snapshot::new();
    refresh(&mut term, &mut snap, bytes);
    (fx, term, snap)
}

#[test]
fn zero_size_is_refused() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api, 2, 4, b"x");
        let mut p = fx.params(&snap);
        p.size_px = (0, 10);
        assert!(
            matches!(fx.try_render(&snap, &p), Err(RenderError::ZeroSize)),
            "{api:?}"
        );
    }
}

#[test]
fn pool_holds_at_most_three_textures() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api, 2, 8, b"pool");
        let p = fx.params(&snap);
        let one = u64::from(p.size_px.0) * u64::from(p.size_px.1) * 4;
        let held: Vec<_> = (0..3).map(|_| fx.render(&snap, &p)).collect();
        assert_eq!(
            held[2].stats.texture_bytes_resident,
            4 * one,
            "three pool textures and the scene"
        );
        assert!(
            matches!(fx.try_render(&snap, &p), Err(RenderError::PoolExhausted)),
            "{api:?}"
        );
        let mut held = held.into_iter();
        fx.reclaim(held.next().expect("three frames"));
        let again = fx.render(&snap, &p);
        assert_eq!(
            again.stats.texture_allocations, 0,
            "a released texture is reused"
        );
        fx.reclaim(again);
        held.for_each(|f| fx.reclaim(f));
    }
}

#[test]
fn new_glyphs_upload_only_their_rects() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = setup(api, 2, 10, b"abc");
        let p = fx.params(&snap);
        let first = fx.frame(&snap, &p);
        assert!(
            first.glyphs_rasterized >= 3 && first.upload_atlas_bytes > 0,
            "{first:?}"
        );
        refresh(&mut term, &mut snap, b"xyz");
        let second = fx.frame(&snap, &p);
        assert_eq!(second.glyphs_rasterized, 3, "{api:?}");
        assert!(
            second.upload_atlas_bytes > 0 && second.upload_atlas_bytes < 65_536,
            "{second:?}"
        );
    }
}

/// clear (0) + backgrounds + glyphs + selection + URL + cursor + final pass = 6, whatever the
/// grid size; no cursor quad when it is hidden.
#[test]
fn draw_calls_stay_within_budget_at_any_grid_size() {
    for api in apis_under_test() {
        for (rows, cols) in [(4, 20), (40, 160)] {
            let (mut fx, _term, mut snap) = setup(
                api,
                rows,
                cols,
                b"\x1b[48;2;200;30;40mbg\x1b[0m text http://a.b\x1b[1;3H",
            );
            snap.set_selection(Some(((0, 0), (0, 3))));
            let mut p = fx.params(&snap);
            p.cursor_visible = true;
            p.hovered_url = vec![(0, 8, 18)];
            assert_eq!(fx.frame(&snap, &p).draw_calls, 6, "{api:?} {rows}x{cols}");
            p.cursor_visible = false;
            assert_eq!(
                fx.frame(&snap, &p).draw_calls,
                5,
                "{api:?} {rows}x{cols}, cursor hidden"
            );
        }
    }
}

const KITTY_TEXT: &[u8] = b"\x1b[1;2H\x1b[48;2;40;90;160m \x1b[0m\x1b[1;4HX\x1b[1;7HY";

fn kitty_setup(api: GlApi, images: bool) -> (Fixture, Term, Snapshot) {
    let fx = Fixture::new(api, "Fira Code", 12.0);
    let mut term = fx.kitty_terminal(1, 8);
    let mut snap = Snapshot::new();
    let mut bytes = KITTY_TEXT.to_vec();
    if images {
        KITTY_LAYERS.iter().for_each(|l| bytes.extend_from_slice(l));
    }
    refresh(&mut term, &mut snap, &bytes);
    (fx, term, snap)
}

#[test]
fn kitty_placements_add_one_draw_call_each() {
    for api in apis_under_test() {
        let (mut plain, _t, snap) = kitty_setup(api, false);
        let p = plain.params(&snap);
        let base = plain.frame(&snap, &p).draw_calls;
        drop(plain);
        let (mut fx, _t, snap) = kitty_setup(api, true);
        let p = fx.params(&snap);
        assert_eq!(fx.frame(&snap, &p).draw_calls, base + 3, "{api:?}");
    }
}

#[test]
fn kitty_textures_upload_once_and_go_with_their_image() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = kitty_setup(api, true);
        let p = fx.params(&snap);
        let first = fx.frame(&snap, &p);
        assert_eq!(
            (first.upload_image_bytes, first.image_texture_bytes),
            (12, 12),
            "three 1x1 RGBA images"
        );
        let second = fx.frame(&snap, &p);
        assert_eq!(
            (second.upload_image_bytes, second.image_texture_bytes),
            (0, 12)
        );
        refresh(&mut term, &mut snap, b"\x1b_Ga=d,d=A,q=2\x1b\\");
        let third = fx.frame(&snap, &p);
        assert_eq!(third.image_texture_bytes, 0, "{api:?}");
        assert_eq!(fx.renderer.memory().image_texture_bytes, 0);
    }
}

/// Frames that show the images already synced skip the cache planning; a lost context or a
/// hidden pane makes the next frame do the work again.
#[test]
fn an_unchanged_image_set_skips_the_cache_sync_until_the_cache_is_emptied() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = kitty_setup(api, true);
        let p = fx.params(&snap);
        let first = fx.frame(&snap, &p);
        assert_eq!(
            (first.image_syncs_skipped, first.upload_image_bytes),
            (0, 12)
        );
        let second = fx.frame(&snap, &p);
        assert_eq!(
            (second.image_syncs_skipped, second.upload_image_bytes),
            (1, 0),
            "{api:?}"
        );
        fx.context_lost();
        let lost = fx.frame(&snap, &p);
        assert_eq!(
            (lost.image_syncs_skipped, lost.upload_image_bytes),
            (0, 12),
            "{api:?}: textures died with the context"
        );
        assert_eq!(fx.frame(&snap, &p).image_syncs_skipped, 1);
        fx.hide(None);
        let shown = fx.frame(&snap, &p);
        assert_eq!(
            (shown.image_syncs_skipped, shown.upload_image_bytes),
            (0, 12),
            "{api:?}: hiding deleted the textures"
        );
    }
}

const BLUE_IMAGE_2: &[u8] =
    b"\x1b[1;4H\x1b_Ga=T,f=32,s=1,v=1,c=1,r=1,i=2,z=-1,C=1,q=2;AAD//w==\x1b\\";
const TALL_IMAGE_2: &[u8] =
    b"\x1b[1;4H\x1b_Ga=T,f=32,s=1,v=2,c=1,r=1,i=2,z=-1,C=1,q=2;/wAA/wD/AP8=\x1b\\";

/// An animated image's next frame (same size, new generation) is written into its texture:
/// no texture is allocated, only the frame's bytes are uploaded.
#[test]
fn a_new_frame_of_the_same_size_is_written_in_place() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = kitty_setup(api, true);
        let p = fx.params(&snap);
        fx.frame(&snap, &p);
        let steady = fx.frame(&snap, &p);
        refresh(&mut term, &mut snap, BLUE_IMAGE_2);
        let updated = fx.frame(&snap, &p);
        assert_eq!(
            updated.texture_allocations, steady.texture_allocations,
            "{api:?}"
        );
        assert_eq!(updated.upload_image_bytes, 4, "{api:?}: one 1x1 frame");
        assert_eq!(updated.image_texture_bytes, 12, "{api:?}");
    }
}

/// A texture is uploaded when its image is new or changes generation, never per frame.
#[test]
fn kitty_texture_uploads_are_counted_once_per_generation() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = kitty_setup(api, true);
        let p = fx.params(&snap);
        let first = fx.frame(&snap, &p);
        assert_eq!(first.upload_image_bytes, 12, "{api:?}: three new images");
        for n in 0..3 {
            let steady = fx.frame(&snap, &p);
            assert_eq!(steady.upload_image_bytes, 0, "{api:?}: steady frame {n}");
        }
        refresh(&mut term, &mut snap, BLUE_IMAGE_2);
        let changed = fx.frame(&snap, &p);
        assert_eq!(changed.upload_image_bytes, 4, "{api:?}: one new generation");
        assert_eq!(fx.frame(&snap, &p).upload_image_bytes, 0, "{api:?}");
    }
}

/// The animation tick moves the image generation, so the cache sync memo must not skip the
/// frame it advanced: the new frame is uploaded in place, then the memo holds again.
#[test]
fn an_advanced_animation_frame_is_uploaded_not_skipped_by_the_sync_memo() {
    const ANIMATION: &[u8] = b"\x1b[1;4H\x1b_Ga=T,f=32,i=9,s=1,v=1,c=1,r=1,q=2;/wAA/w==\x1b\\\
        \x1b_Ga=f,f=32,i=9,s=1,v=1,z=40,q=2;AAD//w==\x1b\\\
        \x1b_Ga=a,i=9,r=1,z=30,q=2\x1b\\\x1b_Ga=a,i=9,s=3,q=2\x1b\\";
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = kitty_setup(api, false);
        refresh(&mut term, &mut snap, ANIMATION);
        let p = fx.params(&snap);
        let first = fx.frame(&snap, &p);
        assert_eq!(first.upload_image_bytes, 4, "{api:?}: the root frame");
        let steady = fx.frame(&snap, &p);
        assert_eq!(steady.image_syncs_skipped, 1, "{api:?}: memo armed");

        // The capture ticks the animation against the engine clock.
        term.advance_clock(1030);
        refresh(&mut term, &mut snap, b"");
        let advanced = fx.frame(&snap, &p);
        assert_eq!(
            advanced.image_syncs_skipped, 0,
            "{api:?}: the memo skipped a new frame"
        );
        assert_eq!(
            advanced.upload_image_bytes, 4,
            "{api:?}: one 1x1 frame, in place"
        );
        assert_eq!(
            advanced.texture_allocations, steady.texture_allocations,
            "{api:?}"
        );
        assert_eq!(
            fx.frame(&snap, &p).image_syncs_skipped,
            1,
            "{api:?}: memo re-armed"
        );
    }
}

/// A frame of another size cannot reuse the texture: exactly one allocation.
#[test]
fn a_frame_of_another_size_reallocates_its_texture() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = kitty_setup(api, true);
        let p = fx.params(&snap);
        fx.frame(&snap, &p);
        let steady = fx.frame(&snap, &p);
        refresh(&mut term, &mut snap, TALL_IMAGE_2);
        let grown = fx.frame(&snap, &p);
        assert_eq!(
            grown.texture_allocations,
            steady.texture_allocations + 1,
            "{api:?}"
        );
        assert_eq!(grown.upload_image_bytes, 8, "{api:?}");
        assert_eq!(grown.image_texture_bytes, 16, "{api:?}");
    }
}

#[test]
fn textures_of_an_old_size_go_when_released() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api, 2, 8, b"resize");
        let small = fx.params(&snap);
        let mut big = small.clone();
        big.size_px = (small.size_px.0 + 16, small.size_px.1 + 8);
        let a = fx.render(&snap, &small);
        let b = fx.render(&snap, &big);
        assert_eq!(
            b.stats.texture_allocations, 2,
            "a scene target and a texture of the new size"
        );
        assert_eq!(
            fx.renderer.memory().textures,
            3,
            "GDK still holds the old texture"
        );
        fx.reclaim(a);
        assert_eq!(
            fx.renderer.memory().textures,
            2,
            "{api:?}: stale texture deleted on release"
        );
        fx.reclaim(b);
        assert_eq!(fx.renderer.memory().textures, 2);
    }
}

/// A program placing one image 1100 times costs at most 1024 image draws per frame.
#[test]
fn kitty_placement_draws_are_capped_per_frame() {
    for api in apis_under_test() {
        let (mut plain, _t, snap) = kitty_setup(api, false);
        let p = plain.params(&snap);
        let base = plain.frame(&snap, &p).draw_calls;
        drop(plain);
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.kitty_terminal(1, 8);
        let mut snap = Snapshot::new();
        let mut bytes = KITTY_TEXT.to_vec();
        bytes.extend_from_slice(b"\x1b_Ga=t,f=32,s=1,v=1,i=5,q=2;/wAA/w==\x1b\\\x1b[1;1H");
        for n in 1..=1100 {
            bytes
                .extend_from_slice(format!("\x1b_Ga=p,i=5,p={n},c=1,r=1,C=1,q=2\x1b\\").as_bytes());
        }
        refresh(&mut term, &mut snap, &bytes);
        assert_eq!(
            snap.kitty().placements.len(),
            1024,
            "{api:?}: 1100 placed, the first 1024 in draw order kept"
        );
        let p = fx.params(&snap);
        let stats = fx.frame(&snap, &p);
        assert_eq!(stats.draw_calls, base + 1024, "{api:?}");
        assert_eq!(
            stats.upload_image_bytes, 4,
            "one upload for every placement"
        );
    }
}

/// The timer brackets the whole frame and reports it one frame late. Each frame is read back,
/// so its query has a result when the next frame asks (llvmpipe finishes them asynchronously).
#[test]
fn gpu_time_arrives_one_frame_late() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api, 2, 4, b"x");
        if !fx.gl().caps().timer_query {
            println!("{api:?}: no timer query, GPU time not measured");
            continue;
        }
        let p = fx.params(&snap);
        let (first, _) = fx.draw(&snap, &p);
        let (second, _) = fx.draw(&snap, &p);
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

/// Boxes ride in the background draw and the recolour in the text draw: highlights add no
/// draw call, and changing them rebuilds and reshapes no row.
#[test]
fn highlights_add_no_draw_call_and_rebuild_no_row() {
    for api in apis_under_test() {
        let (mut fx, _term, mut snap) =
            setup(api, 4, 20, b"\x1b[48;2;200;30;40mx\x1b[0m foo bar foo");
        let p = fx.params(&snap);
        let plain = fx.frame(&snap, &p);
        highlight(
            &mut snap,
            &[((0, 2), (0, 4)), ((0, 10), (0, 12))],
            Some(((0, 10), (0, 12))),
        );
        let lit = fx.frame(&snap, &p);
        assert_eq!(lit.draw_calls, plain.draw_calls, "{api:?}");
        assert_eq!((lit.rows_rebuilt, lit.shape_misses), (0, 0), "{api:?}");
    }
}
