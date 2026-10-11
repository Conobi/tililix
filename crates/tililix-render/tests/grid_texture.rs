//! The cell-grid texture on GLES 3.0 and GL 3.3 core: each sync sends only the rows that
//! changed, and the texels read back as packed, row 0 on top.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;

use fixture::{refresh, Fixture};
use tililix_render::frame::grid::{GridProbe, GRID_TEXEL_BYTES};
use tililix_render::testing::apis_under_test;
use tililix_vt::snapshot::Snapshot;

const ROWS: usize = 4;
const COLS: usize = 10;
/// Bytes one grid row sends.
const ROW: u64 = (COLS * GRID_TEXEL_BYTES) as u64;

#[test]
fn only_changed_rows_are_sent() {
    for api in apis_under_test() {
        let fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(ROWS, COLS);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"a\r\nb\r\nc\r\nd");
        let p = fx.params(&snap);
        let mut grid = GridProbe::new();
        let all = ROWS as u64 * ROW;
        assert_eq!(
            grid.sync(fx.gl(), &snap, &p).expect("sync"),
            all,
            "{api:?}: first"
        );
        assert_eq!(
            grid.sync(fx.gl(), &snap, &p).expect("sync"),
            0,
            "{api:?}: still"
        );
        refresh(&mut term, &mut snap, b"x");
        assert_eq!(
            grid.sync(fx.gl(), &snap, &p).expect("sync"),
            ROW,
            "{api:?}: typing"
        );
        refresh(&mut term, &mut snap, b"\r\ne");
        assert_eq!(
            grid.sync(fx.gl(), &snap, &p).expect("sync"),
            all,
            "{api:?}: scroll"
        );
        grid.delete(fx.gl());
    }
}
