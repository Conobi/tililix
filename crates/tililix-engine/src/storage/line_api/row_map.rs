//! Row geometry of the sealed history at one width, answered at once with a flag that says how
//! far to trust it; and `NaiveRows`, a plain O(blocks) implementation over the block memos.

use crate::sync::atomic::{AtomicU64, Ordering};

use super::index::IndexedRows;
use super::rows::{rows_by_cells, rows_of_line, scan_block, state_of, BlockScan};
use super::space::{cell_place, Got, LineSpace};
use super::BlockCache;
use crate::storage::block::{DecodedBlock, LineFlags, WidthState};
use crate::storage::codec::BlockCodec;
use crate::storage::freeze::id_of;
use crate::storage::history::{Entry, HistorySnapshot, ReadError};
use crate::storage::ids::{LineId, Pos};
use crate::storage::wrap::rows_for;
use crate::sync::Arc;

/// Most text a `refine` call scans, whatever the caller asks.
pub const REFINE_MAX_BYTES: usize = 1 << 20;

/// A row count and whether it is final. Inexact means a lower bound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rows {
    /// Rows counted.
    pub rows: u64,
    /// The count is final.
    pub exact: bool,
}

/// Where an absolute row landed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RowGuess {
    /// A line start in an inexact block, or the exact row start in an exact one.
    pub pos: Pos,
    /// The lower-bound row the descent used for `pos` (block prefix + per-line lower bounds). It
    /// can differ from `row_of_pos(pos)`, which uses exact in-block rows; the thumb snaps to
    /// `row_of_pos` after the landing.
    pub row: u64,
    /// The rows up to and including the block of `pos` are all exact.
    pub exact: bool,
}

/// One sealed block, wholly at or above `first_line`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BlockSpan {
    /// First line of the block.
    pub first: LineId,
    /// One past its last line.
    pub end: LineId,
    /// Rows of the whole block at the index width; a lower bound unless `exact`.
    pub rows: u64,
    /// `rows` is final.
    pub exact: bool,
}

/// Row geometry of the sealed history at one width. Rows count from the first row of
/// `first_line`. No method waits for scanning: each answers now with `exact` saying how far to
/// trust it. `cache` is the caller's decode cache; each call decodes at most one block.
pub trait SealedRows {
    /// Rows of the sealed part; a lower bound until every block is exact, never `NotReady`.
    fn sealed_rows(&self, width: u16, cache: &mut BlockCache) -> Result<Rows, ReadError>;
    /// Row of `pos` (its line's first row plus the row inside the line). `exact` when every
    /// earlier block is; a `pos` below `first_line` is row 0, one past the sealed end is
    /// `NotSealed`.
    fn row_of_pos(&self, width: u16, pos: Pos, cache: &mut BlockCache) -> Result<Rows, ReadError>;
    /// The line start the sealed row `row` falls on (estimates stand in for unscanned blocks);
    /// `None` at or past `sealed_rows`. Monotone in `row`.
    fn guess_pos_at_row(
        &self,
        width: u16,
        row: u64,
        cache: &mut BlockCache,
    ) -> Result<Option<RowGuess>, ReadError>;
    /// Rows of one stored line, at least 1; `NotSealed` outside the sealed range.
    fn line_rows(&self, width: u16, line: LineId, cache: &mut BlockCache)
        -> Result<u32, ReadError>;
    /// The block holding `line` when it lies wholly at or above `first_line`.
    fn block_span(&self, width: u16, line: LineId) -> Result<Option<BlockSpan>, ReadError>;
    /// Scans the block holding `line` now, at most `budget_bytes` (clamped to 1 MiB); `true`
    /// when it is exact afterwards.
    fn refine(
        &self,
        width: u16,
        line: LineId,
        cache: &mut BlockCache,
        budget_bytes: usize,
    ) -> Result<bool, ReadError>;
}

impl SealedRows for HistorySnapshot {
    fn sealed_rows(&self, width: u16, cache: &mut BlockCache) -> Result<Rows, ReadError> {
        self.run(|s| IndexedRows::new(s).sealed_rows(width, cache))
    }
    fn row_of_pos(&self, width: u16, pos: Pos, cache: &mut BlockCache) -> Result<Rows, ReadError> {
        self.run(|s| IndexedRows::new(s).row_of_pos(width, pos, cache))
    }
    fn guess_pos_at_row(
        &self,
        width: u16,
        row: u64,
        cache: &mut BlockCache,
    ) -> Result<Option<RowGuess>, ReadError> {
        self.run(|s| IndexedRows::new(s).guess_pos_at_row(width, row, cache))
    }
    fn line_rows(
        &self,
        width: u16,
        line: LineId,
        cache: &mut BlockCache,
    ) -> Result<u32, ReadError> {
        self.run(|s| IndexedRows::new(s).line_rows(width, line, cache))
    }
    fn block_span(&self, width: u16, line: LineId) -> Result<Option<BlockSpan>, ReadError> {
        self.run(|s| IndexedRows::new(s).block_span(width, line))
    }
    fn refine(
        &self,
        width: u16,
        line: LineId,
        cache: &mut BlockCache,
        budget_bytes: usize,
    ) -> Result<bool, ReadError> {
        self.run(|s| IndexedRows::new(s).refine(width, line, cache, budget_bytes))
    }
}

