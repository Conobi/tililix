//! An engine and the capture a widget makes of it, standing where a libghostty terminal stood
//! in the renderer's tests and benches. Not part of the renderer's API.

use std::num::NonZeroU64;

use tililix_engine::effects::{Answer, DrainBudget, Effect, Effects, Request};
use tililix_engine::engine::{DefaultColours, Engine, HostConfig, HostInfo, HostLive, ViewScroll};
use tililix_engine::graphics::budget::GraphicsPool;
use tililix_engine::graphics::decode;
use tililix_engine::graphics::limits::GraphicsLimits;
use tililix_engine::graphics::request::FileAnswer;
use tililix_engine::graphics::store::GraphicsConfig;
use tililix_engine::parser::{Rgb, ValidatedLimits};
use tililix_engine::readers::frame::ViewRequest;
use tililix_engine::readers::view::SelectionSpan;
use tililix_engine::storage::{ResizeError, Size, ViewTop};

use super::{CellFlags, SearchRun, Snapshot};

/// The 16 theme colours libghostty gave a terminal whose host set none of its own.
pub const ANSI: [[u8; 3]; 16] = [
    [0x1d, 0x1f, 0x21],
    [0xcc, 0x66, 0x66],
    [0xb5, 0xbd, 0x68],
    [0xf0, 0xc6, 0x74],
    [0x81, 0xa2, 0xbe],
    [0xb2, 0x94, 0xbb],
    [0x8a, 0xbe, 0xb7],
    [0xc5, 0xc8, 0xc6],
    [0x66, 0x66, 0x66],
    [0xd5, 0x4e, 0x53],
    [0xb9, 0xca, 0x4a],
    [0xe7, 0xc5, 0x47],
    [0x7a, 0xa6, 0xda],
    [0xc3, 0x97, 0xd8],
    [0x70, 0xc0, 0xb1],
    [0xea, 0xea, 0xea],
];

fn rgb(c: [u8; 3]) -> Rgb {
    Rgb {
        r: c[0],
        g: c[1],
        b: c[2],
    }
}

/// An engine with a theme and a cell size, captured into a [`Snapshot`] on demand.
pub struct Term {
    engine: Engine,
    fx: Effects,
    live: HostLive,
    now_ms: u64,
}

impl Term {
    /// A `rows` x `cols` terminal with the given cell size and default colours.
    pub fn new(
        rows: usize,
        cols: usize,
        cell_px: (u32, u32),
        foreground: [u8; 3],
        background: [u8; 3],
    ) -> Term {
        Self::build(rows, cols, cell_px, foreground, background, false)
    }

    /// As [`new`](Self::new) with Kitty graphics on (default limits).
    pub fn with_kitty(
        rows: usize,
        cols: usize,
        cell_px: (u32, u32),
        foreground: [u8; 3],
        background: [u8; 3],
    ) -> Term {
        Self::build(rows, cols, cell_px, foreground, background, true)
    }

    fn build(
        rows: usize,
        cols: usize,
        cell_px: (u32, u32),
        foreground: [u8; 3],
        background: [u8; 3],
        kitty: bool,
    ) -> Term {
        let size = Size {
            rows: u16::try_from(rows).expect("rows fit u16"),
            cols: u16::try_from(cols).expect("cols fit u16"),
        };
        let mut host = HostConfig::product_seeded(size, NonZeroU64::MIN);
        if kitty {
            let limits = GraphicsLimits::default().validated().expect("limits");
            host.graphics = Some(
                GraphicsConfig::try_new(GraphicsPool::new(limits.pool_bytes()), limits)
                    .expect("graphics limits"),
            );
        }
        let mut live = host.live;
        let engine = Engine::new(HostInfo::new(host).expect("host"), ValidatedLimits::DEFAULT);
        live.cell_px = cell_px;
        let mut term = Term {
            engine,
            fx: Effects::new(DrainBudget::DEFAULT),
            live,
            now_ms: 0,
        };
        term.set_default_colors(foreground, background, None, &ANSI);
        term
    }

    /// Replaces the theme: the first 16 entries of `ansi` are used.
    pub fn set_default_colors(
        &mut self,
        foreground: [u8; 3],
        background: [u8; 3],
        cursor: Option<[u8; 3]>,
        ansi: &[[u8; 3]],
    ) {
        let mut table = ANSI.map(rgb);
        for (slot, c) in table.iter_mut().zip(ansi) {
            *slot = rgb(*c);
        }
        self.live.colours = DefaultColours {
            ansi: table,
            foreground: rgb(foreground),
            background: rgb(background),
            cursor: cursor.map(rgb),
        };
        self.engine.update_host(self.live).expect("host");
    }

