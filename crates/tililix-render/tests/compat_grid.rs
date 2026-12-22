//! The resolved grid follows the frame's row plan: no GL, no display.

use std::num::NonZeroU64;

use proptest::prelude::*;
use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{DefaultColours, Engine, EngineConfig, HostConfig, HostLive};
use tililix_engine::parser::Rgb;
use tililix_engine::readers::frame::{Frame, ViewRequest};
use tililix_engine::storage::Size;
use tililix_render::compat::{ResolvedCell, ResolvedGrid, COMPAT_FRAME_MAX_CELLS};

/// An engine, its frame and the grid under test.
struct Rig {
    engine: Engine,
    frame: Frame,
    grid: ResolvedGrid,
    fx: Effects,
}

impl Rig {
    fn new(rows: u16, cols: u16) -> Rig {
        Rig::with_cap(rows, cols, 2 << 20)
    }

    fn with_cap(rows: u16, cols: u16, cap: usize) -> Rig {
        let size = Size { rows, cols };
        Rig {
            engine: Engine::with_config(EngineConfig::new(size, NonZeroU64::MIN)).expect("engine"),
            frame: Frame::with_cell_cap(cap),
            grid: ResolvedGrid::default(),
            fx: Effects::new(DrainBudget::DEFAULT),
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.engine.feed(bytes, &mut self.fx);
    }

    /// Captures and updates the grid; returns the rows it resolved.
    fn capture(&mut self) -> u32 {
        let rows = self.engine.size().rows;
        self.frame
            .begin(self.engine.frame_inputs(0), ViewRequest::follow(rows))
            .expect("capture")
            .complete();
        self.grid.update(&self.frame)
    }

    /// What a grid built from scratch from the same frame holds.
    fn fresh(&self) -> ResolvedGrid {
        let mut g = ResolvedGrid::default();
        g.update(&self.frame);
        g
    }

    fn assert_matches_fresh(&self) {
        let fresh = self.fresh();
        assert_eq!(self.grid.rows(), fresh.rows());
        for r in 0..fresh.rows() {
            assert_eq!(self.grid.row(r), fresh.row(r), "row {r}");
        }
    }
}

fn filled(rows: u16, cols: u16) -> Rig {
    let mut rig = Rig::new(rows, cols);
    for r in 0..rows {
        rig.feed(format!("\x1b[{};1Hrow {r} text", r + 1).as_bytes());
    }
    rig
}

#[test]
fn scroll_one_line_resolves_one_row() {
    for (rows, cols) in [(24, 80), (80, 300)] {
        let mut rig = filled(rows, cols);
        assert_eq!(
            rig.capture(),
            u32::from(rows),
            "the first capture resolves everything"
        );
        rig.feed(format!("\x1b[{rows};1H\nnew").as_bytes());
        assert_eq!(rig.capture(), 1, "{rows}x{cols}");
        assert_eq!(rig.grid.last_moved(), u32::from(rows) - 1);
        rig.assert_matches_fresh();
    }
}

#[test]
fn one_written_row_resolves_one_row() {
    let mut rig = filled(24, 80);
    rig.capture();
    rig.feed(b"\x1b[5;1Hchanged");
    assert_eq!(rig.capture(), 1);
    rig.assert_matches_fresh();
}

#[test]
fn an_idle_capture_resolves_nothing() {
    let mut rig = filled(24, 80);
    rig.capture();
    assert_eq!(rig.capture(), 0);
}

#[test]
fn a_colour_change_re_resolves_every_row() {
    let mut rig = filled(24, 80);
    rig.capture();
    rig.feed(b"\x1b]4;1;rgb:12/34/56\x07");
    assert_eq!(rig.capture(), 24);
    rig.assert_matches_fresh();
}

#[test]
fn a_scheme_change_re_resolves_every_row() {
    let mut rig = filled(24, 80);
    rig.capture();
    let size = rig.engine.size();
    let mut live = HostConfig::product_seeded(size, NonZeroU64::MIN).live;
    live.colours = DefaultColours {
        foreground: Rgb { r: 1, g: 2, b: 3 },
        ..DefaultColours::default()
    };
    rig.engine.update_host(HostLive { ..live }).expect("host");
    assert_eq!(rig.capture(), 24);
    rig.assert_matches_fresh();
}

#[test]
fn a_size_change_or_screen_switch_re_resolves_every_row() {
    let mut rig = filled(24, 80);
    rig.capture();
    rig.feed(b"\x1b[?1049h");
    assert_eq!(rig.capture(), 24);
    rig.feed(b"\x1b[?1049l");
    assert_eq!(rig.capture(), 24);
    rig.engine
        .resize(Size { rows: 20, cols: 60 }, &mut rig.fx)
        .expect("resize");
    assert_eq!(rig.capture(), 20);
    rig.assert_matches_fresh();
}

#[test]
fn a_sweep_re_resolves_kept_rows() {
    let mut rig = filled(24, 80);
    rig.capture();
    let before = rig.frame.table_epoch();
    // more distinct styles than the table has ids: a sweep reuses ids
    let mut i = 0u32;
    while rig.frame.table_epoch() == before && i < 400_000 {
        let flood: String = (0..2_000)
            .map(|k| {
                let n = i + k;
                format!(
                    "\x1b[38;2;{};{};{}mX",
                    n & 255,
                    (n >> 8) & 255,
                    (n >> 16) & 255
                )
            })
            .collect();
        rig.feed(flood.as_bytes());
        i += 2_000;
        rig.capture();
    }
    assert_ne!(
        rig.frame.table_epoch(),
        before,
        "the flood never swept the table"
    );
    assert_eq!(rig.grid.last_resolved(), 24);
    rig.assert_matches_fresh();
}

#[test]
fn release_drops_resolved_text() {
    let mut rig = filled(24, 80);
    rig.capture();
    rig.grid.release();
    assert_eq!((rig.grid.rows(), rig.grid.cols()), (0, 0));
    assert!(rig.grid.row(0).is_empty());
    assert_eq!(
        rig.capture(),
        24,
        "the next capture resolves everything again"
    );
}

#[test]
fn a_grid_over_the_compat_cap_stays_empty_and_resolves_nothing() {
    let cols = 2_000u16;
    let rows = u16::try_from(COMPAT_FRAME_MAX_CELLS / usize::from(cols) + 1).expect("rows");
    let mut rig = Rig::with_cap(rows, cols, usize::MAX >> 4);
    assert_eq!(rig.capture(), 0);
    assert_eq!(rig.grid.rows(), 0);
}

#[test]
fn a_kept_row_changed_since_the_last_update_is_resolved_anyway() {
    let mut rig = filled(24, 80);
    rig.capture();
    // two captures with no update between: the second grid update still sees the first one's change
    rig.feed(b"\x1b[3;1HONE");
    rig.frame
        .begin(rig.engine.frame_inputs(0), ViewRequest::follow(24))
        .expect("capture")
        .complete();
    rig.feed(b"\x1b[9;1HTWO");
    rig.capture();
    rig.assert_matches_fresh();
}

#[test]
fn rows_hold_cols_cells_even_when_the_frame_row_is_short() {
    let mut rig = Rig::new(6, 20);
    rig.capture();
    for r in 0..6 {
        assert_eq!(rig.grid.row(r).len(), 20);
        assert!(rig
            .grid
            .row(r)
            .iter()
            .all(|c| *c == ResolvedCell::default()));
    }
}

#[derive(Clone, Debug)]
enum Op {
    Print(String),
    Sgr(u8),
    Newline,
    Region(u8, u8),
    InsertLines(u8),
    DeleteLines(u8),
    EraseDisplay(u8),
    EraseLine(u8),
    Resize(u16, u16),
    Alt(bool),
    Palette(u8),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        "[a-z ]{1,30}".prop_map(Op::Print),
        (0u8..108).prop_map(Op::Sgr),
        Just(Op::Newline),
        (1u8..10, 10u8..24).prop_map(|(a, b)| Op::Region(a, b)),
        (1u8..5).prop_map(Op::InsertLines),
        (1u8..5).prop_map(Op::DeleteLines),
        (0u8..3).prop_map(Op::EraseDisplay),
        (0u8..3).prop_map(Op::EraseLine),
        (5u16..30, 10u16..90).prop_map(|(r, c)| Op::Resize(r, c)),
        any::<bool>().prop_map(Op::Alt),
        (0u8..16).prop_map(Op::Palette),
    ]
}

