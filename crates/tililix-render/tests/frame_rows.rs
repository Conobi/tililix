//! Per-row state of the GL frame: rows rebuilt per frame, the atlas-reset restart, and what
//! hiding, context loss and destruction free.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;

use fixture::{near, opaque, px, refresh, Fixture, BACKGROUND};
use tililix_render::frame::FrameRenderer;
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
use tililix_render::types::{FrameParams, PaneMemory, UnfocusedEffects};
use tililix_vt::snapshot::Snapshot;
use tililix_vt::Terminal;

/// Four rows of text; the cursor is parked on row 0, column 10.
const TEXT: &[u8] = b"alpha\r\nbravo\r\ncharlie\r\ndelta\x1b[1;11H";

fn setup(api: GlApi) -> (Fixture, Terminal, Snapshot) {
    let fx = Fixture::new(api, "Fira Code", 12.0);
    let mut term = fx.terminal(4, 20);
    let mut snap = Snapshot::new();
    refresh(&mut term, &mut snap, TEXT);
    (fx, term, snap)
}

#[test]
fn blank_frame_is_the_background() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(2, 4);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"");
        let p = fx.params(&snap);
        let (_, img) = fx.draw(&snap, &p);
        for xy in [
            (0, 0),
            (img.width - 1, 0),
            (0, img.height - 1),
            (img.width - 1, img.height - 1),
        ] {
            assert!(
                near(px(&img, xy), opaque(BACKGROUND), 1),
                "{api:?} {xy:?}: {:?}",
                px(&img, xy)
            );
        }
    }
}

#[test]
fn explicit_background_cell_is_drawn() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(1, 3);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"\x1b[48;2;200;30;40m \x1b[0m");
        let p = fx.params(&snap);
        let (_, img) = fx.draw(&snap, &p);
        assert!(
            near(px(&img, fx.center(&p, 0, 0)), [200, 30, 40, 255], 1),
            "{api:?}"
        );
        assert!(
            near(px(&img, fx.center(&p, 0, 2)), opaque(BACKGROUND), 1),
            "{api:?}"
        );
    }
}

#[test]
fn first_frame_rebuilds_every_row() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api);
        let p = fx.params(&snap);
        let s = fx.frame(&snap, &p);
        assert_eq!(
            (s.frames_built, s.rows_in_frame, s.rows_rebuilt),
            (1, 4, 4),
            "{api:?}"
        );
    }
}

#[test]
fn unchanged_snapshot_rebuilds_nothing_and_uploads_no_atlas_bytes() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api);
        let p = fx.params(&snap);
        let first = fx.frame(&snap, &p);
        let second = fx.frame(&snap, &p);
        assert_eq!(second.rows_rebuilt, 0, "{api:?}");
        assert_eq!(
            (
                second.upload_atlas_bytes,
                second.glyphs_rasterized,
                second.shape_misses
            ),
            (0, 0, 0)
        );
        assert_eq!(second.texture_allocations, 0);
        assert_eq!(
            second.upload_instance_bytes, first.upload_instance_bytes,
            "whole buffers every frame"
        );
    }
}

/// The written row plus the cursor's row, which libghostty marks whenever the cursor moves
/// during a frame (here it leaves row 0 and comes back): nothing else.
#[test]
fn one_written_row_rebuilds_it_and_the_cursor_row() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = setup(api);
        let p = fx.params(&snap);
        fx.frame(&snap, &p);
        let seen = snap.generation();
        refresh(&mut term, &mut snap, b"\x1b[3;1Hzz\x1b[1;11H");
        let changed: Vec<usize> = snap.rows_changed_since(seen).collect();
        assert_eq!(
            changed,
            [0, 2],
            "{api:?}: the written row and the cursor row"
        );
        assert_eq!(fx.frame(&snap, &p).rows_rebuilt, 2, "{api:?}");
    }
}

#[test]
fn cursor_moving_between_rows_rebuilds_both() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = setup(api);
        let p = fx.params(&snap);
        fx.frame(&snap, &p);
        refresh(&mut term, &mut snap, b"\x1b[3;1H");
        assert_eq!(fx.frame(&snap, &p).rows_rebuilt, 2, "{api:?}");
    }
}

#[test]
fn cursor_moving_within_a_row_rebuilds_it() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = setup(api);
        let p = fx.params(&snap);
        fx.frame(&snap, &p);
        refresh(&mut term, &mut snap, b"\x1b[1;3H");
        assert_eq!(fx.frame(&snap, &p).rows_rebuilt, 1, "{api:?}");
    }
}

#[test]
fn cursor_visibility_and_selection_rebuild_nothing() {
    for api in apis_under_test() {
        let (mut fx, _term, mut snap) = setup(api);
        let mut p = fx.params(&snap);
        fx.frame(&snap, &p);
        p.cursor_visible = true;
        assert_eq!(fx.frame(&snap, &p).rows_rebuilt, 0, "blink phase");
        snap.set_selection(Some(((0, 0), (1, 3))));
        assert_eq!(
            fx.frame(&snap, &p).rows_rebuilt,
            0,
            "selection is an overlay"
        );
    }
}

