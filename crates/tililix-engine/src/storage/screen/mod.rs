//! One screen: a grid, the rows that scrolled off it, and the numbering of its live lines.

mod freeze;
mod history;
pub(crate) mod live;
mod pending;
mod scroll;
mod set;

use crate::storage::codec::Lz4Safe;
use crate::storage::freeze::{FreezeLimits, Frozen};
use crate::storage::grid::{
    Grid, LiveRow, Region, Row, Size, SizeError, Stats, DEFAULT_PENDING_BYTES,
};
use crate::storage::history::{HistoryBudget, HistoryMode};
use crate::storage::ids::{Gen, LineId};
use crate::storage::notice::NoticeQueue;
use crate::storage::screen_key::ScreenKey;
use crate::storage::tables::Marks;
use crate::sync::Arc;
use live::LiveLines;
use pending::{row_bytes, PendingRing};
pub use set::ScreenSet;

/// What one scroll, insert or delete did, for the host and the anchors.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScrollReport {
    /// Rows that went to the pending ring (history); 0 for anything but an eligible scroll up.
    pub into_history: u16,
    /// The region used, clamped to the grid.
    pub region: Region,
    /// Rows moved: negative up, positive down, saturated.
    pub delta: i16,
    /// Whether live line ids were renumbered (a `Pos` taken before is stale).
    pub live_epoch_bumped: bool,
}

/// A grid plus its pending ring and live line accounting. The primary screen keeps history
/// (when switched on); the alternate never does.
pub struct Screen {
    pub(crate) key: ScreenKey,
    pub(crate) grid: Grid,
    pub(crate) pending: PendingRing,
    pub(crate) lines: LiveLines,
    pub(crate) history: bool,
    pub(crate) layout_gen: u64,
    pub(crate) departed: Vec<u16>,
    leaving: Vec<(u16, Row)>,
    max_pending_bytes: u64,
    pub(crate) mode: HistoryMode,
    pub(crate) notices: NoticeQueue,
    pub(crate) frozen: Frozen,
    pub(crate) anchors: crate::storage::anchor::Registry,
    /// Uids of the rows a scroll discarded, awaiting `anchors_leave`.
    pub(crate) anchor_leaving: Vec<crate::storage::ids::RowUid>,
    /// Row counts of the newest closed lines, kept for `rows_above_live`.
    pub(crate) above: std::cell::RefCell<Option<crate::storage::anchor::TailRows>>,
    /// Times `above` was rebuilt.
    pub(crate) above_builds: std::cell::Cell<u64>,
}

impl Screen {
    /// A blank screen; history starts on for the primary and is never available on the alternate.
    ///
    /// Its freeze palette hashes with a fixed key until a [`ScreenSet`] keys it from its tables' secret
    /// seed, so a standalone screen is for trusted data (tests, tools).
    pub fn new(key: ScreenKey, size: Size) -> Result<Screen, SizeError> {
        let mut grid = Grid::new(size)?;
        grid.tune_spare(DEFAULT_PENDING_BYTES);
        Ok(Screen {
            key,
            grid,
            pending: PendingRing::default(),
            lines: LiveLines::START,
            history: key == ScreenKey::Primary,
            layout_gen: 0,
            departed: Vec::new(),
            leaving: Vec::new(),
            max_pending_bytes: DEFAULT_PENDING_BYTES,
            mode: if key == ScreenKey::Primary {
                HistoryMode::On(HistoryBudget::default())
            } else {
                HistoryMode::Off
            },
            notices: NoticeQueue::default(),
            frozen: Frozen::new(LineId::ORIGIN, FreezeLimits::default(), Arc::new(Lz4Safe)),
            anchors: crate::storage::anchor::Registry::default(),
            anchor_leaving: Vec::new(),
            above: std::cell::RefCell::new(None),
            above_builds: std::cell::Cell::new(0),
        })
    }

    /// Hands the screen the live tables' palette key; called once, before the first write.
    pub(crate) fn set_core_key(&mut self, key: crate::storage::style::CoreKey) {
        self.frozen.set_core_key(key);
    }

    /// Which screen this is.
    pub fn key(&self) -> ScreenKey {
        self.key
    }

    /// Rows and columns.
    pub fn size(&self) -> Size {
        self.grid.size()
    }

