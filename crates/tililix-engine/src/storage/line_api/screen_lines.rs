//! A screen read as lines: sealed history, the closed tail, the open line, pending rows and the
//! live rows, at one instant.

use super::space::{LineSpace, LineText};
use super::types::{WidthProgress, WidthStep};
use super::BlockCache;
use crate::storage::block::LineFlags;
use crate::storage::cell::Cell;
use crate::storage::codec::BlockCodec;
use crate::storage::freeze::{emit_cell, keep_end};
use crate::storage::grid::{RowFlags, RowPrompt, RowView};
use crate::storage::history::{HistoryView, ReadError};
use crate::storage::screen::Screen;
use crate::storage::tables::Tables;
use crate::sync::Arc;

/// The lines of a screen as owned values: the published blocks plus the text of everything not
/// sealed yet. It holds no budget and no snapshot slot; it is for one chain of reads.
pub struct ScreenLines {
    view: Arc<HistoryView>,
    codec: Arc<dyn BlockCodec>,
    mem: Vec<LineText>,
}

impl ScreenLines {
    pub(crate) fn space(&self) -> LineSpace<'_> {
        LineSpace {
            list: &self.view.list,
            first: self.view.first_line,
            sealed_end: self.view.sealed_end,
            mem: &self.mem,
            codec: &*self.codec,
            index: &self.view.index,
        }
    }

    /// Scans the sealed blocks not yet exact at `width` within `step`.
    pub fn advance_widths(
        &self,
        width: u16,
        step: WidthStep,
        cache: &mut BlockCache,
    ) -> WidthProgress {
        super::source::advance_blocks(&self.view.list, &*self.codec, cache, width, step)
    }
}

/// The flags of the first row of a line, as the freezer stores them.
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

/// Joins rows into lines with the freezer's rules: a row continues the open line when it is a
/// wrap continuation, a row that does not wrap closes it, trailing blanks of a hard row trim.
struct Joiner<'t> {
    tables: &'t Tables,
    lines: Vec<LineText>,
    cur: Option<(Vec<u8>, u32, LineFlags)>,
}

impl Joiner<'_> {
    fn close(&mut self) -> Option<()> {
        if let Some((bytes, cells, flags)) = self.cur.take() {
            self.lines.try_reserve(1).ok()?;
            self.lines.push(LineText {
                text: String::from_utf8(bytes)
                    .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
                cells,
                flags,
            });
        }
        Some(())
    }

    fn feed(&mut self, row: RowView<'_>) -> Option<()> {
        if !(self.cur.is_some() && row.flags.wrap_continuation()) {
            self.close()?;
            self.cur = Some((Vec::new(), 0, first_row_flags(row.flags)));
        }
        let upto = if row.flags.wrap() {
            row.cells.len()
        } else {
            keep_end(row.cells, row.extent)
        };
        let span = row.cells.get(..upto)?;
        let (bytes, cells, _) = self.cur.as_mut()?;
        bytes.try_reserve(span.len()).ok()?;
        for cell in span {
            let em = emit_cell(bytes, cell, self.tables);
            *cells = cells.saturating_add(em.cells);
        }
        if !row.flags.wrap() {
            self.close()?;
        }
        Some(())
    }
}

/// Whether a live row holds nothing and links to no other.
fn is_blank(row: &RowView<'_>) -> bool {
    !(row.flags.wrap() || row.flags.wrap_continuation())
        && row.cells.iter().all(|c| *c == Cell::EMPTY)
}

impl Screen {
    /// The screen's lines at this instant, text of the unsealed part copied: history, the open
    /// line, pending rows and live rows (trailing blank rows are not lines). `Err(NotReady)`
    /// only when a reserve fails.
    pub fn lines(&self, tables: &Tables) -> Result<ScreenLines, ReadError> {
        let (view, codec) = self.frozen.reader_parts();
        let mut mem: Vec<LineText> = Vec::new();
        self.frozen
            .tail_texts(&mut mem)
            .ok_or(ReadError::NotReady)?;
        let mut j = Joiner {
            tables,
            lines: Vec::new(),
            cur: None,
        };
        if let Some(open) = self.frozen.open_text() {
            j.cur = Some((open.text.into_bytes(), open.cells, open.flags));
        }
        for row in self.pending.iter() {
            j.feed(row.view()).ok_or(ReadError::NotReady)?;
        }
        let last = (0..self.grid.rows()).rev().find(|&r| {
            !is_blank(&RowView {
                cells: self.grid.row_cells(r),
                flags: self.grid.row_flags(r),
                extent: self.grid.row_extent(r),
            })
        });
        if let Some(last) = last {
            for r in 0..=last {
                j.feed(RowView {
                    cells: self.grid.row_cells(r),
                    flags: self.grid.row_flags(r),
                    extent: self.grid.row_extent(r),
                })
                .ok_or(ReadError::NotReady)?;
            }
        }
        j.close().ok_or(ReadError::NotReady)?;
        mem.try_reserve(j.lines.len())
            .map_err(|_| ReadError::NotReady)?;
        mem.append(&mut j.lines);
        Ok(ScreenLines { view, codec, mem })
    }

    /// Scans the sealed blocks not yet exact at `width` within `step`; the maintenance timer's
    /// entry. Uses the screen's own block cache.
    pub fn advance_widths(&mut self, width: u16, step: WidthStep) -> WidthProgress {
        self.frozen.advance_widths(width, step)
    }
}
