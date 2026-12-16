//! A screen of lines that scroll, anchors that drop and a cursor.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::graphics::store::port::{
    Anchor, AnchorError, AnchorEvent, AnchorPolicy, AnchorSink, AnchorState, DropReason, ScreenPort,
};
use crate::storage::{LineId, Pos, Region, ScrollReport, Size};

#[derive(Clone, Copy)]
struct Entry {
    pos: Pos,
    dropped: Option<DropReason>,
}

/// Row `r` of the live screen is line `top + r`. Without history a line below `top` is gone.
pub struct FakeScreen {
    size: Size,
    cell: (u32, u32),
    cursor: (u16, u16),
    top: u64,
    history: bool,
    anchors: BTreeMap<Anchor, Entry>,
    next_slot: u32,
    max_anchors: usize,
    failures: std::collections::VecDeque<AnchorError>,
    pub events: Vec<AnchorEvent>,
    pub index_calls: u32,
}

fn line(n: u64) -> LineId {
    LineId::ORIGIN.saturating_add(n)
}

fn number(l: LineId) -> u64 {
    l.get() - LineId::ORIGIN.get()
}

impl FakeScreen {
    pub fn new(rows: u16, cols: u16, cell: (u32, u32)) -> FakeScreen {
        FakeScreen {
            size: Size { rows, cols },
            cell,
            cursor: (0, 0),
            top: 0,
            history: true,
            anchors: BTreeMap::new(),
            next_slot: 0,
            max_anchors: 65_536,
            failures: std::collections::VecDeque::new(),
            events: Vec::new(),
            index_calls: 0,
        }
    }

    /// Rows that scroll off are pruned (their anchors drop).
    pub fn without_history(mut self) -> FakeScreen {
        self.history = false;
        self
    }

    pub fn with_max_anchors(mut self, n: usize) -> FakeScreen {
        self.max_anchors = n;
        self
    }

    pub fn set_cell_px(&mut self, cell: (u32, u32)) {
        self.cell = cell;
    }

    /// Queues one failure: each call makes one more `track`, in order, fail with `e`.
    pub fn fail_next_track(&mut self, e: AnchorError) {
        self.failures.push_back(e);
    }

    /// Anchors still registered, dropped ones included.
    pub fn tracked(&self) -> usize {
        self.anchors.len()
    }

    pub fn take_events(&mut self) -> Vec<AnchorEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn scroll_up(&mut self, n: u64) {
        self.top += n;
        if !self.history {
            self.drop_below_top(DropReason::Pruned);
        }
    }

    /// ED 3.
    pub fn erase_scrollback(&mut self) {
        self.drop_below_top(DropReason::Cleared);
    }

    fn drop_below_top(&mut self, reason: DropReason) {
        let top = self.top;
        for (anchor, entry) in &mut self.anchors {
            if entry.dropped.is_none() && number(entry.pos.line) < top {
                entry.dropped = Some(reason);
                self.events.push(AnchorEvent {
                    anchor: *anchor,
                    state: AnchorState::Dropped(reason),
                });
            }
        }
    }
}

impl AnchorSink for FakeScreen {
    fn untrack(&mut self, a: Anchor) {
        self.anchors.remove(&a);
    }
}

impl ScreenPort for FakeScreen {
    fn size(&self) -> Size {
        self.size
    }

    fn cell_px(&self) -> (u32, u32) {
        self.cell
    }

    fn cursor(&self) -> (u16, u16) {
        self.cursor
    }

    fn cursor_pos(&self) -> Pos {
        Pos {
            line: line(self.top + u64::from(self.cursor.0)),
            off: u32::from(self.cursor.1),
        }
    }

    fn set_cursor(&mut self, row: u16, col: u16) {
        self.cursor = (row, col);
    }

    fn region(&self) -> Region {
        Region::full(self.size)
    }

    fn index(&mut self) -> ScrollReport {
        self.index_calls += 1;
        if self.cursor.0 + 1 < self.size.rows {
            self.cursor.0 += 1;
        } else {
            self.scroll_up(1);
        }
        ScrollReport {
            into_history: 0,
            region: Region::full(self.size),
            delta: -1,
            live_epoch_bumped: false,
        }
    }

    fn track(&mut self, pos: Pos, _policy: AnchorPolicy) -> Result<Anchor, AnchorError> {
        if let Some(e) = self.failures.pop_front() {
            return Err(e);
        }
        let floor = if self.history { 0 } else { self.top };
        if number(pos.line) < floor {
            return Err(AnchorError::AlreadyPruned);
        }
        if self.anchors.len() >= self.max_anchors {
            return Err(AnchorError::Full);
        }
        self.next_slot += 1;
        let anchor = Anchor::new(self.next_slot, 1);
        self.anchors.insert(anchor, Entry { pos, dropped: None });
        Ok(anchor)
    }

    fn anchor_pos(&mut self, a: Anchor) -> AnchorState {
        match self.anchors.get(&a) {
            None => AnchorState::Dropped(DropReason::Stale),
            Some(Entry {
                dropped: Some(r), ..
            }) => AnchorState::Dropped(*r),
            Some(e) => AnchorState::At(e.pos),
        }
    }

    fn retarget(&mut self, a: Anchor, pos: Pos) {
        if let Some(e) = self.anchors.get_mut(&a) {
            e.pos = pos;
        }
    }

    fn rows_above_live(&mut self, a: Anchor) -> Option<u32> {
        let entry = self.anchors.get(&a).filter(|e| e.dropped.is_none())?;
        Some(u32::try_from(self.top.saturating_sub(number(entry.pos.line))).unwrap_or(u32::MAX))
    }
    fn anchors_in_rows(&mut self, rows: Range<u16>) -> Vec<(Anchor, Pos)> {
        let (lo, hi) = (
            self.top + u64::from(rows.start),
            self.top + u64::from(rows.end),
        );
        let mut out: Vec<(Anchor, Pos)> = self
            .anchors
            .iter()
            .filter(|(_, e)| e.dropped.is_none() && (lo..hi).contains(&number(e.pos.line)))
            .map(|(a, e)| (*a, e.pos))
            .collect();
        out.sort_by_key(|(_, pos)| *pos);
        out
    }

    fn pos_of_cell(&mut self, row: u16, col: u16) -> Pos {
        Pos {
            line: line(self.top + u64::from(row)),
            off: u32::from(col),
        }
    }
}