/// `SealedRows` over a `LineSpace` with no index: every call walks the blocks, O(blocks), and
/// reads the counts from the block memos. Correct, only slow on a long history; it keeps
/// `block_span` empty, so callers that skip whole blocks fall back to stepping lines.
pub(crate) struct NaiveRows<'a, 's> {
    space: &'a LineSpace<'s>,
}

impl<'a, 's> NaiveRows<'a, 's> {
    pub(crate) fn new(space: &'a LineSpace<'s>) -> NaiveRows<'a, 's> {
        NaiveRows { space }
    }

    fn not_sealed(&self) -> ReadError {
        let end = id_of(self.space.sealed_end);
        ReadError::NotSealed {
            first_line: end,
            end_line: end,
        }
    }

    /// Rows of block `e` at `width` as the memo knows them, and whether they are final. An
    /// unscanned block counts one row per line; a partial one counts what was scanned plus one
    /// row per line left (the line it stopped in takes at least that).
    fn block_rows(e: &Entry, width: u16) -> (u64, bool) {
        let lines = u64::try_from(e.block.line_count()).unwrap_or(u64::MAX);
        match state_of(&e.block, width) {
            Some(WidthState::Exact { rows }) => (u64::from(rows), true),
            Some(WidthState::Partial {
                next_line,
                rows_so_far,
                ..
            }) => (
                u64::from(rows_so_far).saturating_add(lines.saturating_sub(u64::from(next_line))),
                false,
            ),
            None => (lines, false),
        }
    }

    /// The block holding `first_line` and the exact rows of its hidden lines; `None` when the
    /// sealed part is empty. Blocks before it are wholly hidden and never counted.
    fn zone(&self, width: u16, cache: &mut BlockCache) -> Result<Option<(usize, u64)>, ReadError> {
        let sp = self.space;
        if sp.first >= sp.sealed_end {
            return Ok(None);
        }
        let Some(b0) = sp.list.find(sp.first) else {
            return Ok(None);
        };
        let Some(e) = sp.list.get(b0) else {
            return Ok(None);
        };
        let hidden = usize::try_from(sp.first.saturating_sub(e.start))
            .unwrap_or(0)
            .min(e.block.line_count());
        let base = if hidden > 0 {
            sp.rows_before(e, hidden, width, cache)?
        } else {
            0
        };
        Ok(Some((b0, base)))
    }

    /// Rows of block `b` above `first_line`, and whether they are final.
    fn visible(&self, b: usize, e: &Entry, b0: usize, base: u64, width: u16) -> (u64, bool) {
        let (rows, exact) = Self::block_rows(e, width);
        if b != b0 {
            return (rows, exact);
        }
        if exact {
            return (rows.saturating_sub(base), true);
        }
        let shown = e.end().saturating_sub(self.space.first);
        (
            rows.max(base.saturating_add(shown)).saturating_sub(base),
            false,
        )
    }

    /// Rows of line `i` of `e` at `width`; decodes only when its cells do not tell.
    pub(super) fn line_in_block(
        &self,
        e: &Entry,
        i: usize,
        width: u16,
        dec: &mut Option<Arc<DecodedBlock>>,
        cache: &mut BlockCache,
    ) -> Result<u32, ReadError> {
        let cells = e.block.cells(i).unwrap_or(0);
        let flags = e.block.flags(i).unwrap_or(LineFlags::empty());
        if let Some(known) = rows_by_cells(cells, flags, width) {
            return Ok(known.max(1));
        }
        if dec.is_none() {
            *dec = Some(
                cache
                    .get(&e.block, self.space.codec)
                    .map_err(|_| LineSpace::corrupt(e))?,
            );
        }
        let rows = dec
            .as_ref()
            .and_then(|d| d.line(i))
            .map_or(1, |l| rows_of_line(l.text, l.cells, l.flags, width));
        Ok(rows.max(1))
    }
}

