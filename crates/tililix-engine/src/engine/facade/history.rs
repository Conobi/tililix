//! Storage passthrough: maintenance, history events, snapshots, the view anchor, frame inputs and the
//! animation tick.

use super::graphics::slot;
use super::Engine;
use crate::engine::cursor;
use crate::engine::modes::Mode;
use crate::graphics::animation::tick::TickOutcome;
use crate::graphics::store::port::AnchorEvent;
use crate::input::MouseTracking;
use crate::readers::frame::{FrameInputs, FrameModes, SideState};
use crate::storage::batch::{MaintainBudget, MaintainReport, WorkRemaining};
use crate::storage::{
    AnchorState, ClearEpoch, EventFlags, HistorySnapshot, LineId, Notice, Pos, ScreenKey, ViewTop,
};

/// An anchor event with the screen it came from; an `Anchor` itself carries no screen id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenAnchorEvent {
    /// The screen whose storage reported it.
    pub screen: ScreenKey,
    /// The event.
    pub event: AnchorEvent,
}

/// How the host moves the view.
///
/// Relative moves (`Lines`, `Pages`) walk from the anchored line and need no row counts, so they
/// work at once on a history whose counts are still arriving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ViewScroll {
    /// Lines; negative is toward older rows.
    Lines(i32),
    /// Windows of the grid's height; negative is toward older rows.
    Pages(i32),
    /// The oldest stored row.
    Top,
    /// The newest rows (`Follow`).
    Bottom,
    /// An absolute row in `Viewport.offset` coordinates (a scrollbar drag), clamped to the last
    /// legal top row. While counts are estimated it lands on the line the estimate falls in.
    ToRow(u64),
    /// Puts `pos` this many rows below the view top (`context_rows` is clamped to the grid
    /// height). Exact; a `pos` pruned meanwhile lands on the oldest row.
    ToPos {
        /// The position to show.
        pos: Pos,
        /// Rows to leave above it.
        context_rows: u16,
    },
    /// Like `ToPos` for a search match: row `row_in_line` of `line`, counted from the line's
    /// first row across the stored pieces that continue it.
    ToLineRow {
        /// The line the match starts in.
        line: LineId,
        /// Rows from the line's first row.
        row_in_line: u32,
        /// Rows to leave above it.
        context_rows: u16,
    },
}

/// Result of a measured view scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScrolledBy {
    /// Where the view's top is now.
    pub top: ViewTop,
    /// Rows the view moved after clamping, negative toward history; 0 when nothing could move.
    pub rows_moved: i64,
    /// `rows_moved` is the true row distance; false when it came from estimated counts.
    pub rows_moved_exact: bool,
    /// A relative move stopped at its work limit before the rows asked for.
    pub stopped_early: bool,
}

impl Engine {
    /// The host's idle step (call on a 16 ms timer while [`work_remaining`](Self::work_remaining) is not
    /// empty): compresses, scans widths and sweeps within `budget`.
    pub fn maintain(&mut self, budget: MaintainBudget) -> MaintainReport {
        let report = self.m.screens.maintain(budget);
        // A call that skips the scan (a seal-only call) did not look at the widths: what an earlier
        // call left undone is still undone.
        self.m.work = if budget.width_scan_bytes == 0 && self.m.work.contains(WorkRemaining::WIDTHS)
        {
            report.work_remaining.with(WorkRemaining::WIDTHS)
        } else {
            report.work_remaining
        };
        report
    }

    /// What the last maintenance left undone.
    pub fn work_remaining(&self) -> WorkRemaining {
        self.m.work
    }

