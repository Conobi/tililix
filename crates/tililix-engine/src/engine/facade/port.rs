//! The one real [`ScreenPort`]: a screen, plus (for the active screen) the terminal state and tables a
//! cursor index needs.

use std::ops::Range;

use crate::engine::cursor::{self, IndexKind};
use crate::engine::scroll::{index_step, Ctx, NoGraphics};
use crate::engine::state::Term;
use crate::graphics::store::port::{
    Anchor, AnchorError, AnchorPolicy, AnchorSink, AnchorState, ScreenPort,
};
use crate::storage::{LineId, Pos, Region, Screen, ScrollReport, Size, Tables};

/// What only the active screen has: the terminal state and the tables a cursor index needs.
pub(crate) struct TermSide<'a> {
    term: &'a mut Term,
    tables: &'a mut Tables,
}

/// A screen as graphics sees it, in two forms: over the terminal (APC streams, the cursor plan) or term-less
/// (region hooks, evictors, anchor routing), which has no cursor.
pub(crate) struct TermPort<'a> {
    screen: &'a mut Screen,
    cell_px: (u32, u32),
    region: Region,
    side: Option<TermSide<'a>>,
    /// Calls that need a cursor on a port that has none; a test pins it at 0 for every hook path.
    pub(crate) unreachable: u32,
}

impl<'a> TermPort<'a> {
    /// The port of the active screen, with its terminal state.
    pub(crate) fn over(
        term: &'a mut Term,
        screen: &'a mut Screen,
        tables: &'a mut Tables,
        cell_px: (u32, u32),
    ) -> TermPort<'a> {
        let region = term.region;
        TermPort {
            screen,
            cell_px,
            region,
            side: Some(TermSide { term, tables }),
            unreachable: 0,
        }
    }

    /// A port with no cursor: reads of it answer the origin, writes count in `unreachable`.
    pub(crate) fn rows(
        screen: &'a mut Screen,
        cell_px: (u32, u32),
        region: Region,
    ) -> TermPort<'a> {
        TermPort {
            screen,
            cell_px,
            region,
            side: None,
            unreachable: 0,
        }
    }

    fn bump(&mut self) {
        self.unreachable = self.unreachable.saturating_add(1);
    }
}

impl AnchorSink for TermPort<'_> {
    fn untrack(&mut self, a: Anchor) {
        let _ = self.screen.untrack(a);
    }
}

impl ScreenPort for TermPort<'_> {
    fn size(&self) -> Size {
        self.screen.size()
    }

    fn cell_px(&self) -> (u32, u32) {
        self.cell_px
    }

    fn cursor(&self) -> (u16, u16) {
        self.side.as_ref().map_or((0, 0), |s| {
            let c = s.term.screen_state().cursor;
            (c.row, c.col)
        })
    }

    fn cursor_pos(&self) -> Pos {
        let (row, col) = self.cursor();
        self.screen.pos_of_cell(row, col).unwrap_or(Pos {
            line: LineId::ORIGIN,
            off: 0,
        })
    }

    fn set_cursor(&mut self, row: u16, col: u16) {
        match self.side.as_mut() {
            Some(side) => cursor::set(side.term, row, col),
            None => self.bump(),
        }
    }

    fn region(&self) -> Region {
        self.region
    }

    fn index(&mut self) -> ScrollReport {
        let region = self.region;
        let Some(side) = self.side.as_mut() else {
            self.bump();
            return ScrollReport {
                into_history: 0,
                region,
                delta: 0,
                live_epoch_bumped: false,
            };
        };
        let c = side.term.screen_state().cursor;
        let scrolls = c.row == region.bottom && (region.left..=region.right).contains(&c.col);
        let mut cx = Ctx {
            term: &mut *side.term,
            screen: &mut *self.screen,
            tables: &mut *side.tables,
            hook: &mut NoGraphics,
        };
        index_step(&mut cx, IndexKind::Index);
        ScrollReport {
            into_history: 0,
            region,
            delta: if scrolls { -1 } else { 0 },
            live_epoch_bumped: false,
        }
    }

    fn track(&mut self, pos: Pos, policy: AnchorPolicy) -> Result<Anchor, AnchorError> {
        self.screen.track(pos, policy)
    }

    fn anchor_pos(&mut self, a: Anchor) -> AnchorState {
        self.screen.anchor_pos(a)
    }

    fn retarget(&mut self, a: Anchor, pos: Pos) {
        let _ = self.screen.retarget(a, pos);
    }

    fn anchors_in_rows(&mut self, rows: Range<u16>) -> Vec<(Anchor, Pos)> {
        let mut out = Vec::new();
        self.screen.anchors_in_rows(rows, &mut out);
        out
    }

    fn rows_above_live(&mut self, a: Anchor) -> Option<u32> {
        self.screen.rows_above_live(a)
    }

    fn pos_of_cell(&mut self, row: u16, col: u16) -> Pos {
        match self.screen.pos_of_cell(row, col) {
            Some(pos) => pos,
            None => {
                self.bump();
                Pos {
                    line: LineId::ORIGIN,
                    off: 0,
                }
            }
        }
    }
}
