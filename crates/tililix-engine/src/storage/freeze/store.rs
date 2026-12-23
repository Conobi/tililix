//! The frozen store: sealed blocks, the open tail, line ids and the read seam.

use super::raw::RawLedger;
use super::tail::OpenTail;
use super::{FreezeLimits, FreezeReport};
use crate::storage::block::{Block, LineFlags, StyledRun};
use crate::storage::codec::{BlockCodec, CodecError};
use crate::storage::grid::Row;
use crate::storage::history::held::Held;
use crate::storage::history::view::Publisher;
use crate::storage::history::{BlockList, Entry, HistorySnapshot};
use crate::storage::ids::LineId;
use crate::storage::style::CoreKey;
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
    pub(super) blocks: BlockList,
    pub(super) sealed_end: u64,
    pub(super) stored: u64,
    pub(super) chunks_copied: u64,
    pub(super) tail: OpenTail,
    pub(super) first_line: u64,
    pub(super) next_line: u64,
    pub(super) codec: Arc<dyn BlockCodec>,
    /// Everything reported since creation: inline freezes inside `scroll_up` return no report to
    /// the caller, so tests and the freeze tiers read the totals here.
    pub(super) totals: FreezeReport,
    pub(super) tail_epoch: u64,
    pub(super) corrupt_blocks: u64,
    pub(super) publisher: Publisher,
    /// Decoded blocks for `line`; the store is `Send` but not `Sync`, so a `RefCell` serves.
    pub(super) cache: std::cell::RefCell<crate::storage::line_api::BlockCache>,
    pub(super) raw: RawLedger,
    pub(super) stored_hint: u64,
}

impl Frozen {
    /// An empty store whose first line will have id `first`.
    pub fn new(first: LineId, limits: FreezeLimits, codec: Arc<dyn BlockCodec>) -> Frozen {
        let publisher = Publisher::new(Arc::clone(&codec), first.get());
        Frozen {
            blocks: BlockList::default(),
            sealed_end: first.get(),
            stored: 0,
            chunks_copied: 0,
            tail: OpenTail::new(limits, CoreKey::from_seed(0)),
            first_line: first.get(),
            next_line: first.get(),
            codec,
            totals: FreezeReport::default(),
            tail_epoch: 0,
            corrupt_blocks: 0,
            publisher,
            cache: std::cell::RefCell::new(crate::storage::line_api::BlockCache::new(
                crate::storage::line_api::DEFAULT_CACHE_BYTES,
            )),
            raw: RawLedger::default(),
            stored_hint: u64::MAX,
        }
    }

    /// Rekeys the palette hash of a store that holds nothing yet; the screen set hands it the live tables' key.
    pub(crate) fn set_core_key(&mut self, key: CoreKey) {
        self.tail.set_core_key(key);
    }

    /// Cumulative counts of every freeze since creation (inline ones included).
    pub fn counters(&self) -> FreezeReport {
        self.totals
    }

    /// Adds one freeze's report to the totals; called once per freeze by the screen glue.
    pub(crate) fn note(&mut self, report: &FreezeReport) {
        self.totals.merge(report);
    }

    /// Bumps whenever closed lines of the tail retreat (thaw, truncate): readers that cached the
    /// tail compare it.
    pub fn tail_epoch(&self) -> u64 {
        self.tail_epoch
    }

    /// A shared handle to the clear epoch, readable without the store.
    pub fn clear_epoch_handle(&self) -> crate::storage::history::ClearEpoch {
        self.publisher.clear_epoch_handle()
    }

    /// Bumps on ED3, RIS and history off: every older snapshot is revoked.
    pub fn clear_epoch(&self) -> u64 {
        self.publisher.clear_epoch()
    }

    /// Corrupt blocks met by a retreat or a pull since creation.
    pub fn corrupt_blocks(&self) -> u64 {
        self.corrupt_blocks
    }

    /// Counts a corrupt block that a read (a pull, which holds `&Frozen` while decoding) met.
    pub(crate) fn note_corrupt(&mut self) {
        self.corrupt_blocks = self.corrupt_blocks.saturating_add(1);
    }

    /// The oldest stored line.
    pub fn first_line(&self) -> LineId {
        id_of(self.first_line)
    }

    /// One past the newest closed line: the id of the unfinished line.
    pub fn frozen_end(&self) -> LineId {
        id_of(self.next_line)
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
        self.publisher.set_codec(Arc::clone(&codec));
        self.codec = codec;
    }

    /// Sealed blocks, oldest first.
    pub fn blocks(&self) -> impl Iterator<Item = &Arc<Block>> {
        self.blocks.iter().map(|e| &e.block)
    }

    /// Bytes held by sealed blocks (stored form); a running total.
    pub fn stored_bytes(&self) -> u64 {
        self.stored
    }

    /// Raw id one past the last sealed block; the tail's first closed line.
    pub fn sealed_end(&self) -> LineId {
        id_of(self.sealed_end)
    }

