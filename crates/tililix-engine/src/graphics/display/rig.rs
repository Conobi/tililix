//! Test support: a screen port with scroll margins. Hidden from the docs; a lint island fed
//! only by tests.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    missing_docs
)]

use std::collections::BTreeMap;
use std::ops::Range;

use crate::graphics::store::port::{
    Anchor, AnchorError, AnchorPolicy, AnchorSink, AnchorState, DropReason, ScreenPort,
};
use crate::storage::{LineId, Pos, Region, ScrollReport, Size};

const BIAS: i64 = 1_000_000;

/// Anchors are stored as `(row, col)`; rows above 0 are history. A region scroll drags the
/// anchors on the region rows (clamped to the region), which is what the hooks must undo.
pub struct MarginScreen {
    size: Size,
    cell: (u32, u32),
    cursor: (u16, u16),
    region: Region,
    bias: i64,
    anchors: BTreeMap<Anchor, (i32, u16)>,
    next_slot: u32,
    pub index_calls: u32,
    pub region_scrolls: u32,
}

impl MarginScreen {
    pub fn new(rows: u16, cols: u16, cell: (u32, u32)) -> MarginScreen {
        let size = Size { rows, cols };
        MarginScreen {
            size,
            cell,
            cursor: (0, 0),
            region: Region::full(size),
            bias: BIAS,
            anchors: BTreeMap::new(),
            next_slot: 0,
            index_calls: 0,
            region_scrolls: 0,
        }
    }
    pub fn set_region(&mut self, region: Region) {
        self.region = region;
    }
    pub fn row_col(&self, a: Anchor) -> Option<(i32, u16)> {
        self.anchors.get(&a).copied()
    }
    /// Scrolls the whole screen: every anchor moves by `delta`, history included.
    pub fn scroll_all(&mut self, delta: i32) {
        for v in self.anchors.values_mut() {
            v.0 += delta;
        }
    }
    /// Scrolls the region the way storage does for the hooks to correct.
    pub fn scroll_region(&mut self, delta: i32) {
        self.region_scrolls += 1;
        let r = self.region;
        for v in self.anchors.values_mut() {
            if v.0 >= i32::from(r.top) && v.0 <= i32::from(r.bottom) {
                v.0 = (v.0 + delta).clamp(i32::from(r.top), i32::from(r.bottom));
            }
        }
    }
    /// Renumbers every line: a `Pos` taken before is now stale.
    pub fn renumber(&mut self, by: i64) {
        self.bias += by;
    }
    fn line(&self, row: i32) -> LineId {
        LineId::ORIGIN.saturating_add(u64::try_from(self.bias + i64::from(row)).unwrap())
    }
    fn pos(&self, row: i32, col: u16) -> Pos {
        Pos {
            line: self.line(row),
            off: u32::from(col),
        }
    }
}

impl AnchorSink for MarginScreen {
    fn untrack(&mut self, a: Anchor) {
        self.anchors.remove(&a);
    }
}

impl ScreenPort for MarginScreen {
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
        self.pos(i32::from(self.cursor.0), self.cursor.1)
    }
    fn set_cursor(&mut self, row: u16, col: u16) {
        self.cursor = (row, col);
    }
    fn region(&self) -> Region {
        self.region
    }
    fn index(&mut self) -> ScrollReport {
        self.index_calls += 1;
        let r = self.region;
        let scrolls = self.cursor.0 == r.bottom && (r.left..=r.right).contains(&self.cursor.1);
        if scrolls {
            if r == Region::full(self.size) {
                self.scroll_all(-1);
                self.region_scrolls += 1;
            } else {
                self.scroll_region(-1);
            }
        } else if self.cursor.0 + 1 < self.size.rows {
            self.cursor.0 += 1;
        }
        ScrollReport {
            into_history: 0,
            region: r,
            delta: if scrolls { -1 } else { 0 },
            live_epoch_bumped: false,
        }
    }
    fn track(&mut self, pos: Pos, _policy: AnchorPolicy) -> Result<Anchor, AnchorError> {
        let row = i32::try_from(
            i64::try_from(pos.line.get()).unwrap()
                - i64::try_from(LineId::ORIGIN.get()).unwrap()
                - self.bias,
        )
        .unwrap();
        self.next_slot += 1;
        let a = Anchor::new(self.next_slot, 1);
        self.anchors
            .insert(a, (row, u16::try_from(pos.off).unwrap()));
        Ok(a)
    }
    fn anchor_pos(&mut self, a: Anchor) -> AnchorState {
        match self.anchors.get(&a) {
            Some(&(row, col)) => AnchorState::At(self.pos(row, col)),
            None => AnchorState::Dropped(DropReason::Stale),
        }
    }
    fn retarget(&mut self, a: Anchor, pos: Pos) {
        let row = i32::try_from(
            i64::try_from(pos.line.get()).unwrap()
                - i64::try_from(LineId::ORIGIN.get()).unwrap()
                - self.bias,
        )
        .unwrap();
        if let Some(v) = self.anchors.get_mut(&a) {
            *v = (row, u16::try_from(pos.off).unwrap());
        }
    }
    fn rows_above_live(&mut self, a: Anchor) -> Option<u32> {
        let (row, _) = self.anchors.get(&a)?;
        Some(u32::try_from(-i64::from(*row)).unwrap_or(0))
    }
    fn anchors_in_rows(&mut self, rows: Range<u16>) -> Vec<(Anchor, Pos)> {
        let mut out: Vec<(Anchor, Pos)> = self
            .anchors
            .iter()
            .filter(|(_, v)| v.0 >= i32::from(rows.start) && v.0 < i32::from(rows.end))
            .map(|(a, v)| (*a, self.pos(v.0, v.1)))
            .collect();
        out.sort_by_key(|(_, p)| *p);
        out
    }
    fn pos_of_cell(&mut self, row: u16, col: u16) -> Pos {
        self.pos(i32::from(row), col)
    }
}