impl SealedRows for NaiveRows<'_, '_> {
    fn sealed_rows(&self, width: u16, cache: &mut BlockCache) -> Result<Rows, ReadError> {
        let width = width.max(1);
        let Some((b0, base)) = self.zone(width, cache)? else {
            return Ok(Rows {
                rows: 0,
                exact: true,
            });
        };
        let (mut rows, mut exact) = (0_u64, true);
        for b in b0..self.space.list.len() {
            let Some(e) = self.space.list.get(b) else {
                break;
            };
            let (r, x) = self.visible(b, e, b0, base, width);
            rows = rows.saturating_add(r);
            exact &= x;
        }
        Ok(Rows { rows, exact })
    }

    fn row_of_pos(&self, width: u16, pos: Pos, cache: &mut BlockCache) -> Result<Rows, ReadError> {
        let width = width.max(1);
        let sp = self.space;
        let id = pos.line.get();
        if id < sp.first {
            return Ok(Rows {
                rows: 0,
                exact: true,
            });
        }
        if id >= sp.sealed_end {
            return Err(self.not_sealed());
        }
        let (Some((b0, base)), Some(b)) = (self.zone(width, cache)?, sp.list.find(id)) else {
            return Err(self.not_sealed());
        };
        let Some(entry) = sp.list.get(b) else {
            return Err(self.not_sealed());
        };
        let (mut rows, mut exact) = (0_u64, true);
        for bb in b0..b {
            let Some(e) = sp.list.get(bb) else { break };
            let (r, x) = self.visible(bb, e, b0, base, width);
            rows = rows.saturating_add(r);
            exact &= x;
        }
        let k = usize::try_from(id.saturating_sub(entry.start)).unwrap_or(usize::MAX);
        let mut inside = sp.rows_before(entry, k, width, cache)?;
        if b == b0 {
            inside = inside.saturating_sub(base);
        }
        rows = rows.saturating_add(inside);
        if pos.off > 0 {
            let got = sp.line_free(id, cache)?.ok_or_else(|| self.not_sealed())?;
            rows = rows.saturating_add(u64::from(cell_place(&got, width, pos.off).0));
        }
        Ok(Rows { rows, exact })
    }

    fn guess_pos_at_row(
        &self,
        width: u16,
        row: u64,
        cache: &mut BlockCache,
    ) -> Result<Option<RowGuess>, ReadError> {
        let width = width.max(1);
        let sp = self.space;
        let Some((b0, base)) = self.zone(width, cache)? else {
            return Ok(None);
        };
        let (mut acc, mut all_exact) = (0_u64, true);
        for b in b0..sp.list.len() {
            let Some(e) = sp.list.get(b) else { break };
            let (vis, exact) = self.visible(b, e, b0, base, width);
            all_exact &= exact;
            if row < acc.saturating_add(vis) {
                let from = if b == b0 {
                    usize::try_from(sp.first.saturating_sub(e.start)).unwrap_or(0)
                } else {
                    0
                };
                return self.guess_in(
                    e,
                    from,
                    acc,
                    row.saturating_sub(acc),
                    exact,
                    all_exact,
                    width,
                    cache,
                );
            }
            acc = acc.saturating_add(vis);
        }
        Ok(None)
    }

    fn line_rows(
        &self,
        width: u16,
        line: LineId,
        cache: &mut BlockCache,
    ) -> Result<u32, ReadError> {
        let sp = self.space;
        let id = line.get();
        if id < sp.first || id >= sp.sealed_end {
            return Err(self.not_sealed());
        }
        let Some(e) = sp.list.find(id).and_then(|b| sp.list.get(b)) else {
            return Err(self.not_sealed());
        };
        let i = usize::try_from(id.saturating_sub(e.start)).unwrap_or(usize::MAX);
        self.line_in_block(e, i, width.max(1), &mut None, cache)
    }

    fn block_span(&self, _width: u16, _line: LineId) -> Result<Option<BlockSpan>, ReadError> {
        Ok(None)
    }

    fn refine(
        &self,
        width: u16,
        line: LineId,
        cache: &mut BlockCache,
        budget_bytes: usize,
    ) -> Result<bool, ReadError> {
        let sp = self.space;
        let id = line.get();
        if id < sp.first || id >= sp.sealed_end {
            return Err(self.not_sealed());
        }
        let Some(e) = sp.list.find(id).and_then(|b| sp.list.get(b)) else {
            return Err(self.not_sealed());
        };
        let scan = scan_counted(
            &e.block,
            sp.codec,
            cache,
            width.max(1),
            budget_bytes.min(REFINE_MAX_BYTES),
        );
        Ok(matches!(scan.state, WidthState::Exact { .. }))
    }
}

