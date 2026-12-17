//! The open tail: the open line, the trim and keep rules, pieces, and sealing.

use super::row::{emit_cell, keep_end, narrow_simple, pad_wide, push_scalar};
use super::runs::{cell_key, content_or, encode_cells, encode_narrow, Acc};
use super::{FreezeLimits, FreezeReport, FrozenLine};
use crate::storage::block::{
    Block, BlockWriter, LineFlags, LinkOwned, PaletteEntry, WriterLine, PALETTE_CAP,
    PIECE_PAYLOAD_BYTES, PIECE_SLACK_BYTES,
};
use crate::storage::cell::{Cell, Semantic, Wide};
use crate::storage::grid::{Row, RowFlags, RowPrompt};
use crate::storage::style::{CoreKey, StyleId};
use crate::storage::tables::Tables;

/// Most payload bytes one plain scalar can add: four of text and two five-byte varints of a style run.
const RUN_CELL_BYTES: usize = 14;

/// Slots of the style cache: enough for the few styles alternating inside a line.
const STYLE_CACHE_SLOTS: usize = 8;

/// State to return to when the open line closes as a hard line: the end of the last row's
/// non-trimmable part.
#[derive(Clone, Copy, Default, Debug)]
struct Keep {
    text_len: usize,
    cells: u32,
    runs: u32,
    run_bytes: usize,
}

#[derive(Debug)]
struct OpenLine {
    cells: u32,
    runs: u32,
    last_start: Option<u32>,
    last_idx: u32,
    flags: LineFlags,
    ascii: bool,
    simple: bool,
    has_link: bool,
    keep: Keep,
}

impl OpenLine {
    fn new(flags: LineFlags) -> OpenLine {
        OpenLine {
            cells: 0,
            runs: 0,
            last_start: None,
            last_idx: 0,
            flags,
            ascii: true,
            simple: true,
            has_link: false,
            keep: Keep::default(),
        }
    }
}

fn first_row_flags(f: RowFlags) -> LineFlags {
    let prompt = match f.semantic_prompt() {
        RowPrompt::None => 0,
        RowPrompt::Prompt => 1,
        RowPrompt::Continuation => 2,
    };
    let mut out = LineFlags::empty().with_prompt(prompt);
    if f.kitty_placeholder() {
        out = out.with(LineFlags::KITTY_PLACEHOLDER);
    }
    if f.legacy_width() {
        out = out.with(LineFlags::LEGACY_WIDTH);
    }
    if f.no_reflow() {
        out = out.with(LineFlags::NO_REFLOW);
    }
    out
}

/// The unfinished line as stored bytes, borrowed from the writer.
pub(crate) struct OpenView<'a> {
    pub text: &'a [u8],
    pub cells: u32,
    pub flags: LineFlags,
    pub run_bytes: &'a [u8],
    pub run_count: u32,
    pub palette: &'a [PaletteEntry],
    pub links: &'a [LinkOwned],
}

/// The writer of closed lines plus at most one open line, and the sealed blocks not yet
/// handed to the store.
#[derive(Debug)]
pub(crate) struct OpenTail {
    writer: BlockWriter,
    line: Option<OpenLine>,
    ready: Vec<Block>,
    scratch: Vec<u8>,
    piece_base: usize,
    limits: FreezeLimits,
    /// Direct-mapped by style id: `(style, mark, palette index, has link)`.
    style_cache: [Option<(StyleId, Semantic, u32, bool)>; STYLE_CACHE_SLOTS],
    /// Text of staged plain lines, oldest first (encoded ones stay until compaction).
    stage_text: Vec<u8>,
    /// Cumulative end offsets of the staged lines; offset `o` is at `stage_text[o - stage_cut]`.
    stage_ends: Vec<u32>,
    /// Text bytes dropped from the front of `stage_text`, so compacting moves the line ends but
    /// never rewrites them.
    stage_cut: u32,
    /// Staged lines already encoded and not yet compacted away.
    stage_head: usize,
}

impl OpenTail {
    pub(crate) fn new(limits: FreezeLimits, key: CoreKey) -> OpenTail {
        OpenTail {
            writer: BlockWriter::with_key(key),
            line: None,
            ready: Vec::new(),
            scratch: Vec::with_capacity(272),
            piece_base: 0,
            limits: limits.clamped(),
            style_cache: [None; STYLE_CACHE_SLOTS],
            stage_text: Vec::new(),
            stage_ends: Vec::new(),
            stage_cut: 0,
            stage_head: 0,
        }
    }

    /// The key its writers hash palettes with.
    pub(crate) fn core_key(&self) -> CoreKey {
        self.writer.key()
    }

    /// Rekeys the palette hash of a tail that holds nothing yet (the screen set hands the live tables' key
    /// over once, at construction).
    pub(crate) fn set_core_key(&mut self, key: CoreKey) {
        if self.line.is_none() && self.writer.closed_lines() == 0 {
            self.writer = BlockWriter::with_key(key);
        }
    }

