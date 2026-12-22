//! The cell-grid texture on GLES 3.0 and GL 3.3 core: each sync sends only the rows that
//! changed, and the texels read back as packed, row 0 on top.

#[path = "gl_runner/fixture.rs"]
mod fixture;
mod font_common;
mod golden_common;

use fixture::{highlight, refresh, Fixture};
use tililix_render::compat::Snapshot;
use tililix_render::frame::grid::{GridProbe, GRID_TEXEL_BYTES};
use tililix_render::testing::apis_under_test;
use tililix_render::types::{AgeInputs, CellCause, SearchColors};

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

#[test]
fn texels_read_back_as_packed_with_row_zero_on_top() {
    for api in apis_under_test() {
        let fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(ROWS, COLS);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"a\r\n\x1b[1mb");
        let p = fx.params(&snap);
        let mut grid = GridProbe::new();
        grid.sync(fx.gl(), &snap, &p).expect("sync");
        let t = grid.texels(fx.gl()).expect("read back");
        assert_eq!(t.len(), ROWS * COLS, "{api:?}");
        assert_eq!(t[0][0], u32::from('a'), "{api:?}: row 0 is the top row");
        assert_eq!(t[COLS][0], u32::from('b'), "{api:?}");
        assert_eq!(t[COLS][1] >> 24, 1, "{api:?}: bold");
        assert_eq!(t[COLS + 1][2] >> 24 & 2, 2, "{api:?}: cursor after 'b'");
        assert_eq!(t[0][3], 0, "{api:?}: reserved word");
        refresh(&mut term, &mut snap, b"\x1b[1;1Hz");
        assert_eq!(
            grid.sync(fx.gl(), &snap, &p).expect("sync"),
            2 * ROW,
            "{api:?}"
        );
        let t = grid.texels(fx.gl()).expect("read back");
        assert_eq!(
            (t[0][0], t[COLS][0]),
            (u32::from('z'), u32::from('b')),
            "{api:?}"
        );
        grid.delete(fx.gl());
    }
}

/// Ages ride in word 3 and the cause bits: an aged grid sends exactly what a plain one sends,
/// and its texture holds the births.
#[test]
fn aged_grids_send_the_same_bytes_and_read_back_their_births() {
    for api in apis_under_test() {
        let fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(ROWS, COLS);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"a\r\nb");
        let p = fx.params(&snap);
        let (mut plain, mut aged) = (GridProbe::new(), GridProbe::new());
        let both = |plain: &mut GridProbe, aged: &mut GridProbe, snap: &Snapshot, ms: i64| {
            aged.set_age(Some((ms * 1_000, AgeInputs::default())));
            (
                plain.sync(fx.gl(), snap, &p).expect("sync"),
                aged.sync(fx.gl(), snap, &p).expect("sync"),
            )
        };
        let all = ROWS as u64 * ROW;
        assert_eq!(
            both(&mut plain, &mut aged, &snap, 1_000),
            (all, all),
            "{api:?}: first"
        );
        assert_eq!(
            both(&mut plain, &mut aged, &snap, 1_016),
            (0, 0),
            "{api:?}: still"
        );
        refresh(&mut term, &mut snap, b"x");
        assert_eq!(
            both(&mut plain, &mut aged, &snap, 1_032),
            (ROW, ROW),
            "{api:?}: typing"
        );
        refresh(&mut term, &mut snap, b"\r\ne");
        let (sent_plain, sent_aged) = both(&mut plain, &mut aged, &snap, 1_048);
        assert_eq!(sent_aged, sent_plain, "{api:?}: a new line");
        let t = aged.texels(fx.gl()).expect("read back");
        let written = CellCause::Written as u32 - 1;
        assert_eq!(
            (t[COLS + 1][3], t[COLS + 1][2] >> 29),
            (1_032, written),
            "{api:?}: x"
        );
        assert_eq!(
            (t[2 * COLS][3], t[2 * COLS][2] >> 29),
            (1_048, written),
            "{api:?}: e"
        );
        assert_eq!(t[0][3], 0, "{api:?}: 'a' predates the ages");
        assert!(aged.take_births().contains(CellCause::Written), "{api:?}");
        let t = plain.texels(fx.gl()).expect("read back");
        assert!(
            t.iter().all(|t| t[3] == 0 && t[2] >> 29 == 0),
            "{api:?}: ages off"
        );
        plain.delete(fx.gl());
        aged.delete(fx.gl());
    }
}

#[test]
fn changing_highlights_repacks_only_changed_rows() {
    for api in apis_under_test() {
        let fx = Fixture::new(api, "Fira Code", 12.0);
        let mut term = fx.terminal(ROWS, COLS);
        let mut snap = Snapshot::new();
        refresh(&mut term, &mut snap, b"foo\r\nfoo\r\nbar");
        let p = fx.params(&snap);
        let mut grid = GridProbe::new();
        grid.sync(fx.gl(), &snap, &p).expect("sync");
        let mut sync = |snap: &Snapshot| grid.sync(fx.gl(), snap, &p).expect("sync");
        highlight(&mut snap, &[((0, 0), (0, 2))], None);
        assert_eq!(sync(&snap), ROW, "{api:?}: a match appears");
        let both = [((0, 0), (0, 2)), ((1, 0), (1, 2))];
        highlight(&mut snap, &both, Some(((1, 0), (1, 2))));
        assert_eq!(sync(&snap), ROW, "{api:?}: a current match joins");
        highlight(&mut snap, &both, Some(((0, 0), (0, 2))));
        assert_eq!(sync(&snap), 2 * ROW, "{api:?}: the current match moves");
        assert_eq!(sync(&snap), 0, "{api:?}: unchanged");
        let t = grid.texels(fx.gl()).expect("read back");
        let c = SearchColors::default();
        let word = |[r, g, b]: [u8; 3]| u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16;
        assert_eq!(t[0][2] & 0xFF_FFFF, word(c.selected_bg), "{api:?}");
        assert_eq!(t[COLS][2] & 0xFF_FFFF, word(c.match_bg), "{api:?}");
        highlight(&mut snap, &[], None);
        assert_eq!(
            grid.sync(fx.gl(), &snap, &p).expect("sync"),
            2 * ROW,
            "{api:?}: cleared"
        );
        grid.delete(fx.gl());
    }
}
