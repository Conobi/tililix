//! An engine-level rig for the search readers: a real `Engine`, a frame, a block cache, and the
//! helpers that turn "line n" into ids, rows and views.
#![allow(dead_code, clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use std::collections::BTreeMap;
use std::num::NonZeroU64;

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, EngineConfig, ViewScroll};
use tililix_engine::readers::frame::{CaptureReport, Frame, ViewRequest};
use tililix_engine::readers::search::{
    FeedLimits, FeedStep, HistoryFeed, LineMarks, MarkResolver, ResolveLimits,
};
use tililix_engine::storage::{
    BlockCache, ClearEpoch, FreezeLimits, HistoryBudget, LineId, ScreenKey, Size, ViewTop,
    WidthStep, DEFAULT_CACHE_BYTES,
};

/// Lines per sealed block: small, so a few hundred lines make many blocks.
pub const SEAL_LINES: usize = 8;

pub struct ERig {
    pub engine: Engine,
    pub fx: Effects,
    pub frame: Frame,
    pub cache: BlockCache,
    /// The number the next numbered line gets.
    pub next: usize,
}

impl ERig {
    /// An empty engine of `rows` x `cols` with small raw blocks and history on.
    pub fn new(rows: u16, cols: u16) -> ERig {
        let cfg = EngineConfig::new(Size { rows, cols }, NonZeroU64::MIN);
        let mut engine = Engine::with_config(cfg).expect("engine");
        let screen = engine.screens_mut().get_mut(ScreenKey::Primary);
        let l = FreezeLimits {
            seal_lines: SEAL_LINES,
            compress_at_seal: false,
            batch_rows: 4,
            ..*screen.frozen().limits()
        };
        screen.frozen_mut().set_limits(l);
        ERig {
            engine,
            fx: Effects::new(DrainBudget::DEFAULT),
            frame: Frame::new(),
            cache: BlockCache::new(DEFAULT_CACHE_BYTES),
            next: 0,
        }
    }

    /// `n` lines `line 000`, `line 001`, ... sealed as far as they can be.
    pub fn numbered_lines(rows: u16, cols: u16, n: usize) -> ERig {
        ERig::numbered_lines_ending(rows, cols, n, "")
    }

    /// Like `numbered_lines`, each line ending in `tail` (a wide character makes the history need the
    /// width scan: a line with no wide cell is counted from its cells).
    pub fn numbered_lines_ending(rows: u16, cols: u16, n: usize, tail: &str) -> ERig {
        let mut v = ERig::new(rows, cols);
        for _ in 0..n {
            let i = v.next;
            v.next += 1;
            v.feed(format!("line {i:03}{tail}\r\n").as_bytes());
        }
        v.settle();
        v.capture();
        v
    }

    /// `n` copies of `text`, one per line, sealed as far as they can be.
    pub fn repeated_lines(rows: u16, cols: u16, n: usize, text: &str) -> ERig {
        let mut v = ERig::new(rows, cols);
        for _ in 0..n {
            v.feed(format!("{text}\r\n").as_bytes());
        }
        v.settle();
        v.capture();
        v
    }