    pub(crate) fn limits(&self) -> &FreezeLimits {
        &self.limits
    }

    pub(crate) fn set_limits(&mut self, limits: FreezeLimits) {
        self.limits = limits.clamped();
    }

    /// Whether an unfinished line is held.
    pub(crate) fn has_open_line(&self) -> bool {
        self.line.is_some()
    }

    /// Cells of the unfinished line (the live prefix the freezer holds).
    pub(crate) fn open_cells(&self) -> u32 {
        self.line.as_ref().map_or(0, |l| l.cells)
    }

    /// The unfinished line as stored text, without closing it.
    pub(crate) fn open_view(&self) -> Option<OpenView<'_>> {
        let l = self.line.as_ref()?;
        let mut flags = l.flags;
        if l.ascii {
            flags = flags.with(LineFlags::ASCII);
        }
        if l.simple {
            flags = flags.with(LineFlags::SIMPLE_WIDTH);
        }
        if l.has_link {
            flags = flags.with(LineFlags::HAS_LINK);
        }
        let (palette, links) = self.writer.tables();
        Some(OpenView {
            text: self.writer.open_text_slice(),
            cells: l.cells,
            flags,
            run_bytes: self.writer.open_run_bytes_slice(),
            run_count: l.runs,
            palette,
            links,
        })
    }

    /// Closed line `i` of the tail: writer lines first, then staged lines.
    pub(crate) fn closed_line(&self, i: usize) -> Option<WriterLine<'_>> {
        let w = self.writer.closed_lines();
        if i < w {
            return self.writer.closed_line(i);
        }
        let j = self.stage_head.saturating_add(i.saturating_sub(w));
        let (start, end) = self.stage_bounds(j)?;
        let (palette, links) = self.writer.tables();
        Some(WriterLine {
            text: self.stage_text.get(start..end)?,
            cells: u32::try_from(end.saturating_sub(start)).unwrap_or(u32::MAX),
            flags: plain_flags(),
            run_bytes: &[],
            run_count: 0,
            palette,
            links,
        })
    }

    /// Text bytes of the closed lines, staged ones included.
    pub(crate) fn closed_text_bytes(&self) -> u64 {
        self.writer
            .closed_text_bytes()
            .saturating_add(self.staged_bytes())
    }

    pub(crate) fn held_bytes(&self) -> u64 {
        let stage = self
            .stage_text
            .capacity()
            .saturating_add(self.stage_ends.capacity().saturating_mul(4));
        self.writer
            .held_bytes()
            .saturating_add(u64::try_from(stage).unwrap_or(u64::MAX))
    }

    /// Payload bytes of the closed lines in the writer (the seal trigger).
    pub(crate) fn closed_payload_len(&self) -> usize {
        self.writer.closed_payload_len()
    }

    /// Whether a sealed block waits for the store.
    pub(crate) fn has_ready(&self) -> bool {
        !self.ready.is_empty()
    }

    pub(crate) fn drain_ready(&mut self) -> std::vec::Drain<'_, Block> {
        self.ready.drain(..)
    }

    /// Forgets the style cache: a sweep between batches may reuse style ids.
    pub(crate) fn begin_batch(&mut self) {
        self.style_cache = [None; STYLE_CACHE_SLOTS];
    }

    /// Whether plain rows may wait in the stage at all.
    pub(crate) fn stage_enabled(&self) -> bool {
        self.limits.max_staged_bytes > 0 && self.limits.use_simple_flag
    }

    /// Makes room in the stage for `rows` rows of at most `cols` cells, so the rows themselves check no capacity.
    pub(crate) fn reserve_batch(&mut self, rows: usize, cols: usize) {
        self.reserve_stage(rows.saturating_mul(cols), rows);
    }

    fn piece_payload(&self) -> usize {
        self.writer.payload_len().saturating_sub(self.piece_base)
    }

    fn fits(&self, add: usize) -> bool {
        self.writer.open_text_len().saturating_add(add) <= self.limits.max_line_bytes
            && self
                .piece_payload()
                .saturating_add(add)
                .saturating_add(PIECE_SLACK_BYTES)
                <= PIECE_PAYLOAD_BYTES
    }

    /// Opens a line; the stage is encoded first so staged lines stay before it.
    fn start_line(&mut self, flags: LineFlags, report: &mut FreezeReport) {
        self.flush_stage(usize::MAX, report);
        self.piece_base = self.writer.payload_len();
        self.style_cache = [None; STYLE_CACHE_SLOTS];
        self.line = Some(OpenLine::new(flags));
    }

    /// Closes the open line; `retrim` first returns it to its `keep` state.
    pub(crate) fn close_open(&mut self, retrim: bool, extra: LineFlags, report: &mut FreezeReport) {
        let Some(mut line) = self.line.take() else {
            return;
        };
        if retrim {
            let k = line.keep;
            self.writer.truncate_open(k.text_len, k.run_bytes);
            line.cells = k.cells;
            line.runs = k.runs;
        }
        let mut flags = line.flags.with(extra);
        if line.ascii {
            flags = flags.with(LineFlags::ASCII);
        }
        if line.simple {
            flags = flags.with(LineFlags::SIMPLE_WIDTH);
        }
        if line.has_link {
            flags = flags.with(LineFlags::HAS_LINK);
        }
        self.writer.close_line(line.cells, flags, line.runs);
        report.lines_closed = report.lines_closed.saturating_add(1);
        self.seal_if_due(report);
    }

    /// Seals the closed lines into a block. Refuses (returns false) while a line is open: the
    /// open line's bytes live in the writer.
    pub(crate) fn seal(&mut self, report: &mut FreezeReport) -> bool {
        if self.line.is_some() || self.writer.closed_lines() == 0 {
            return false;
        }
        let fresh = BlockWriter::with_key(self.writer.key());
        let writer = std::mem::replace(&mut self.writer, fresh);
        self.ready.push(Block::from_writer(writer));
        self.piece_base = 0;
        self.style_cache = [None; STYLE_CACHE_SLOTS];
        report.blocks_sealed = report.blocks_sealed.saturating_add(1);
        true
    }

    /// Starts the open line from a decoded line: text, runs re-interned in this writer's
    /// palette, counts and flags (the ASCII, simple and link bits go back into the open-line
    /// fields `close_open` reads).
    fn load(&mut self, line: &FrozenLine, report: &mut FreezeReport) {
        let has = |f: LineFlags| line.flags.has(f);
        // A decoded line is never split: if its runs could pass the palette cap, start a fresh block first.
        if self.writer.palette_len().saturating_add(line.runs.len()) > PALETTE_CAP {
            self.seal(report);
        }
        let base = line
            .flags
            .without(LineFlags::ASCII)
            .without(LineFlags::SIMPLE_WIDTH)
            .without(LineFlags::HAS_LINK);
        self.start_line(base, report);
        self.writer
            .text_mut()
            .extend_from_slice(line.text.as_bytes());
        let (mut prev, mut last_idx, mut runs) = (0_u32, 0_u32, 0_u32);
        for r in &line.runs {
            let link = match &r.link {
                Some(l) => self.writer.intern_link(l.id.as_deref(), &l.uri),
                None => 0,
            };
            let idx = self.writer.intern_style(r.style, link, r.semantic);
            self.writer.push_run_raw(r.start.saturating_sub(prev), idx);
            prev = r.start;
            last_idx = idx;
            runs = runs.saturating_add(1);
        }
        if let Some(l) = self.line.as_mut() {
            l.cells = line.cells;
            l.runs = runs;
            l.last_start = (runs > 0).then_some(prev);
            l.last_idx = last_idx;
            l.ascii = has(LineFlags::ASCII);
            l.simple = has(LineFlags::SIMPLE_WIDTH);
            l.has_link = has(LineFlags::HAS_LINK);
        }
    }

    /// Appends a decoded line as a closed line (sealing when a limit is reached).
    pub(crate) fn push_decoded(&mut self, line: &FrozenLine, report: &mut FreezeReport) {
        self.close_open(false, LineFlags::empty(), report);
        self.load(line, report);
        self.close_open(false, LineFlags::empty(), report);
    }

    /// Makes `line` the open line; its trailing blanks are kept (reads trim them) because the
    /// keep point is the whole line.
    pub(crate) fn reopen(&mut self, line: &FrozenLine, report: &mut FreezeReport) {
        self.close_open(false, LineFlags::empty(), report);
        self.load(line, report);
        self.snapshot_keep();
    }

    /// Closes one empty hard line.
    pub(crate) fn push_blank_hard(&mut self, report: &mut FreezeReport) {
        self.close_open(false, LineFlags::empty(), report);
        self.start_line(LineFlags::empty(), report);
        self.close_open(false, LineFlags::empty(), report);
    }

    fn cut_piece(&mut self, report: &mut FreezeReport) {
        let Some(line) = self.line.as_ref() else {
            return;
        };
        let inherit = line.flags.without(LineFlags::KITTY_PLACEHOLDER).bits()
            & (LineFlags::LEGACY_WIDTH.bits() | LineFlags::NO_REFLOW.bits());
        let carry = LineFlags::from_bits(inherit).unwrap_or_default();
        self.close_open(false, LineFlags::CONTINUES, report);
        report.pieces_cut = report.pieces_cut.saturating_add(1);
        self.start_line(carry, report);
    }

    /// Ends the open line as a piece, seals the block and starts the next piece in a new one.
    fn cut_and_seal(&mut self, report: &mut FreezeReport) {
        let Some(line) = self.line.as_ref() else {
            return;
        };
        let inherit = line.flags.without(LineFlags::KITTY_PLACEHOLDER).bits()
            & (LineFlags::LEGACY_WIDTH.bits() | LineFlags::NO_REFLOW.bits());
        let carry = LineFlags::from_bits(inherit).unwrap_or_default();
        self.close_open(false, LineFlags::CONTINUES, report);
        report.pieces_cut = report.pieces_cut.saturating_add(1);
        self.seal(report);
        self.start_line(carry, report);
    }

    fn snapshot_keep(&mut self) {
        let text_len = self.writer.open_text_len();
        let run_bytes = self.writer.open_run_bytes();
        if let Some(l) = self.line.as_mut() {
            l.keep = Keep {
                text_len,
                cells: l.cells,
                runs: l.runs,
                run_bytes,
            };
        }
    }

    /// Appends one pending row to the open line, closing the previous line first when the row
    /// does not continue it, and closing this one when the row does not wrap.
    pub(crate) fn append_row(&mut self, row: &Row, tables: &Tables, report: &mut FreezeReport) {
        if self.stage_row(row) {
            report.lines_closed = report.lines_closed.saturating_add(1);
            report.simple_rows = report.simple_rows.saturating_add(1);
            self.flush_over_budget(report);
            return;
        }
        let flags = row.flags();
        if !(self.line.is_some() && flags.wrap_continuation()) {
            self.close_open(true, LineFlags::empty(), report);
        }
        if self.line.is_none() {
            self.start_line(first_row_flags(flags), report);
        }
        let cells = row.cells();
        let keep = keep_end(cells, row.extent());
        self.append_cells(row, 0, keep, tables, report);
        self.snapshot_keep();
        if flags.wrap() {
            self.append_cells(row, keep, cells.len(), tables, report);
        } else {
            self.close_open(false, LineFlags::empty(), report);
        }
    }

    fn append_cells(
        &mut self,
        row: &Row,
        lo: usize,
        hi: usize,
        tables: &Tables,
        report: &mut FreezeReport,
    ) {
        let Some(span) = row.cells().get(lo..hi) else {
            return;
        };
        let flags = row.flags();
        let simple_row =
            flags.simple() && (!flags.wrap() || usize::from(row.extent()) == row.cells().len());
        if simple_row && self.fits(span.len()) {
            self.append_simple(span, row.text_style(), tables, report);
            report.simple_rows = report.simple_rows.saturating_add(1);
            return;
        }
        if self.limits.use_row_encoder {
            self.append_runs(row, span, tables, report);
            return;
        }
        let mut done = 0;
        // `append_run` keeps its last style across the span, so no palette cut may fall inside it: it runs
        // only while the palette has room for a new entry per cell.
        if self.fits_run(span.len())
            && self.writer.palette_len().saturating_add(span.len()) <= PALETTE_CAP
        {
            done = self.append_run(span, tables, report);
            report.run_cells = report
                .run_cells
                .saturating_add(u64::try_from(done).unwrap_or(u64::MAX));
        }
        for cell in span.get(done..).unwrap_or(&[]) {
            self.append_cell(cell, tables, report);
        }
    }

    /// Appends the span `row.cells()[lo..]` (`span`) run by run, taking whatever a limit or a cluster leaves
    /// to the per-cell path: a run is a stretch of cells with one style and mark, whose text is encoded in one
    /// loop after a single style lookup.
    fn append_runs(
        &mut self,
        row: &Row,
        span: &[Cell],
        tables: &Tables,
        report: &mut FreezeReport,
    ) {
        let flags = row.flags();
        if !flags.grapheme()
            && !flags.has_wide()
            && !flags.has_spacer_head()
            && self.fits_run(span.len())
            // Room for a new entry per cell: no palette cut can fall inside the row.
            && self.writer.palette_len().saturating_add(span.len()) <= PALETTE_CAP
            && self.append_narrow(row, span, tables, report)
        {
            report.run_cells = report
                .run_cells
                .saturating_add(u64::try_from(span.len()).unwrap_or(u64::MAX));
            return;
        }
        // A default-style `PLAIN_TEXT` row has no cluster and one key (blank cells included): its run needs no
        // key check.
        let keyed = !(flags.plain_text() && row.text_style() == StyleId::DEFAULT);
        let mut done = 0_usize;
        while done < span.len() && self.fits_run(span.len().saturating_sub(done)) {
            let rest = span.get(done..).unwrap_or(&[]);
            let (taken, ran) = if keyed {
                self.run::<true>(rest, tables, report)
            } else {
                self.run::<false>(rest, tables, report)
            };
            done = done.saturating_add(taken);
            report.run_cells = report
                .run_cells
                .saturating_add(u64::try_from(taken).unwrap_or(u64::MAX));
            if !ran {
                // A cluster: the per-cell path takes it, then the loop resumes.
                let Some(cell) = span.get(done) else { break };
                self.append_cell(cell, tables, report);
                done = done.saturating_add(1);
            }
        }
        for cell in span.get(done..).unwrap_or(&[]) {
            self.append_cell(cell, tables, report);
        }
    }

    /// Appends a span of narrow cells (no wide cell, spacer or cluster, and no palette cut possible) as one text
    /// block, then records its style runs. `false` leaves everything unchanged: a cluster is among the cells.
    fn append_narrow(
        &mut self,
        row: &Row,
        span: &[Cell],
        tables: &Tables,
        report: &mut FreezeReport,
    ) -> bool {
        let or = content_or(span);
        if or & 0x8000_0000 != 0 {
            return false;
        }
        let Some(line) = self.line.as_mut() else {
            return false;
        };
        let base = line.cells;
        let mut acc = Acc {
            cells: base,
            ascii: line.ascii,
            simple: line.simple,
        };
        encode_narrow(self.writer.text_mut(), span, or, &mut acc);
        line.ascii = acc.ascii;
        line.simple = acc.simple;
        // The runs, each noted at the cell count before it as the per-cell path would. A default-style `PLAIN_TEXT`
        // row is one run; any other row changes key wherever its cells do.
        let mut note = |this: &mut OpenTail, at: usize, cell: &Cell| {
            if let Some(line) = this.line.as_mut() {
                line.cells = base.saturating_add(u32::try_from(at).unwrap_or(u32::MAX));
            }
            this.note_style(cell.style(), cell.semantic(), tables, report);
        };
        if row.flags().plain_text() && row.text_style() == StyleId::DEFAULT {
            if let Some(first) = span.first() {
                note(self, 0, first);
            }
        } else {
            let mut cur = None;
            for (at, cell) in span.iter().enumerate() {
                let key = cell_key(cell);
                if cur != Some(key) {
                    cur = Some(key);
                    note(self, at, cell);
                }
            }
        }
        if let Some(line) = self.line.as_mut() {
            line.cells = acc.cells;
        }
        true
    }

    /// Encodes the leading run of `cells`: skips leading spacers, notes the style once, writes the text of the
    /// stretch with that style. Returns the cells taken and whether the run reached the end of its key (`false`
    /// when a cluster stopped it before any cell).
    fn run<const KEYED: bool>(
        &mut self,
        cells: &[Cell],
        tables: &Tables,
        report: &mut FreezeReport,
    ) -> (usize, bool) {
        let skipped = cells
            .iter()
            .take_while(|c| matches!(c.wide(), Wide::SpacerTail | Wide::SpacerHead))
            .count();
        let Some(first) = cells.get(skipped) else {
            return (skipped, true);
        };
        if first.cluster_index().is_some() {
            return (skipped, false);
        }
        self.note_style(first.style(), first.semantic(), tables, report);
        let Some(line) = self.line.as_mut() else {
            return (skipped, false);
        };
        let mut acc = Acc {
            cells: line.cells,
            ascii: line.ascii,
            simple: line.simple,
        };
        let rest = cells.get(skipped..).unwrap_or(&[]);
        let text = self.writer.text_mut();
        text.reserve(rest.len().saturating_mul(4));
        let n = encode_cells::<KEYED>(
            text,
            rest,
            cell_key(first),
            tables.clusters_refused(),
            &mut acc,
        );
        line.cells = acc.cells;
        line.ascii = acc.ascii;
        line.simple = acc.simple;
        (skipped.saturating_add(n), true)
    }

    /// Whether `cells` plain scalars cannot reach a limit: each adds at most 4 text bytes and one style run of
    /// at most `RUN_ENTRY_BYTES` (two varints).
    fn fits_run(&self, cells: usize) -> bool {
        self.writer
            .open_text_len()
            .saturating_add(cells.saturating_mul(4))
            <= self.limits.max_line_bytes
            && self
                .piece_payload()
                .saturating_add(cells.saturating_mul(RUN_CELL_BYTES))
                .saturating_add(PIECE_SLACK_BYTES)
                <= PIECE_PAYLOAD_BYTES
    }

    /// Appends the leading plain scalars of a span that `fits_run` cleared, up to the first cluster, and returns
    /// how many cells it took: scalars go straight to the text and the style is noted only when it changes. A
    /// cluster can be long and cuts pieces, so the caller finishes the span on the per-cell path.
    fn append_run(&mut self, span: &[Cell], tables: &Tables, report: &mut FreezeReport) -> usize {
        let mut last: Option<(StyleId, Semantic)> = None;
        let mut taken = 0_usize;
        let refused = tables.clusters_refused();
        for cell in span {
            let wide = cell.wide();
            if matches!(wide, Wide::SpacerTail | Wide::SpacerHead) {
                taken = taken.saturating_add(1);
                continue;
            }
            if cell.cluster_index().is_some() {
                break;
            }
            taken = taken.saturating_add(1);
            let key = (cell.style(), cell.semantic());
            if last != Some(key) {
                self.note_style(key.0, key.1, tables, report);
                last = Some(key);
            }
            let cells = if wide == Wide::Wide { 2 } else { 1 };
            let (ascii, simple) = match cell.scalar() {
                Some(c) => {
                    let ascii = push_scalar(self.writer.text_mut(), c);
                    if cells == 2 && refused {
                        pad_wide(self.writer.text_mut(), c);
                    }
                    (
                        ascii,
                        cells == 1 && matches!(c, ' '..='~' | '\u{A0}'..='\u{FF}'),
                    )
                }
                None => {
                    self.writer.text_mut().push(b' ');
                    if cells == 2 && refused {
                        self.writer.text_mut().push(b' ');
                    }
                    (true, cells == 1)
                }
            };
            if let Some(line) = self.line.as_mut() {
                line.cells = line.cells.saturating_add(cells);
                line.ascii &= ascii;
                line.simple &= simple;
            }
        }
        debug_assert!(self.writer.open_text_len() <= self.limits.max_line_bytes);
        debug_assert!(self.piece_payload() <= PIECE_PAYLOAD_BYTES);
        taken
    }

    /// Appends the cells of a SIMPLE row: ASCII scalars and empty cells, all in the row's one style.
    fn append_simple(
        &mut self,
        span: &[Cell],
        style: StyleId,
        tables: &Tables,
        report: &mut FreezeReport,
    ) {
        // A default row only needs a run when the line is currently inside a styled run.
        let in_run = self.line.as_ref().is_some_and(|l| l.last_idx != 0);
        if (style != StyleId::DEFAULT || in_run) && !span.is_empty() {
            self.note_style(style, Semantic::None, tables, report);
        }
        let Some(line) = self.line.as_mut() else {
            return;
        };
        let text = self.writer.text_mut();
        // A SIMPLE row holds ASCII scalars and empty cells only, so the scalar's low byte is the character
        // and zero is a blank.
        let at = text.len();
        text.resize(at.saturating_add(span.len()), b' ');
        if let Some(out) = text.get_mut(at..) {
            for (byte, cell) in out.iter_mut().zip(span) {
                let bits = cell.content().bits();
                if let Some(b) = u8::try_from(bits).ok().filter(|&b| b != 0) {
                    *byte = b;
                }
            }
        }
        line.cells = line
            .cells
            .saturating_add(u32::try_from(span.len()).unwrap_or(u32::MAX));
    }

    /// Palette index of the cell's style and mark (0 for the default), interning its link too.
    fn palette_index(
        &mut self,
        style: StyleId,
        semantic: Semantic,
        tables: &Tables,
        report: &mut FreezeReport,
    ) -> (u32, bool) {
        let slot = usize::from(style.get())
            .checked_rem(STYLE_CACHE_SLOTS)
            .unwrap_or(0);
        if let Some(&Some((s, m, idx, linked))) = self.style_cache.get(slot) {
            if s == style && m == semantic {
                return (idx, linked);
            }
        }
        let epoch = tables.epoch();
        if let Some(hit) = self.writer.memo_get(style.get(), semantic, epoch) {
            return hit;
        }
        self.palette_intern(style, semantic, tables, report)
    }

    /// Interns a style the cache and the memo do not know into the writer's palette, with its link.
    // Kept out of line: its retry loop and piece cut would keep the cache and memo hits of every run
    // from inlining.
    #[inline(never)]
    fn palette_intern(
        &mut self,
        style: StyleId,
        semantic: Semantic,
        tables: &Tables,
        report: &mut FreezeReport,
    ) -> (u32, bool) {
        debug_assert!(
            self.line.is_some(),
            "a palette lookup belongs to an open line"
        );
        let epoch = tables.epoch();
        let slot = usize::from(style.get())
            .checked_rem(STYLE_CACHE_SLOTS)
            .unwrap_or(0);
        let st = tables.style(style);
        // Two tries at most: a fresh block's palette is empty, so the second always has room.
        let mut interned = None;
        for _ in 0..2 {
            let (link, linked) = match tables.link(st.link) {
                Some(l) => (
                    self.writer.intern_link_from(l.id, l.uri, st.link.get()),
                    true,
                ),
                None => (0, false),
            };
            if let Some(idx) = self.writer.intern_style_capped(st, link, semantic) {
                interned = Some((idx, linked));
                break;
            }
            // The palette is full: end this piece, seal the block and retry in a fresh, empty one.
            self.cut_and_seal(report);
        }
        // Nothing interned (unreachable with an empty palette): remember nothing.
        let Some((idx, linked)) = interned else {
            return (0, false);
        };
        self.writer
            .memo_set(style.get(), semantic, epoch, idx, linked);
        if let Some(entry) = self.style_cache.get_mut(slot) {
            *entry = Some((style, semantic, idx, linked));
        }
        (idx, linked)
    }

    /// Records a run when the style differs from the previous cell's.
    fn note_style(
        &mut self,
        style: StyleId,
        semantic: Semantic,
        tables: &Tables,
        report: &mut FreezeReport,
    ) {
        let (idx, linked) = self.palette_index(style, semantic, tables, report);
        let Some(line) = self.line.as_mut() else {
            return;
        };
        line.has_link |= linked;
        if idx == line.last_idx {
            return;
        }
        let delta = match line.last_start {
            None => line.cells,
            Some(prev) => line.cells.saturating_sub(prev),
        };
        self.writer.push_run_raw(delta, idx);
        line.runs = line.runs.saturating_add(1);
        line.last_start = Some(line.cells);
        line.last_idx = idx;
    }

    fn append_cell(&mut self, cell: &Cell, tables: &Tables, report: &mut FreezeReport) {
        // The common cell, one printable ASCII scalar, skips the scratch buffer.
        if cell.wide() == Wide::Narrow {
            if let Some(byte) = cell
                .scalar()
                .filter(|c| matches!(c, ' '..='~'))
                .and_then(|c| u8::try_from(c).ok())
            {
                if !self.fits(1) {
                    self.cut_piece(report);
                }
                self.note_style(cell.style(), cell.semantic(), tables, report);
                if let Some(line) = self.line.as_mut() {
                    self.writer.text_mut().push(byte);
                    line.cells = line.cells.saturating_add(1);
                }
                return;
            }
        }
        self.scratch.clear();
        let em = emit_cell(&mut self.scratch, cell, tables);
        if !self.fits(self.scratch.len()) {
            self.cut_piece(report);
        }
        if em.cells > 0 {
            self.note_style(cell.style(), cell.semantic(), tables, report);
        }
        let Some(line) = self.line.as_mut() else {
            return;
        };
        self.writer.text_mut().extend_from_slice(&self.scratch);
        line.cells = line.cells.saturating_add(em.cells);
        line.ascii &= em.ascii;
        line.simple &= em.simple;
    }
}