    /// The live grid.
    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    /// The live grid, for the writers. Every mutation stamps the row it touches.
    pub fn grid_mut(&mut self) -> &mut Grid {
        &mut self.grid
    }

    /// Whether rows scrolled off the top are kept.
    pub fn history_enabled(&self) -> bool {
        self.history
    }

    /// Switches history on or off; the alternate screen stays off. `on` keeps the current budget.
    pub fn set_history(&mut self, on: bool) {
        let budget = match self.mode {
            HistoryMode::On(b) => b,
            HistoryMode::Off => HistoryBudget::default(),
        };
        self.set_history_mode(if on {
            HistoryMode::On(budget)
        } else {
            HistoryMode::Off
        });
    }

    /// Caps the pending ring in bytes (at least the newest row is always kept).
    pub fn set_max_pending_bytes(&mut self, bytes: u64) {
        self.max_pending_bytes = bytes;
        self.grid.tune_spare(bytes);
    }

    /// Rows waiting in the pending ring.
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Bytes of cells waiting in the pending ring.
    pub fn pending_bytes(&self) -> u64 {
        self.pending.bytes()
    }

    /// The `index`th pending row, oldest first.
    pub fn pending_row(&self, index: usize) -> Option<LiveRow<'_>> {
        self.pending.get(index).map(|r| LiveRow {
            cells: r.cells(),
            flags: r.flags(),
            changed_at: r.changed_at(),
            uid: r.uid(),
        })
    }

    /// Returns the write clock and moves it on: rows whose `changed_at` is greater than the result
    /// changed since this call.
    pub fn begin_capture(&mut self) -> Gen {
        self.grid.begin_capture()
    }

    /// Bumps when the grid's shape or contents were replaced wholesale (screen switch, resize, RIS).
    pub fn layout_gen(&self) -> u64 {
        self.layout_gen
    }

    /// Bumps when line ordinals change; see [`Grid::live_epoch`].
    pub fn live_epoch(&self) -> u64 {
        self.grid.live_epoch()
    }

    /// The counters since the last reset.
    pub fn stats(&self) -> Stats {
        let mut s = self.grid.stats();
        s.chunks_copied = self.frozen.chunks_copied();
        s.blocks_decoded = self.frozen.blocks_decoded();
        s
    }

    pub(crate) fn bump_layout_gen(&mut self) {
        self.layout_gen = self.layout_gen.saturating_add(1);
    }

    /// Slots of the rows that left the grid in the last scroll, in screen order.
    pub fn departed(&self) -> &[u16] {
        &self.departed
    }

    #[allow(dead_code)] // written by the freeze and history plans
    pub(crate) fn set_lines(&mut self, lines: LiveLines) {
        self.lines = lines;
    }

    #[allow(dead_code)] // read by the freeze plans
    pub(crate) fn pending(&self) -> &PendingRing {
        &self.pending
    }

    #[allow(dead_code)] // used by the freeze plans
    pub(crate) fn pending_mut(&mut self) -> &mut PendingRing {
        &mut self.pending
    }

    /// Fail-safe only: `scroll_up` freezes inline, so nothing that goes through it gets here.
    /// Drops the oldest pending rows (counted in `pending_dropped`) once the ring is far past
    /// its soft cap, as a last bound on memory if a future caller pushes rows without freezing.
    pub(crate) fn make_room_in_pending(&mut self, incoming: u64) {
        let hard = self
            .max_pending_bytes
            .saturating_mul(4)
            .max(self.grid.footprint_bytes().saturating_mul(2));
        while self.pending.bytes().saturating_add(incoming) > hard {
            let Some(row) = self.pending.pop_oldest() else {
                break;
            };
            self.anchors_gone(row.uid(), crate::storage::DropReason::Pruned);
            self.grid.recycle(row);
            let stats = self.grid.stats_mut();
            stats.pending_dropped = stats.pending_dropped.saturating_add(1);
        }
    }

    pub(crate) fn push_pending(&mut self, row: Row) {
        self.make_room_in_pending(row_bytes(&row));
        self.pending.push(row);
    }

    /// Marks every style and cluster the live rows and the pending rows reach.
    pub fn mark_roots(&self, marks: &mut Marks) {
        self.grid.mark_roots(marks);
        self.pending.mark_roots(marks);
    }
}