impl NaiveRows<'_, '_> {
    /// The line of `e` holding row `t` counted from line `from` (and the row inside it), by
    /// each line's exact rows; `None` when the block's rows end before `t`.
    pub(super) fn line_at(
        &self,
        e: &Entry,
        from: usize,
        t: u64,
        width: u16,
        cache: &mut BlockCache,
    ) -> Result<Option<(usize, u32)>, ReadError> {
        let (mut cum, mut dec) = (0_u64, None);
        for i in from..e.block.line_count() {
            let next =
                cum.saturating_add(u64::from(self.line_in_block(e, i, width, &mut dec, cache)?));
            if t < next {
                return Ok(Some((
                    i,
                    u32::try_from(t.saturating_sub(cum)).unwrap_or(u32::MAX),
                )));
            }
            cum = next;
        }
        Ok(None)
    }

    /// The landing of local row `t` (from the first shown line, line index `from`) in block `e`
    /// whose shown rows start at `acc`: exact inside an exact block, else the line whose
    /// per-line lower bounds cover `t`, at offset 0 (the last line when they fall short).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn guess_in(
        &self,
        e: &Entry,
        from: usize,
        acc: u64,
        t: u64,
        exact: bool,
        all_exact: bool,
        width: u16,
        cache: &mut BlockCache,
    ) -> Result<Option<RowGuess>, ReadError> {
        let n = e.block.line_count();
        let (mut cum, mut dec) = (0_u64, None);
        let mut last = None;
        for i in from..n {
            let r = if exact {
                self.line_in_block(e, i, width, &mut dec, cache)?
            } else {
                rows_for(e.block.cells(i).unwrap_or(0), width)
            };
            last = Some((i, cum));
            let next = cum.saturating_add(u64::from(r));
            if t < next {
                return self.landing(e, i, cum, t, acc, exact, all_exact, width, &mut dec, cache);
            }
            cum = next;
        }
        match last {
            Some((i, at)) if !exact => {
                self.landing(e, i, at, at, acc, false, all_exact, width, &mut dec, cache)
            }
            _ => Ok(None),
        }
    }

    /// The `RowGuess` for line `i` of `e`, which starts `cum` rows into the block's shown rows.
    #[allow(clippy::too_many_arguments)]
    fn landing(
        &self,
        e: &Entry,
        i: usize,
        cum: u64,
        t: u64,
        acc: u64,
        exact: bool,
        all_exact: bool,
        width: u16,
        dec: &mut Option<Arc<DecodedBlock>>,
        cache: &mut BlockCache,
    ) -> Result<Option<RowGuess>, ReadError> {
        let line = id_of(e.start.saturating_add(u64::try_from(i).unwrap_or(0)));
        let k = if exact {
            u32::try_from(t.saturating_sub(cum)).unwrap_or(u32::MAX)
        } else {
            0
        };
        let mut off = 0;
        if k > 0 {
            if dec.is_none() {
                *dec = Some(
                    cache
                        .get(&e.block, self.space.codec)
                        .map_err(|_| LineSpace::corrupt(e))?,
                );
            }
            if let Some(d) = dec.as_ref().filter(|d| d.line(i).is_some()) {
                off = super::locate::cell_at(&Got::Block(Arc::clone(d), i), width, k, 0);
            }
        }
        Ok(Some(RowGuess {
            pos: Pos { line, off },
            row: acc.saturating_add(cum).saturating_add(u64::from(k)),
            exact: all_exact,
        }))
    }
}

static SCAN_BLOCK_CALLS: AtomicU64 = AtomicU64::new(0);
static STATE_OF_CALLS: AtomicU64 = AtomicU64::new(0);

/// `scan_block`, counted for [`scan_block_calls`]. Every width scan goes through it.
pub(crate) fn scan_counted(
    block: &Arc<crate::storage::block::Block>,
    codec: &dyn BlockCodec,
    cache: &mut BlockCache,
    width: u16,
    budget: usize,
) -> BlockScan {
    SCAN_BLOCK_CALLS.fetch_add(1, Ordering::Relaxed);
    scan_block(block, codec, cache, width, budget)
}

/// Counts one `state_of` call (see [`state_of_calls`]).
pub(crate) fn note_state_of() {
    STATE_OF_CALLS.fetch_add(1, Ordering::Relaxed);
}

/// Test seam: block scans started so far, process-wide. Compare two readings, and run the test
/// alone in its process when it needs an exact difference.
#[doc(hidden)]
pub fn scan_block_calls() -> u64 {
    SCAN_BLOCK_CALLS.load(Ordering::Relaxed)
}

/// Test seam: block memo reads (`state_of`) so far, process-wide; see [`scan_block_calls`].
#[doc(hidden)]
pub fn state_of_calls() -> u64 {
    STATE_OF_CALLS.load(Ordering::Relaxed)
}