/// Grows `v` to hold `add` more elements: doubling, but not past `limit` elements unless `add` needs it.
fn reserve_capped<T>(v: &mut Vec<T>, add: usize, limit: usize) {
    let need = v.len().saturating_add(add);
    if need <= v.capacity() {
        return;
    }
    let target = need
        .max(v.capacity().saturating_mul(2))
        .min(limit.max(need));
    // A refused reserve falls through: the push below then grows (or aborts) as it always did.
    let _ = v.try_reserve_exact(target.saturating_sub(v.len()));
}

fn plain_flags() -> LineFlags {
    LineFlags::empty()
        .with(LineFlags::ASCII)
        .with(LineFlags::SIMPLE_WIDTH)
}

impl OpenTail {
    /// See [`Frozen::debug_age_stage`](super::Frozen::debug_age_stage).
    pub(crate) fn debug_age_stage(&mut self, cut: u32) {
        if self.stage_ends.is_empty() && self.stage_text.is_empty() {
            self.stage_cut = cut;
        }
    }

    /// Staged lines not yet encoded.
    pub(crate) fn staged_lines(&self) -> usize {
        self.stage_ends.len().saturating_sub(self.stage_head)
    }

    /// Bytes the staged lines hold: their text plus four per line for the end offset, so a flood of blank
    /// lines is bounded too.
    pub(crate) fn staged_bytes(&self) -> u64 {
        let end = self.stage_ends.last().copied().unwrap_or(self.stage_cut);
        let head = self
            .stage_head
            .checked_sub(1)
            .and_then(|i| self.stage_ends.get(i))
            .copied()
            .unwrap_or(self.stage_cut);
        let lines = u64::try_from(self.staged_lines()).unwrap_or(u64::MAX);
        u64::from(end.saturating_sub(head)).saturating_add(lines.saturating_mul(4))
    }