    /// Chunks copied because a published view still shared them.
    pub fn chunks_copied(&self) -> u64 {
        self.chunks_copied
    }

    /// Bytes held by the open tail's buffers.
    pub fn open_tail_bytes(&self) -> u64 {
        self.tail.held_bytes()
    }

    /// Text bytes of the closed lines still in the open tail.
    pub fn tail_text_bytes(&self) -> u64 {
        self.tail.closed_text_bytes()
    }

    /// Staged plain lines not yet encoded (they count as closed lines).
    pub fn staged_lines(&self) -> usize {
        self.tail.staged_lines()
    }

    /// Bytes the staged lines hold (text plus four per line).
    pub fn staged_bytes(&self) -> u64 {
        self.tail.staged_bytes()
    }

    /// Encodes up to `max_lines` staged lines (oldest first); the report says how many.
    pub fn flush_stage(&mut self, max_lines: usize) -> FreezeReport {
        let mut report = FreezeReport::default();
        self.tail.flush_stage(max_lines, &mut report);
        self.advance(&mut report, 0);
        report
    }

    /// Payload bytes of the closed lines in the open tail's writer.
    pub fn tail_closed_payload(&self) -> usize {
        self.tail.closed_payload_len()
    }

    /// Whether an unfinished line is held.
    pub fn has_open_line(&self) -> bool {
        self.tail.has_open_line()
    }

    /// Cells of the unfinished line.
    pub fn open_cells(&self) -> u32 {
        self.tail.open_cells()
    }