    /// The cell size programs and Kitty placements are measured in.
    pub fn set_cell_size(&mut self, width: u32, height: u32) {
        self.live.cell_px = (width, height);
        self.engine.update_host(self.live).expect("host");
    }

    /// Parses `bytes` as the program's output, decoding images in place and refusing file reads
    /// as they are asked for, so the whole input is consumed.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        loop {
            let fed = self.engine.feed(rest, &mut self.fx);
            rest = &rest[fed.consumed..];
            let Some(id) = fed.suspended else { return };
            let request = self.fx.drain().find_map(|e| match e {
                Effect::Request(i, r) if i == id => Some(r),
                _ => None,
            });
            let answer = match request {
                Some(Request::Decode(job)) => Answer::Decode(decode::run(job)),
                _ => Answer::File(FileAnswer::Failed),
            };
            self.engine.answer(id, answer, &mut self.fx);
        }
    }

    /// Resizes the grid, reflowing as the engine does.
    pub fn resize(&mut self, rows: usize, cols: usize) -> Result<(), ResizeError> {
        let size = Size {
            rows: u16::try_from(rows).expect("rows fit u16"),
            cols: u16::try_from(cols).expect("cols fit u16"),
        };
        self.engine.resize(size, &mut self.fx).map(|_| ())
    }

    /// Scrolls the view by `lines`; negative is toward older rows.
    pub fn scroll_viewport_delta(&mut self, lines: i32) {
        self.engine.scroll_view(ViewScroll::Lines(lines));
    }

    /// Returns the view to the newest rows.
    pub fn scroll_viewport_bottom(&mut self) {
        self.engine.scroll_view(ViewScroll::Bottom);
    }

    /// Moves the capture clock forward by `ms`, as time passing between widget frames.
    pub fn advance_clock(&mut self, ms: u64) {
        self.now_ms += ms;
    }

    /// The engine, for calls this wrapper has no name for.
    pub fn engine(&mut self) -> &mut Engine {
        &mut self.engine
    }

    /// Captures into `snap` as the widget does each frame, so row generations advance.
    pub fn capture(&mut self, snap: &mut Snapshot) {
        let rows = self.engine.size().rows;
        let request = match self.engine.view_top() {
            ViewTop::At(anchor) => ViewRequest::at(anchor, rows),
            ViewTop::Follow => ViewRequest::follow(rows),
        };
        self.now_ms += 16;
        // The widget's animation timer: due frames are made current before the capture.
        self.engine.kitty_tick(self.now_ms);
        let report = snap
            .frame_mut()
            .begin(self.engine.frame_inputs(self.now_ms), request)
            .expect("capture")
            .complete();
        snap.finish(&report);
    }

    /// A fresh snapshot of the current screen.
    pub fn snapshot(&mut self) -> Snapshot {
        let mut snap = Snapshot::new();
        self.capture(&mut snap);
        snap
    }

    /// Feeds `bytes`, then captures into `snap`.
    pub fn refresh(&mut self, snap: &mut Snapshot, bytes: &[u8]) {
        self.feed(bytes);
        self.capture(snap);
    }
}

/// The colours of a fresh engine themed with `foreground` and `background`, a cursor colour of
/// `cursor`, for tests that need a `Colours` the renderer reads.
pub fn colours(
    foreground: [u8; 3],
    background: [u8; 3],
    cursor: Option<[u8; 3]>,
) -> tililix_engine::engine::Colours {
    let mut colours = Term::new(1, 1, (8, 16), foreground, background)
        .snapshot()
        .colors()
        .clone();
    colours.cursor = cursor.map(rgb);
    colours
}

/// Sets the search highlights on `snap` from screen-row spans, the way the widget turns the
/// engine's matches into per-row runs; `selected` draws over the plain ones.
pub fn highlight(snap: &mut Snapshot, matches: &[SelectionSpan], selected: Option<SelectionSpan>) {
    let last_col = snap.cols().saturating_sub(1);
    let wide_head = |row: usize, col: usize| {
        snap.screen()
            .row(row)
            .get(col)
            .is_some_and(|c| c.flags.contains(CellFlags::WIDE_CHAR))
    };
    let mut runs = Vec::new();
    let mut push = |span: &SelectionSpan, selected: bool| {
        let ((r0, c0), (r1, c1)) = *span;
        for row in r0..=r1 {
            runs.push(SearchRun {
                row,
                first: if row == r0 { c0 } else { 0 },
                last: if row == r1 {
                    // a run ending on a wide character's head covers its spacer too
                    if wide_head(row, c1) {
                        c1 + 1
                    } else {
                        c1
                    }
                } else {
                    last_col
                },
                selected,
            });
        }
    };
    matches.iter().for_each(|m| push(m, false));
    selected.iter().for_each(|m| push(m, true));
    snap.set_search_runs_for_test(runs);
}