    /// Bounds of staged line `j` (an absolute index into `stage_ends`) in `stage_text`.
    fn stage_bounds(&self, j: usize) -> Option<(usize, usize)> {
        let cut = usize::try_from(self.stage_cut).ok()?;
        let end = usize::try_from(*self.stage_ends.get(j)?).ok()?;
        let start = match j.checked_sub(1) {
            None => cut,
            Some(p) => usize::try_from(*self.stage_ends.get(p)?).ok()?,
        };
        Some((start.checked_sub(cut)?, end.checked_sub(cut)?))
    }

    /// Whether `keep` text bytes may become a plain line without a piece cut.
    fn fits_plain(&self, keep: usize) -> bool {
        keep <= self.limits.max_line_bytes
            && keep.saturating_add(PIECE_SLACK_BYTES) <= PIECE_PAYLOAD_BYTES
    }

    /// Narrows a hard, SIMPLE, default-style, unmarked row into the stage. `false` leaves everything unchanged.
    pub(crate) fn stage_row(&mut self, row: &Row) -> bool {
        let flags = row.flags();
        if self.limits.max_staged_bytes == 0
            || !self.limits.use_simple_flag
            || self.line.is_some()
            || !flags.simple()
            || flags.wrap()
            || flags.wrap_continuation()
            || row.text_style() != StyleId::DEFAULT
            || first_row_flags(flags).bits() != 0
        {
            return false;
        }
        let keep = keep_end(row.cells(), row.extent());
        let Some(span) = row.cells().get(..keep) else {
            return false;
        };
        if !self.fits_plain(keep) {
            return false;
        }
        let abs = usize::try_from(self.stage_cut)
            .unwrap_or(usize::MAX)
            .saturating_add(self.stage_text.len())
            .saturating_add(keep);
        let Some(end) = u32::try_from(abs).ok() else {
            return false;
        };
        narrow_simple(span, &mut self.stage_text);
        self.stage_ends.push(end);
        true
    }