fn apply(rig: &mut Rig, op: &Op) {
    let bytes = match op {
        Op::Print(s) => s.clone(),
        Op::Sgr(n) => format!("\x1b[{n}m"),
        Op::Newline => "\r\n".to_owned(),
        Op::Region(a, b) => format!("\x1b[{a};{b}r"),
        Op::InsertLines(n) => format!("\x1b[{n}L"),
        Op::DeleteLines(n) => format!("\x1b[{n}M"),
        Op::EraseDisplay(n) => format!("\x1b[{n}J"),
        Op::EraseLine(n) => format!("\x1b[{n}K"),
        Op::Resize(r, c) => {
            rig.engine
                .resize(Size { rows: *r, cols: *c }, &mut rig.fx)
                .expect("resize");
            return;
        }
        Op::Alt(on) => format!("\x1b[?1049{}", if *on { 'h' } else { 'l' }),
        Op::Palette(n) => format!("\x1b]4;{n};rgb:{:02x}/22/33\x07", n.wrapping_mul(16)),
    };
    rig.feed(bytes.as_bytes());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn incremental_grid_equals_a_fresh_resolve(
        ops in proptest::collection::vec((op(), 1usize..4), 1..40),
    ) {
        let mut rig = Rig::new(24, 80);
        rig.capture();
        let mut since = 0;
        for (op, every) in &ops {
            apply(&mut rig, op);
            since += 1;
            if since >= *every {
                since = 0;
                rig.capture();
                let fresh = rig.fresh();
                prop_assert_eq!(rig.grid.rows(), fresh.rows());
                for r in 0..fresh.rows() {
                    prop_assert_eq!(rig.grid.row(r), fresh.row(r), "row {}", r);
                }
            }
        }
    }
}