/// Every frame-wide input rebuilds all four rows once, then nothing.
#[test]
fn frame_wide_inputs_rebuild_every_row() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = setup(api);
        let mut p = fx.params(&snap);
        p.unfocused = UnfocusedEffects {
            transparency: 0.3,
            desaturation: 0.5,
        };
        fx.frame(&snap, &p);
        let check = |fx: &mut Fixture, snap: &Snapshot, p: &FrameParams, what: &str| {
            assert_eq!(fx.frame(snap, p).rows_rebuilt, 4, "{api:?}: {what}");
            assert_eq!(
                fx.frame(snap, p).rows_rebuilt,
                0,
                "{api:?}: {what}, second frame"
            );
        };
        p.background.rgb = [0x2a, 0x1e, 0x40];
        check(&mut fx, &snap, &p, "background");
        p.ligatures = false;
        p.feature_set = fx.features(false);
        check(&mut fx, &snap, &p, "ligatures");
        p.focused = false;
        check(&mut fx, &snap, &p, "unfocused effects");
        p.size_px.0 += 7;
        check(&mut fx, &snap, &p, "surface size");
        refresh(&mut term, &mut snap, b"\x1b[?5h");
        check(&mut fx, &snap, &p, "DECSCNM");
        term.set_default_color_overrides(Some((255, 0, 0)), Some((0, 0, 0)));
        refresh(&mut term, &mut snap, b"");
        check(&mut fx, &snap, &p, "default colours");
    }
}

/// Rows 1–3 stay put while row 0 shows eight new wide (tofu) glyphs per frame at 72 pt ×2,
/// until the R8 atlas resets. That frame rebuilds every row once (their rects are stale),
/// and the next frame rebuilds nothing.
#[test]
fn atlas_reset_rebuilds_every_row_once() {
    let mut fx = Fixture::with_scale(GlApi::Gles30, "Fira Code", 72.0, 2.0);
    let mut term = fx.terminal(4, 16);
    let mut snap = Snapshot::new();
    refresh(&mut term, &mut snap, b"\x1b[2;1Hstatic\r\nrows\r\nhere");
    let mut next = 0x4E00u32;
    for _ in 0..200 {
        let mut bytes = b"\x1b[1;1H".to_vec();
        for _ in 0..8 {
            let c = char::from_u32(next).expect("CJK ideograph");
            bytes.extend_from_slice(c.to_string().as_bytes());
            next += 1;
        }
        refresh(&mut term, &mut snap, &bytes);
        let p = fx.params(&snap);
        let stats = fx.frame(&snap, &p);
        if stats.atlas_resets > 0 {
            assert_eq!(
                stats.rows_rebuilt, 4,
                "a reset rebuilds every row in the same frame"
            );
            let again = fx.frame(&snap, &p);
            assert_eq!((again.rows_rebuilt, again.atlas_resets), (0, 0));
            return;
        }
    }
    panic!("no atlas reset after 1600 distinct 72 pt glyphs");
}

#[test]
fn hide_keeps_only_the_presented_texture_and_reveal_rebuilds() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api);
        let p = fx.params(&snap);
        let a = fx.render(&snap, &p);
        let b = fx.render(&snap, &p);
        fx.reclaim(a);
        fx.hide(Some(b.texture));
        let one = u64::from(p.size_px.0) * u64::from(p.size_px.1) * 4;
        assert_eq!(
            fx.renderer.memory(),
            PaneMemory {
                textures: 1,
                texture_bytes: one,
                row_state_bytes: 0,
                instance_bytes: 0,
                image_texture_bytes: 0
            },
            "{api:?}"
        );
        fx.reclaim(b);
        assert_eq!(fx.renderer.memory().textures, 1, "the kept texture stays");
        assert_eq!(
            fx.frame(&snap, &p).rows_rebuilt,
            4,
            "reveal rebuilds every row"
        );
    }
}

#[test]
fn textures_released_while_hidden_are_deleted_except_the_kept_one() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api);
        let p = fx.params(&snap);
        let a = fx.render(&snap, &p);
        let b = fx.render(&snap, &p);
        fx.hide(Some(b.texture));
        assert_eq!(fx.renderer.memory().textures, 2, "both still held by GDK");
        fx.reclaim(a);
        assert_eq!(fx.renderer.memory().textures, 1, "{api:?}");
        fx.reclaim(b);
        assert_eq!(
            fx.renderer.memory().textures,
            1,
            "{api:?}: the kept one stays"
        );
    }
}

#[test]
fn context_loss_forgets_every_object_and_the_next_frame_recreates_them() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api);
        let p = fx.params(&snap);
        let a = fx.render(&snap, &p);
        fx.context_lost();
        assert_eq!(fx.renderer.memory(), PaneMemory::default(), "{api:?}");
        fx.reclaim(a);
        fx.gl()
            .check_error()
            .expect("a release from the lost context makes no GL call");
        let next = fx.frame(&snap, &p);
        assert_eq!(
            (next.texture_allocations, next.rows_rebuilt),
            (2, 4),
            "{api:?}"
        );
    }
}