    /// Line `id`: `None` outside the stored range, `Some(Err)` when its block no longer decodes.
    pub fn line(&self, id: LineId) -> Option<Result<FrozenLine, CodecError>> {
        let raw = id.get();
        if raw < self.first_line || raw >= self.next_line {
            return None;
        }
        if raw >= self.sealed_end {
            return self.tail_line(raw).map(Ok);
        }
        let i = self.blocks.find(raw)?;
        let entry = self.blocks.get(i)?;
        let local = usize::try_from(raw.saturating_sub(entry.start)).ok()?;
        let decoded = self.cache.borrow_mut().get(&entry.block, &*self.codec);
        Some(decoded.and_then(|d| {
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

    /// Cells of stored line `id`, read from resident metadata only (no decode).
    pub fn line_cells(&self, id: LineId) -> Option<u32> {
        let raw = id.get();
        if raw < self.first_line || raw >= self.next_line {
            return None;
        }
        if raw >= self.sealed_end {
            let i = usize::try_from(raw.checked_sub(self.sealed_end)?).ok()?;
            return self.tail.closed_line(i).map(|w| w.cells);
        }
        let i = self.blocks.find(raw)?;
        let entry = self.blocks.get(i)?;
        let local = usize::try_from(raw.saturating_sub(entry.start)).ok()?;
        entry.block.cells(local)
    }

    /// The unfinished line (id `frozen_end`), decoded; `None` when no line is open.
    pub fn open_line(&self) -> Option<FrozenLine> {
        let v = self.tail.open_view()?;
        Some(FrozenLine {
            id: self.frozen_end(),
            text: std::str::from_utf8(v.text).ok()?.to_owned(),
            cells: v.cells,
            flags: v.flags,
            runs: crate::storage::block::resolve_run_bytes(
                v.run_bytes,
                v.run_count,
                v.palette,
                v.links,
            ),
        })
    }

    /// Blocks decoded through the store's own cache so far.
    pub fn blocks_decoded(&self) -> u64 {
        self.cache.borrow().decodes()
    }

    /// Scans the sealed blocks not yet exact at `width` within `step`, through the store's cache.
    pub(crate) fn advance_widths(
        &self,
        width: u16,
        step: crate::storage::line_api::WidthStep,
    ) -> crate::storage::line_api::WidthProgress {
        let (view, codec) = self.reader_parts();
        crate::storage::line_api::advance_view(
            &view,
            &*codec,
            &mut self.cache.borrow_mut(),
            width,
            step,
            true,
        )
    }

    /// The published view and the codec: what a reader needs besides the tail.
    pub(crate) fn reader_parts(
        &self,
    ) -> (
        crate::sync::Arc<crate::storage::history::HistoryView>,
        crate::sync::Arc<dyn BlockCodec>,
    ) {
        (
            self.publisher.current(),
            crate::sync::Arc::clone(&self.codec),
        )
    }

    /// Appends the closed tail lines from `first` (clamped into the tail) as plain text until
    /// `max_bytes` of text and line records are spent; the first line is always taken. Returns
    /// the id of the first line appended and whether the whole rest of the tail went in; `None`
    /// when a reserve fails.
    pub(crate) fn tail_texts_from(
        &self,
        first: u64,
        max_bytes: usize,
        out: &mut Vec<crate::storage::line_api::LineText>,
    ) -> Option<(u64, bool)> {
        use crate::storage::line_api::LineText;
        let start = first.clamp(self.sealed_end, self.next_line);
        let from = usize::try_from(start.saturating_sub(self.sealed_end)).ok()?;
        let to = usize::try_from(self.next_line.saturating_sub(self.sealed_end)).ok()?;
        let by_budget = max_bytes
            .checked_div(std::mem::size_of::<LineText>())
            .unwrap_or(0);
        out.try_reserve(to.saturating_sub(from).min(by_budget.saturating_add(1)))
            .ok()?;
        let mut spent = 0_usize;
        for i in from..to {
            let w = self.tail.closed_line(i)?;
            spent = spent
                .saturating_add(w.text.len())
                .saturating_add(std::mem::size_of::<LineText>());
            if spent > max_bytes && i > from {
                return Some((start, false));
            }
            out.try_reserve(1).ok()?;
            out.push(LineText {
                text: String::from_utf8_lossy(w.text).into_owned(),
                cells: w.cells,
                flags: w.flags,
            });
        }
        Some((start, true))
    }

    /// The unfinished line as plain text.
    pub(crate) fn open_text(&self) -> Option<crate::storage::line_api::LineText> {
        let v = self.tail.open_view()?;
        Some(crate::storage::line_api::LineText {
            text: String::from_utf8_lossy(v.text).into_owned(),
            cells: v.cells,
            flags: v.flags,
        })
    }

    /// The closed line `raw` of the open tail, decoded.
    pub(crate) fn tail_line(&self, raw: u64) -> Option<FrozenLine> {
        let i = usize::try_from(raw.checked_sub(self.sealed_end)?).ok()?;
        let w = self.tail.closed_line(i)?;
        Some(FrozenLine {
            id: id_of(raw),
            text: std::str::from_utf8(w.text).ok()?.to_owned(),
            cells: w.cells,
            flags: w.flags,
            runs: crate::storage::block::resolve_run_bytes(
                w.run_bytes,
                w.run_count,
                w.palette,
                w.links,
            ),
        })
    }

    /// Publishes the current sealed state; called after any change of blocks, `first_line` or epochs.
    pub(crate) fn publish(&mut self) {
        self.publisher.publish(
            &self.blocks,
            self.first_line,
            self.sealed_end,
            self.tail_epoch,
        );
    }

    pub(crate) fn held(&self) -> &Held {
        &self.publisher.held
    }

    pub(crate) fn held_mut(&mut self) -> &mut Held {
        &mut self.publisher.held
    }

    /// A snapshot of the sealed history; O(1), seals and copies nothing.
    pub fn history(&mut self) -> HistorySnapshot {
        self.publisher.snapshot()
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

    /// Starts a batch of at most `rows` rows `cols` cells wide; the stage gets its room up front.
    pub(crate) fn begin_batch(&mut self, rows: usize, cols: u16) {
        self.tail.begin_batch();
        if self.tail.stage_enabled() {
            self.tail.reserve_batch(rows, usize::from(cols));
        }
    }

    pub(super) fn advance(&mut self, report: &mut FreezeReport, lines_before: u64) {
        let closed = report.lines_closed.saturating_sub(lines_before);
        self.next_line = self.next_line.saturating_add(closed);
        if !self.tail.has_ready() {
            return;
        }
        let compress = self.tail.limits().compress_at_seal;
        let max = self.tail.limits().inline_compress_bytes();
        let ready: Vec<Block> = self.tail.drain_ready().collect();
        let sealed_any = !ready.is_empty();
        for block in ready {
            let start = self.sealed_end;
            let attempted = compress && block.raw_len() <= max;
            let block = match attempted.then(|| block.compressed(&*self.codec)).flatten() {
                Some(packed) => {
                    report.blocks_compressed = report.blocks_compressed.saturating_add(1);
                    packed
                }
                None => block,
            };
            let raw_bytes = (!block.is_packed() && !attempted)
                .then(|| u64::try_from(block.stored_len()).unwrap_or(u64::MAX));
            self.sealed_end = self
                .sealed_end
                .saturating_add(u64::try_from(block.line_count()).unwrap_or(u64::MAX));
            self.stored = self.stored.saturating_add(block.resident_bytes());
            let entry = Entry {
                block: Arc::new(block),
                start,
                born: self.publisher.next_id(),
            };
            if self.blocks.push_back(entry) {
                self.chunks_copied = self.chunks_copied.saturating_add(1);
            }
            if let Some(bytes) = raw_bytes {
                self.raw.push(start, bytes);
            }
        }
        let step = self.enforce_raw_cap();
        report.blocks_compressed = report.blocks_compressed.saturating_add(step.blocks);
        report.compressed_bytes = report.compressed_bytes.saturating_add(step.bytes);
        if sealed_any || step.blocks > 0 {
            self.publish();
        }
    }
}

/// The `LineId` of a raw id.
pub(crate) fn id_of(raw: u64) -> LineId {
    LineId::ORIGIN.saturating_add(raw.saturating_sub(LineId::ORIGIN.get()))
}