    /// `n` more numbered lines (the numbering continues).
    pub fn push_lines(&mut self, n: usize) {
        for _ in 0..n {
            let i = self.next;
            self.next += 1;
            self.feed(format!("line {i:03}\r\n").as_bytes());
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.engine.feed(bytes, &mut self.fx);
    }

    /// Seals every closed line and scans every block's rows at the current width.
    pub fn settle(&mut self) {
        self.engine.screens_mut().settle();
        self.scan_widths();
    }

    /// Scans every sealed block's rows at the current width, as the host's idle step does, so a
    /// view scroll can count the history.
    pub fn scan_widths(&mut self) {
        let width = self.engine.size().cols;
        self.scan_widths_at(width);
    }

    /// [`scan_widths`](Self::scan_widths) at another width, for readers that ask at one.
    pub fn scan_widths_at(&mut self, width: u16) {
        let screen = self.engine.screens_mut().get_mut(ScreenKey::Primary);
        for _ in 0..200_000 {
            let p = screen.advance_widths(
                width,
                WidthStep {
                    max_scan_bytes: 1 << 20,
                },
            );
            if p.blocks_done == p.blocks_total {
                return;
            }
        }
        panic!("the width scan did not finish");
    }

    /// Corrupts sealed block `i` (a test seam) and seals a few more lines so the next snapshot
    /// reads the bad block. Does not scan widths: a corrupt block cannot be scanned.
    pub fn corrupt_block(&mut self, i: usize) {
        self.engine
            .screens_mut()
            .get_mut(ScreenKey::Primary)
            .frozen_mut()
            .debug_corrupt_block(i);
        self.push_lines(16);
        self.engine.screens_mut().settle();
    }

    /// Keeps at most `lines` lines of history.
    pub fn budget_lines(&mut self, lines: u64) {
        let b = HistoryBudget::new(Some(lines), 1 << 30, 1 << 20).expect("a budget");
        self.engine
            .screens_mut()
            .get_mut(ScreenKey::Primary)
            .set_history_budget(b);
    }

    /// Captures the frame at the engine's current view.
    pub fn capture(&mut self) -> CaptureReport {
        let rows = self.engine.size().rows;
        let req = match self.engine.view_top() {
            ViewTop::At(a) => ViewRequest::at(a, rows),
            _ => ViewRequest::follow(rows),
        };
        let mut frame = std::mem::take(&mut self.frame);
        let report = frame
            .begin(self.engine.frame_inputs(0), req)
            .expect("begin")
            .complete();
        self.frame = frame;
        report
    }

    /// Scrolls the view so line `n` (counted from the oldest kept line, one row per line) is the
    /// top row, and captures.
    pub fn scroll_to_line(&mut self, n: usize) {
        self.engine.scroll_view(ViewScroll::Top);
        let by = i32::try_from(n).expect("a small line number");
        self.engine.scroll_view(ViewScroll::Lines(by));
        self.capture();
    }

    pub fn first_line(&mut self) -> LineId {
        self.engine
            .screens()
            .get(ScreenKey::Primary)
            .history_state()
            .first_line
    }

    /// The id of the `n`th kept line (0 = the oldest).
    pub fn line_id(&mut self, n: usize) -> LineId {
        self.first_line()
            .saturating_add(u64::try_from(n).expect("a small number"))
    }

    /// The frame row whose first cell starts line `n`.
    pub fn row_of_line(&mut self, n: usize) -> usize {
        let id = self.line_id(n);
        (0..self.frame.rows())
            .find(|&r| {
                self.frame
                    .row(r)
                    .key()
                    .is_some_and(|k| k.line == id && k.start == 0)
            })
            .expect("the line is in the frame")
    }

    /// The clear epoch handle and the count it has now.
    pub fn epoch(&self) -> (ClearEpoch, u64) {
        let e = self.engine.clear_epoch_handle();
        let seen = e.current();
        (e, seen)
    }

    /// A resolver over the current frame; the clear count is read now.
    pub fn resolver(
        &mut self,
        marks: Vec<LineMarks>,
        selected: Option<(LineId, u32)>,
        limits: ResolveLimits,
    ) -> MarkResolver {
        let (epoch, seen) = self.epoch();
        MarkResolver::new(
            self.frame.generation(),
            self.frame.viewport().base,
            epoch,
            seen,
            marks,
            selected,
            limits,
        )
    }

    /// The distinct lines the frame shows, in order.
    pub fn visible_lines(&self) -> Vec<LineId> {
        let mut out: Vec<LineId> = Vec::new();
        for r in 0..self.frame.rows() {
            if let Some(k) = self.frame.row(r).key() {
                if out.last() != Some(&k.line) {
                    out.push(k.line);
                }
            }
        }
        out
    }
}

/// An engine of `rows` x `width` holding `n` numbered lines, the last few unsealed.
pub fn engine_with_numbered_lines(rows: u16, width: u16, n: usize) -> Engine {
    let mut v = ERig::new(rows, width);
    v.push_lines(n.saturating_sub(5));
    v.settle();
    v.push_lines(5);
    v.engine
}

/// An engine whose history budget has already pruned its oldest lines.
pub fn engine_with_prune(rows: u16, width: u16) -> Engine {
    let mut v = ERig::new(rows, width);
    v.budget_lines(50);
    v.push_lines(400);
    v.settle();
    v.engine
}

/// An id below the kept history of `engine_with_prune`'s engine.
pub fn pruned_line_id(e: &Engine) -> LineId {
    let first = e
        .screens()
        .get(ScreenKey::Primary)
        .history_state()
        .first_line;
    LineId::ORIGIN.saturating_add(first.get().saturating_sub(LineId::ORIGIN.get()) / 2)
}

/// Every line id from the oldest kept one to the last stored one.
pub fn all_line_ids(e: &mut Engine) -> Vec<LineId> {
    let st = e.screens().get(ScreenKey::Primary).history_state();
    let (first, end) = (st.first_line.get(), st.frozen_end.get());
    (first..end)
        .map(|raw| LineId::ORIGIN.saturating_add(raw.saturating_sub(LineId::ORIGIN.get())))
        .collect()
}

/// The first row (counted from the oldest kept line) of every line, found by walking the view
/// from the top down in pages and reading each frame row's key. Keyed by the raw line id.
pub fn brute_force_rows(e: &mut Engine) -> BTreeMap<u64, u64> {
    let placeholder = EngineConfig::new(Size { rows: 1, cols: 1 }, NonZeroU64::MIN);
    let mut v = ERig {
        engine: std::mem::replace(e, Engine::with_config(placeholder).expect("placeholder")),
        fx: Effects::new(DrainBudget::DEFAULT),
        frame: Frame::new(),
        cache: BlockCache::new(DEFAULT_CACHE_BYTES),
        next: 0,
    };
    let mut rows = BTreeMap::new();
    v.scan_widths();
    v.engine.scroll_view(ViewScroll::Top);
    for _ in 0..1_000_000 {
        v.capture();
        let offset = v.frame.viewport().offset;
        for r in 0..v.frame.rows() {
            if let Some(k) = v.frame.row(r).key() {
                if k.start == 0 {
                    rows.entry(k.line.get()).or_insert(offset + r as u64);
                }
            }
        }
        if v.engine.scroll_view_by(ViewScroll::Pages(1)).rows_moved == 0 {
            break;
        }
    }
    v.engine.scroll_view(ViewScroll::Bottom);
    *e = v.engine;
    rows
}

/// [`brute_force_rows`] for one line.
pub fn brute_force_row(e: &mut Engine, line: LineId) -> u64 {
    *brute_force_rows(e)
        .get(&line.get())
        .expect("the line is somewhere in the view")
}

/// Drives a [`HistoryFeed`] from the oldest line to the end of the sealed history, dropping the
/// events; `on_event` runs at each one (a hook to sample the heap while the feed holds a line).
pub fn run_feed_to_the_end(
    v: &mut ERig,
    limits: FeedLimits,
    on_start: &mut dyn FnMut(),
    on_event: &mut dyn FnMut(),
) {
    let (epoch, seen) = v.epoch();
    let first = v.engine.history_snapshot().first_line();
    let mut feed = HistoryFeed::new(epoch, seen, first, limits);
    let mut cache = BlockCache::new(DEFAULT_CACHE_BYTES);
    // one snapshot for the whole walk: what is measured is the feed's own memory
    let hs = v.engine.history_snapshot();
    on_start();
    for _ in 0..10_000_000 {
        match feed.step(&hs, &mut cache, &mut |_| on_event()) {
            FeedStep::More => {}
            FeedStep::Done => return,
            FeedStep::Restart(r) => panic!("restart {r:?}"),
        }
    }
    panic!("the feed never ended");
}