    /// Moves the history notices to `notices`, the anchor events of anchors the graphics do not own to
    /// `anchors`, and returns the flags. A dropped view anchor returns the view to `Follow`.
    pub fn take_history_events(
        &mut self,
        notices: &mut Vec<Notice>,
        anchors: &mut Vec<ScreenAnchorEvent>,
    ) -> EventFlags {
        let mut flags = EventFlags::default();
        for key in [ScreenKey::Primary, ScreenKey::Alternate] {
            let mut buf = std::mem::take(
                self.m
                    .anchor_scratch
                    .get_mut(slot(key))
                    .unwrap_or(&mut Vec::new()),
            );
            buf.clear();
            let screen = self.m.screens.get_mut(key);
            let got = screen.take_history_events(notices, &mut buf);
            flags.notices_overflowed |= got.notices_overflowed;
            self.m
                .graphics
                .route_anchor_events(key, &mut buf, self.m.screens.get_mut(key));
            if let ViewTop::At(view) = self.m.view {
                if key == ScreenKey::Primary && buf.iter().any(|e| e.anchor == view) {
                    let dropped = buf.iter().any(|e| {
                        e.anchor == view
                            && matches!(e.state, crate::storage::AnchorState::Dropped(_))
                    });
                    if dropped {
                        self.m.view = ViewTop::Follow;
                        buf.retain(|e| e.anchor != view);
                    }
                }
            }
            anchors.extend(
                buf.drain(..)
                    .map(|event| ScreenAnchorEvent { screen: key, event }),
            );
            if let Some(slot) = self.m.anchor_scratch.get_mut(slot(key)) {
                *slot = buf;
            }
        }
        flags
    }

    /// A snapshot of the primary screen's history; the alternate screen has none.
    pub fn history_snapshot(&mut self) -> HistorySnapshot {
        self.m.screens.get_mut(ScreenKey::Primary).history()
    }

    /// The primary screen's clear epoch (ED 3 and RIS bump it).
    pub fn clear_epoch_handle(&self) -> ClearEpoch {
        self.m.screens.get(ScreenKey::Primary).clear_epoch_handle()
    }

    /// Drops every unfinished chunked graphics transfer (a foreground change).
    pub fn drop_loads(&mut self) {
        self.m.graphics.abort_loads();
    }

    /// Sets each screen's graphics byte limit; 0 clears and disables.
    pub fn set_graphics_limit(&mut self, bytes: u64) {
        let m = &mut self.m;
        m.graphics.set_limit(bytes, &mut m.screens);
    }

    /// Where the view starts; `Follow` as soon as its anchor is dropped, before the host drains the events.
    pub fn view_top(&self) -> ViewTop {
        match self.m.view {
            ViewTop::At(a)
                if matches!(
                    self.m.screens.get(ScreenKey::Primary).anchor_pos(a),
                    AnchorState::Dropped(_)
                ) =>
            {
                ViewTop::Follow
            }
            view => view,
        }
    }

    /// Everything one frame capture reads, borrowed from the active screen.
    pub fn frame_inputs(&mut self, now_ms: u64) -> FrameInputs<'_> {
        let crate::engine::facade::Machine {
            term,
            screens,
            facts,
            graphics,
            mouse,
            ..
        } = &mut self.m;
        let key = term.active;
        let (screen, tables) = screens.split_active();
        let side = SideState {
            cursor: cursor::view(term),
            colours: &term.colours,
            modes: FrameModes {
                reverse_video: term.modes.get(Mode::ReverseColors),
                mouse_tracking: mouse.tracking != MouseTracking::None,
                alt_screen: key == ScreenKey::Alternate,
                sync_output: term.modes.get(Mode::SyncOutput),
            },
            cell_px: facts.cell_px,
        };
        let inputs = FrameInputs::new(screen, tables, side).with_now_ms(now_ms);
        match graphics.states.get_mut(slot(key)).and_then(Option::as_mut) {
            Some(state) => inputs.with_graphics(state),
            None => inputs,
        }
    }

    /// Advances the active screen's animations; a no-op outcome while graphics are off.
    pub fn kitty_tick(&mut self, now_ms: u64) -> TickOutcome {
        let key = self.m.term.active;
        self.m.graphics.tick(key, now_ms)
    }
}
