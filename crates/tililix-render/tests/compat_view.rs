//! The compat view: a frame and the grid over it, with the selection and search the widget adds.

use std::num::NonZeroU64;

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, EngineConfig, ViewScroll};
use tililix_engine::readers::frame::{CaptureReport, ViewRequest};
use tililix_engine::readers::search::{SearchCells, SearchRun as EngineRun};
use tililix_engine::storage::{Size, ViewTop};
use tililix_render::compat::{CursorShape, SearchRun, Snapshot};

struct Rig {
    engine: Engine,
    fx: Effects,
    snap: Snapshot,
}

impl Rig {
    fn new(rows: u16, cols: u16) -> Rig {
        let size = Size { rows, cols };
        Rig {
            engine: Engine::with_config(EngineConfig::new(size, NonZeroU64::MIN)).expect("engine"),
            fx: Effects::new(DrainBudget::DEFAULT),
            snap: Snapshot::new(),
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.engine.feed(bytes, &mut self.fx);
    }

    /// One capture as the widget makes it: begin, complete, finish.
    fn capture(&mut self) -> CaptureReport {
        let rows = self.engine.size().rows;
        let req = match self.engine.view_top() {
            ViewTop::At(anchor) => ViewRequest::at(anchor, rows),
            ViewTop::Follow => ViewRequest::follow(rows),
        };
        let report = self
            .snap
            .frame_mut()
            .begin(self.engine.frame_inputs(0), req)
            .expect("capture")
            .complete();
        self.snap.finish(&report);
        report
    }
}

#[test]
fn a_new_view_is_empty() {
    let snap = Snapshot::new();
    assert_eq!((snap.rows(), snap.cols()), (0, 0));
    assert!(snap.cursor().is_none());
    assert_eq!(snap.generation(), 0);
}

#[test]
fn finish_resolves_rows_and_exposes_them_like_the_old_screen() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"hello");
    rig.capture();
    assert_eq!((rig.snap.rows(), rig.snap.cols()), (4, 10));
    assert_eq!(rig.snap.screen().row(0)[0].c, 'h');
    assert_eq!(rig.snap.screen().cell(0, 4).c, 'o');
}

#[test]
fn generation_follows_the_frame_and_rows_changed_since_uses_its_stamps() {
    let mut rig = Rig::new(6, 20);
    rig.feed(b"one\r\ntwo");
    rig.capture();
    let seen = rig.snap.generation();
    assert_eq!(rig.snap.rows_changed_since(seen).count(), 0);
    rig.feed(b"\x1b[5;1Hnew");
    rig.capture();
    assert!(rig.snap.generation() > seen);
    assert_eq!(rig.snap.rows_changed_since(seen).collect::<Vec<_>>(), [4]);
}

#[test]
fn a_scroll_moves_the_generation_so_the_age_tracker_sees_it() {
    let mut rig = Rig::new(4, 10);
    for i in 0..30 {
        rig.feed(format!("line {i}\r\n").as_bytes());
    }
    rig.capture();
    let (generation, viewport) = (rig.snap.generation(), rig.snap.viewport());
    rig.engine.scroll_view(ViewScroll::Lines(-3));
    rig.capture();
    assert_ne!(rig.snap.viewport().offset, viewport.offset);
    assert!(rig.snap.generation() > generation);
    // and the same again for a blank-filled history, where every row looks alike
    let mut blank = Rig::new(4, 10);
    blank.feed(&b"\r\n".repeat(30));
    blank.capture();
    let generation = blank.snap.generation();
    blank.engine.scroll_view(ViewScroll::Lines(-3));
    blank.capture();
    assert!(
        blank.snap.generation() > generation,
        "rows of equal text still moved"
    );
}

#[test]
fn cursor_modes_and_colours_come_from_the_frame() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"\x1b[5 q\x1b[2;3H");
    rig.capture();
    let c = rig.snap.cursor().expect("cursor");
    assert_eq!(
        (c.row, c.col, c.shape, c.blinking),
        (1, 2, CursorShape::Bar, true)
    );
    assert!(c.visible);
    rig.feed(b"\x1b[?25l");
    rig.capture();
    assert!(!rig.snap.cursor().expect("cursor").visible);

    rig.feed(b"\x1b[1;10Hz");
    rig.capture();
    assert!(rig.snap.modes().cursor_pending_wrap);

    assert!(!rig.snap.modes().reverse_video && !rig.snap.modes().mouse_tracking);
    rig.feed(b"\x1b[?5h\x1b[?1000h\x1b[?1049h");
    rig.capture();
    let m = rig.snap.modes();
    assert!(m.reverse_video && m.mouse_tracking && m.alt_screen);
    assert_eq!(rig.snap.colors().fg, rig.snap.frame().colours().fg);
}

fn run(row: usize, first: usize, last: usize) -> EngineRun {
    EngineRun { row, first, last }
}

#[test]
fn a_search_built_for_another_frame_draws_nothing() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"abc abc");
    rig.capture();
    let generation = rig.snap.generation();
    let cells = |generation| SearchCells {
        generation,
        matches: vec![run(0, 0, 2), run(0, 4, 6)],
        selected: vec![run(0, 4, 6)],
    };
    rig.snap.set_search(Some(cells(generation + 1)));
    assert!(rig.snap.visible_search().is_empty());
    rig.snap.set_search(Some(cells(generation)));
    let runs = rig.snap.visible_search();
    assert_eq!(
        runs,
        [
            SearchRun {
                row: 0,
                first: 4,
                last: 6,
                selected: true
            },
            SearchRun {
                row: 0,
                first: 0,
                last: 2,
                selected: false
            },
            SearchRun {
                row: 0,
                first: 4,
                last: 6,
                selected: false
            },
        ],
        "selected runs first"
    );
}

#[test]
fn row_ids_encode_engine_ids_injectively() {
    let mut rig = Rig::new(4, 10);
    for i in 0..20 {
        rig.feed(format!("line {i}\r\n").as_bytes());
    }
    rig.capture();
    let live = rig.snap.row_ids().to_vec();
    assert_eq!(live.len(), 4);
    rig.capture();
    assert_eq!(rig.snap.row_ids(), live, "equal rows, equal ids");
    rig.engine.scroll_view(ViewScroll::Lines(-8));
    rig.capture();
    let frozen = rig.snap.row_ids().to_vec();
    let mut all: Vec<[u64; 2]> = live.iter().chain(frozen.iter()).copied().collect();
    let before = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), before, "live and history ids never collide");
    assert!(all.iter().all(|id| *id != [0, 0]));
}

#[test]
fn release_memory_drops_rows_and_the_next_capture_is_full() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"hello");
    rig.capture();
    rig.snap.release_memory();
    assert_eq!(rig.snap.rows(), 0);
    assert!(rig.snap.row_ids().is_empty());
    assert!(rig.capture().full);
    assert_eq!(rig.snap.screen().cell(0, 0).c, 'h');
}

#[test]
fn the_selection_is_outside_the_generation() {
    let mut rig = Rig::new(4, 10);
    rig.feed(b"hello");
    rig.capture();
    let generation = rig.snap.generation();
    rig.snap.set_selection(Some(((0, 1), (0, 3))));
    assert_eq!(rig.snap.visible_selection(), Some(((0, 1), (0, 3))));
    assert_eq!(rig.snap.generation(), generation);
}
