//! The frozen store: sealed blocks, the open tail, line ids and the read seam.

use std::collections::VecDeque;

use super::tail::OpenTail;
use super::{FreezeLimits, FreezeReport};
use crate::storage::block::{Block, LineFlags, StyledRun};
use crate::storage::codec::{BlockCodec, CodecError};
use crate::storage::grid::Row;
use crate::storage::ids::LineId;
use crate::storage::tables::Tables;
use crate::sync::Arc;

/// One stored line, owned.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FrozenLine {
    /// The line's id.
    pub id: LineId,
    /// The text; never holds a control character.
    pub text: String,
    /// Cells of the unwrapped line.
    pub cells: u32,
    /// The line flags.
    pub flags: LineFlags,
    /// Style changes in increasing cell order.
    pub runs: Vec<StyledRun>,
}

/// Sealed blocks and the open tail of one screen. Line ids are dense from `first_line` to
/// `frozen_end` (exclusive); `frozen_end` is the id the unfinished line has, or will have.
pub struct Frozen {
    blocks: VecDeque<Arc<Block>>,
    starts: VecDeque<u64>,
    tail: OpenTail,
    first_line: u64,
    next_line: u64,
    codec: Arc<dyn BlockCodec>,
    /// Everything reported since creation: inline freezes inside `scroll_up` return no report to
    /// the caller, so tests and the freeze tiers read the totals here.
    totals: FreezeReport,
}

impl Frozen {
    /// An empty store whose first line will have id `first`.
    pub fn new(first: LineId, limits: FreezeLimits, codec: Arc<dyn BlockCodec>) -> Frozen {
        Frozen {
            blocks: VecDeque::new(),
            starts: VecDeque::new(),
            tail: OpenTail::new(limits),
            first_line: first.get(),
            next_line: first.get(),
            codec,
            totals: FreezeReport::default(),
        }
    }

    /// Cumulative counts of every freeze since creation (inline ones included).
    pub fn counters(&self) -> FreezeReport {
        self.totals
    }

    /// Adds one freeze's report to the totals; called once per freeze by the screen glue.
    pub(crate) fn note(&mut self, report: &FreezeReport) {
        self.totals.merge(report);
    }

    /// The oldest stored line.
    pub fn first_line(&self) -> LineId {
        LineId::ORIGIN.saturating_add(self.first_line.saturating_sub(LineId::ORIGIN.get()))
    }

    /// One past the newest closed line: the id of the unfinished line.
    pub fn frozen_end(&self) -> LineId {
        LineId::ORIGIN.saturating_add(self.next_line.saturating_sub(LineId::ORIGIN.get()))
    }

    /// The limits in force.
    pub fn limits(&self) -> &FreezeLimits {
        self.tail.limits()
    }

    /// Replaces the limits; they apply to lines closed from now on.
    pub fn set_limits(&mut self, limits: FreezeLimits) {
        self.tail.set_limits(limits);
    }

    /// Replaces the codec used for blocks sealed from now on and for every decode.
    pub fn set_codec(&mut self, codec: Arc<dyn BlockCodec>) {
        self.codec = codec;
    }

    /// Sealed blocks, oldest first.
    pub fn blocks(&self) -> impl Iterator<Item = &Arc<Block>> {
        self.blocks.iter()
    }

    /// Bytes held by sealed blocks (stored form).
    pub fn stored_bytes(&self) -> u64 {
        self.blocks.iter().map(|b| b.resident_bytes()).sum()
    }

    /// Bytes held by the open tail's buffers.
    pub fn open_tail_bytes(&self) -> u64 {
        self.tail.held_bytes()
    }

    /// Text bytes of the closed lines still in the open tail.
    pub fn tail_text_bytes(&self) -> u64 {
        self.tail.closed_text_bytes()
    }

    /// Whether an unfinished line is held.
    pub fn has_open_line(&self) -> bool {
        self.tail.has_open_line()
    }

    /// Cells of the unfinished line.
    pub fn open_cells(&self) -> u32 {
        self.tail.open_cells()
    }

    fn tail_start(&self) -> u64 {
        self.next_line
            .saturating_sub(u64::try_from(self.tail.closed_lines()).unwrap_or(u64::MAX))
    }

    /// Line `id`: `None` outside the stored range, `Some(Err)` when its block no longer decodes.
    pub fn line(&self, id: LineId) -> Option<Result<FrozenLine, CodecError>> {
        let raw = id.get();
        if raw < self.first_line || raw >= self.next_line {
            return None;
        }
        let tail_start = self.tail_start();
        if raw >= tail_start {
            let i = usize::try_from(raw.saturating_sub(tail_start)).ok()?;
            let w = self.tail.closed_line(i)?;
            let text = std::str::from_utf8(w.text).ok()?.to_owned();
            return Some(Ok(FrozenLine {
                id,
                text,
                cells: w.cells,
                flags: w.flags,
                runs: crate::storage::block::resolve_run_bytes(
                    w.run_bytes,
                    w.run_count,
                    w.palette,
                    w.links,
                ),
            }));
        }
        let b = self.starts.partition_point(|&s| s <= raw).checked_sub(1)?;
        let block = self.blocks.get(b)?;
        let local = usize::try_from(raw.saturating_sub(*self.starts.get(b)?)).ok()?;
        Some(block.decode(&*self.codec).and_then(|d| {
            let l = d.line(local).ok_or(CodecError::Corrupt)?;
            Ok(FrozenLine {
                id,
                text: l.text.to_owned(),
                cells: l.cells,
                flags: l.flags,
                runs: l.styled_runs(),
            })
        }))
    }

    /// Freezes one pending row.
    pub(crate) fn freeze_row(&mut self, row: &Row, tables: &Tables, report: &mut FreezeReport) {
        let before = report.lines_closed;
        self.tail.append_row(row, tables, report);
        self.advance(report, before);
    }

    /// Closes the unfinished line as a hard line (its next row will not continue it).
    pub(crate) fn close_orphan(&mut self, report: &mut FreezeReport) {
        let before = report.lines_closed;
        self.tail.close_open(true, LineFlags::empty(), report);
        self.advance(report, before);
    }

    /// Seals the closed lines now. `false` while a line is open or nothing is closed.
    pub fn seal_now(&mut self) -> bool {
        let mut report = FreezeReport::default();
        let sealed = self.tail.seal(&mut report);
        self.advance(&mut report, 0);
        sealed
    }

    pub(crate) fn begin_batch(&mut self) {
        self.tail.begin_batch();
    }

    fn advance(&mut self, report: &mut FreezeReport, lines_before: u64) {
        let closed = report.lines_closed.saturating_sub(lines_before);
        self.next_line = self.next_line.saturating_add(closed);
        let compress = self.tail.limits().compress_at_seal;
        let max = self.tail.limits().inline_compress_bytes();
        let ready: Vec<Block> = self.tail.drain_ready().collect();
        for block in ready {
            let start = self
                .starts
                .back()
                .zip(self.blocks.back())
                .map_or(self.first_line, |(s, b)| {
                    s.saturating_add(u64::try_from(b.line_count()).unwrap_or(u64::MAX))
                });
            let block = match compress
                .then(|| (block.raw_len() <= max).then(|| block.compressed(&*self.codec)))
                .flatten()
                .flatten()
            {
                Some(packed) => {
                    report.blocks_compressed = report.blocks_compressed.saturating_add(1);
                    packed
                }
                None => block,
            };
            self.starts.push_back(start);
            self.blocks.push_back(Arc::new(block));
        }
    }
}