    /// Encodes up to `max_lines` of the oldest staged lines into the writer, sealing as the limits say.
    pub(crate) fn flush_stage(&mut self, max_lines: usize, report: &mut FreezeReport) {
        self.flush_down(max_lines, None, report);
    }

    /// As `flush_stage`, and stops once the stage holds at most `floor` bytes when one is given.
    fn flush_down(&mut self, max_lines: usize, floor: Option<u64>, report: &mut FreezeReport) {
        let mut n = 0_usize;
        while n < max_lines
            && self.stage_head < self.stage_ends.len()
            && floor.is_none_or(|f| self.staged_bytes() > f)
        {
            let Some((start, end)) = self.stage_bounds(self.stage_head) else {
                break;
            };
            let Some(text) = self.stage_text.get(start..end) else {
                break;
            };
            self.writer.text_mut().extend_from_slice(text);
            let cells = u32::try_from(text.len()).unwrap_or(u32::MAX);
            self.writer.close_line(cells, plain_flags(), 0);
            self.stage_head = self.stage_head.saturating_add(1);
            report.lines_encoded = report.lines_encoded.saturating_add(1);
            n = n.saturating_add(1);
            self.seal_if_due(report);
        }
        self.compact_stage();
    }

    /// Bytes the encoded prefix of the stage still occupies: its text plus four per line.
    fn stage_dead_bytes(&self) -> u64 {
        let cut = self
            .stage_head
            .checked_sub(1)
            .and_then(|i| self.stage_ends.get(i))
            .copied()
            .unwrap_or(0);
        u64::from(cut.saturating_sub(self.stage_cut)).saturating_add(
            u64::try_from(self.stage_head)
                .unwrap_or(u64::MAX)
                .saturating_mul(4),
        )
    }

