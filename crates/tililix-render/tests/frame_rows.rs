//! Per-row state of the GL frame: rows rebuilt per frame, the atlas-reset restart, and what
//! hiding, context loss and destruction free.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;

use fixture::{near, opaque, px, refresh, Fixture, BACKGROUND};
use tililix_render::gl::GlApi;
use tililix_render::testing::apis_under_test;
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
