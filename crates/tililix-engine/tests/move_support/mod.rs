//! An engine with small sealed blocks and a frame, for the tests of the view moves.
#![allow(dead_code, clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use std::num::NonZeroU64;

use tililix_engine::effects::{DrainBudget, Effects};
use tililix_engine::engine::{Engine, EngineConfig};
use tililix_engine::readers::frame::{Frame, ViewRequest};
use tililix_engine::readers::view::Viewport;
use tililix_engine::storage::batch::MaintainBudget;
use tililix_engine::storage::{
    AnchorState, FreezeLimits, HistorySnapshot, Pos, ScreenKey, Size, ViewTop, WidthStep,
};

/// Idle maintenance that seals and compresses but never scans widths, so counts stay inexact.
pub const NO_SCAN: MaintainBudget = MaintainBudget {
    width_scan_bytes: 0,
    ..MaintainBudget::IDLE
};

pub struct R {
    pub e: Engine,
    pub fx: Effects,
    pub rows: u16,
    pub cols: u16,
    pub frame: Frame,
}

impl R {
    /// An engine whose blocks seal every `seal` lines.
    pub fn new(rows: u16, cols: u16, seal: usize) -> R {
        let mut e = Engine::with_config(EngineConfig::new(Size { rows, cols }, NonZeroU64::MIN))
            .expect("engine");
        let f = e.screens_mut().get_mut(ScreenKey::Primary).frozen_mut();
        let limits = FreezeLimits {
            seal_lines: seal,
            compress_at_seal: false,
            ..*f.limits()
        };
        f.set_limits(limits);
        R {
            e,
            fx: Effects::new(DrainBudget::DEFAULT),
            rows,
            cols,
            frame: Frame::new(),
        }
    }

    pub fn feed_lines<S: AsRef<str>>(&mut self, lines: &[S]) {
        for l in lines {
            self.e.feed(l.as_ref().as_bytes(), &mut self.fx);
            self.e.feed(b"\r\n", &mut self.fx);
        }
    }

    /// Runs maintenance until the rows are frozen and sealed, without scanning widths.
    pub fn seal(&mut self) {
        for _ in 0..10_000 {
            self.e.maintain(NO_SCAN);
            if self.e.work_remaining().is_empty() {
                return;
            }
        }
        panic!("maintenance did not finish");
    }

    pub fn snapshot(&mut self) -> HistorySnapshot {
        self.e.history_snapshot()
    }

    /// Scans every sealed block at `width`.
    pub fn count_everything(&mut self, width: u16) {
        let snap = self.snapshot();
        for _ in 0..1_000_000 {
            let p = snap.advance_widths(
                width,
                WidthStep {
                    max_scan_bytes: 1 << 20,
                },
            );
            if p.blocks_done == p.blocks_total {
                return;
            }
        }
        panic!("the scan did not finish");
    }

    /// One scan step; true when every block is counted.
    pub fn count_step(&mut self, width: u16, bytes: usize) -> bool {
        let snap = self.snapshot();
        let p = snap.advance_widths(
            width,
            WidthStep {
                max_scan_bytes: bytes,
            },
        );
        p.blocks_done == p.blocks_total
    }

    /// Where the view's top is, `None` for `Follow`.
    pub fn pos(&self) -> Option<Pos> {
        match self.e.view_top() {
            ViewTop::Follow => None,
            ViewTop::At(a) => match self.e.screens().get(ScreenKey::Primary).anchor_pos(a) {
                AnchorState::At(p) | AnchorState::Clamped(p) => Some(p),
                AnchorState::Dropped(_) => None,
            },
        }
    }

    /// Captures the frame at the view and returns its scrollbar numbers.
    pub fn viewport(&mut self) -> Viewport {
        let rows = self.e.size().rows;
        let req = match self.e.view_top() {
            ViewTop::Follow => ViewRequest::follow(rows),
            ViewTop::At(a) => ViewRequest::at(a, rows),
        };
        for _ in 0..64 {
            let report = self
                .frame
                .begin(self.e.frame_inputs(0), req)
                .expect("begin")
                .complete();
            if !report.needs_retry {
                break;
            }
        }
        self.frame.viewport()
    }

    /// The text of every row of the last capture.
    pub fn text(&self) -> Vec<String> {
        (0..self.frame.rows())
            .map(|r| {
                let mut s = String::new();
                for cell in self.frame.row(r).cells() {
                    match (cell.scalar(), cell.cluster_index()) {
                        (Some(ch), _) => s.push(ch),
                        (None, Some(_)) => s.push_str(self.frame.cluster(r, cell)),
                        _ => s.push(' '),
                    }
                }
                s.trim_end().to_owned()
            })
            .collect()
    }
}

/// Pieces that make lines of narrow, wide, combining and emoji text.
pub const PIECES: [&str; 10] = [
    "a",
    "bc",
    " ",
    "~",
    "\u{e9}",
    "\u{436}",
    "e\u{301}",
    "\u{4e2d}",
    "\u{1f642}",
    "xyz",
];

/// A line built from `parts` (indexes into `PIECES`), each repeated `reps` times.
pub fn text_of(parts: &[usize], reps: usize) -> String {
    parts
        .iter()
        .map(|&p| PIECES[p % PIECES.len()].repeat(1 + reps % 7))
        .collect()
}