    /// Drops the encoded prefix of the stage once it is all of it, or once it passes a quarter of the
    /// budget: live bytes (at most the budget) plus that prefix then stay within 1.25 times the budget.
    fn compact_stage(&mut self) {
        let budget = u64::try_from(self.limits.max_staged_bytes).unwrap_or(u64::MAX);
        if self.stage_head >= self.stage_ends.len() {
            self.stage_text.clear();
            self.stage_ends.clear();
            self.stage_cut = 0;
            self.stage_head = 0;
        } else if self.stage_dead_bytes() > budget / 4 {
            let cut = self
                .stage_head
                .checked_sub(1)
                .and_then(|i| self.stage_ends.get(i))
                .copied()
                .unwrap_or(0);
            let dropped = usize::try_from(cut.saturating_sub(self.stage_cut)).unwrap_or(0);
            self.stage_text.drain(..dropped);
            self.stage_ends.drain(..self.stage_head);
            self.stage_cut = cut;
            self.stage_head = 0;
        }
    }

    /// Makes room for `text` more text bytes and `ends` more line ends. Growth doubles but never passes 1.25
    /// times the budget (the live bytes plus the dead prefix `compact_stage` allows), so the real
    /// capacity stays near the budget instead of the next power of two above it.
    fn reserve_stage(&mut self, text: usize, ends: usize) {
        let limit = self
            .limits
            .max_staged_bytes
            .saturating_add(self.limits.max_staged_bytes / 4);
        reserve_capped(&mut self.stage_text, text, limit);
        reserve_capped(&mut self.stage_ends, ends, limit / 4);
    }

    /// Encodes the stage down to 7/8 of its budget when it is over it.
    fn flush_over_budget(&mut self, report: &mut FreezeReport) {
        let budget = u64::try_from(self.limits.max_staged_bytes).unwrap_or(u64::MAX);
        if self.staged_bytes() > budget {
            let target = budget.saturating_sub(budget / 8);
            self.flush_down(usize::MAX, Some(target), report);
        }
    }

    fn seal_if_due(&mut self, report: &mut FreezeReport) {
        if self.writer.closed_lines() >= self.limits.seal_lines
            || self.writer.closed_payload_len() >= self.limits.seal_payload
        {
            self.seal(report);
        }
    }
}