#[test]
fn destroy_frees_everything_and_hands_back_lent_textures() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api);
        let p = fx.params(&snap);
        let released = fx.render(&snap, &p);
        let lent = fx.render(&snap, &p);
        fx.reclaim(released);
        assert_eq!(
            fx.destroy(),
            1,
            "{api:?}: only the texture GDK still holds is handed back"
        );
        assert_eq!(fx.renderer.memory(), PaneMemory::default(), "{api:?}");
        fx.reclaim(lent);
        fx.gl()
            .check_error()
            .expect("a late release only deletes its fence");
    }
}

/// A frame that fails (here: a surface past the GPU texture limit) leaves a hidden pane
/// hidden, so a texture GDK releases afterwards is still deleted.
#[test]
fn a_failed_frame_leaves_a_hidden_pane_hidden() {
    for api in apis_under_test() {
        let (mut fx, _term, snap) = setup(api);
        let p = fx.params(&snap);
        let a = fx.render(&snap, &p);
        let b = fx.render(&snap, &p);
        fx.hide(Some(b.texture));
        let mut huge = p.clone();
        huge.size_px.0 = fx.gl().caps().max_texture_size + 1;
        assert!(fx.try_render(&snap, &huge).is_err(), "{api:?}");
        fx.reclaim(a);
        assert_eq!(fx.renderer.memory().textures, 1, "{api:?}: still hidden");
        fx.reclaim(b);
    }
}

/// The incremental frame after `bytes` equals a fresh renderer's frame of the same snapshot.
fn assert_incremental_matches_fresh(fx: &mut Fixture, snap: &Snapshot, what: &str) {
    let p = fx.params(snap);
    let (_, incremental) = fx.draw(snap, &p);
    let fresh = fx.draw_fresh(snap, &p);
    assert_eq!(
        (incremental.width, incremental.height),
        (fresh.width, fresh.height),
        "{what}"
    );
    let differing = incremental
        .pixels
        .iter()
        .zip(&fresh.pixels)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        differing, 0,
        "{what}: incremental frame differs from a fresh one"
    );
}

#[test]
fn incremental_frames_after_edits_equal_a_fresh_frame() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = setup(api);
        let mut p = fx.params(&snap);
        p.cursor_visible = true;
        fx.frame(&snap, &p);
        let edits: [&[u8]; 4] = [
            b"\x1b[2;3H\x1b[31mXY\x1b[0m",
            b"\x1b[4;1H\x1b[2K==> != <=",
            b"\x1b[1;1H\x1b[7m alpha \x1b[0m\x1b[3;5H",
            b"\x1b[2J\x1b[1;1Hfresh",
        ];
        for (i, bytes) in edits.iter().enumerate() {
            refresh(&mut term, &mut snap, bytes);
            assert_incremental_matches_fresh(&mut fx, &snap, &format!("{api:?} edit {i}"));
        }
    }
}

#[test]
fn scrolling_into_the_scrollback_redraws_the_viewport() {
    for api in apis_under_test() {
        let mut fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.scrollback_terminal(4, 20, 100);
        let mut snap = Snapshot::new();
        let lines: Vec<u8> = (0..30)
            .flat_map(|i| format!("line {i}\r\n").into_bytes())
            .collect();
        refresh(&mut term, &mut snap, &lines);
        let p = fx.params(&snap);
        fx.frame(&snap, &p);
        term.scroll_viewport_delta(-10);
        refresh(&mut term, &mut snap, b"");
        assert_eq!(
            fx.frame(&snap, &p).rows_rebuilt,
            4,
            "{api:?}: every viewport row moved"
        );
        term.scroll_viewport_delta(3);
        refresh(&mut term, &mut snap, b"");
        assert_incremental_matches_fresh(&mut fx, &snap, &format!("{api:?} scrolled"));
    }
}

#[test]
fn a_grid_resize_rebuilds_every_row() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = setup(api);
        let p = fx.params(&snap);
        fx.frame(&snap, &p);
        term.resize(6, 12).expect("resize");
        refresh(&mut term, &mut snap, b"");
        let p = fx.params(&snap);
        let s = fx.frame(&snap, &p);
        assert_eq!((s.rows_in_frame, s.rows_rebuilt), (6, 6), "{api:?}");
        refresh(&mut term, &mut snap, b"\x1b[5;1Hafter resize");
        assert_incremental_matches_fresh(&mut fx, &snap, &format!("{api:?} resized"));
    }
}

#[test]
fn a_font_change_rebuilds_every_row() {
    for api in apis_under_test() {
        let (mut fx, mut term, mut snap) = setup(api);
        let p = fx.params(&snap);
        fx.frame(&snap, &p);
        fx.set_font("Cascadia Code", 14.0);
        term.set_cell_size(fx.metrics.width, fx.metrics.height);
        refresh(&mut term, &mut snap, b"");
        let p = fx.params(&snap);
        assert_eq!(fx.frame(&snap, &p).rows_rebuilt, 4, "{api:?}");
        assert_incremental_matches_fresh(&mut fx, &snap, &format!("{api:?} new font"));
    }
}
