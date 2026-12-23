//! A screen read as lines: sealed history, the closed tail, the open line, pending rows and the
//! live rows, at one instant.

use super::locate::offset_at_row;
use super::space::{Got, LineSpace, LineText};
use super::types::{WidthProgress, WidthStep};
use super::BlockCache;
use crate::storage::block::LineFlags;
use crate::storage::codec::BlockCodec;
use crate::storage::freeze::id_of;
use crate::storage::freeze::{emit_cell, keep_end};
use crate::storage::grid::{RowFlags, RowPrompt, RowView};
use crate::storage::history::{HistoryView, ReadError};
use crate::storage::ids::{LineId, Pos};
use crate::storage::screen::Screen;
use crate::storage::tables::Tables;
use crate::sync::Arc;

/// The lines of a screen as owned values: the published blocks plus the text of everything not
/// sealed yet. It holds no budget and no snapshot slot; it is for one chain of reads.
pub struct ScreenLines {
    view: Arc<HistoryView>,
    codec: Arc<dyn BlockCodec>,
    /// Id of `mem[0]`; a bounded copy starts inside the tail.
    mem_first: u64,
    mem: Vec<LineText>,
}

impl ScreenLines {
    pub(crate) fn space(&self) -> LineSpace<'_> {
        LineSpace {
            list: &self.view.list,
            first: self.view.first_line,
            sealed_end: self.view.sealed_end,
            mem_first: self.mem_first,
            mem: &self.mem,
            codec: &*self.codec,
            index: &self.view.index,
            view_id: self.view.id,
        }
    }

    /// The position `row` rows below the top of the first copied line, at `width`; `None` past
    /// the copy. For a copy that starts at the open line, the rows are counted from there.
    pub fn pos_at_copied_row(&self, width: u16, row: u64) -> Option<Pos> {
        let mut at = 0_u64;
        for (i, l) in self.mem.iter().enumerate() {
            let rows = u64::from(Got::Mem(l).rows(width));
            let next = at.saturating_add(rows);
            if row < next {
                let k = u32::try_from(row.saturating_sub(at)).unwrap_or(u32::MAX);
                let id = self
                    .mem_first
                    .saturating_add(u64::try_from(i).unwrap_or(u64::MAX));
                return Some(Pos {
                    line: id_of(id),
                    off: offset_at_row(l, width, k),
                });
            }
            at = next;
        }
        None
    }

    /// Scans the sealed blocks not yet exact at `width` within `step`.
    pub fn advance_widths(
        &self,
        width: u16,
        step: WidthStep,
        cache: &mut BlockCache,
    ) -> WidthProgress {
        super::advance_view(&self.view, &*self.codec, cache, width, step, false)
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
            keep_end(row.cells, row.extent, self.tables)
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
fn is_blank(row: &RowView<'_>, tables: &Tables) -> bool {
    !(row.flags.wrap() || row.flags.wrap_continuation())
        && row.cells.iter().all(|c| c.is_empty(tables))
}

impl Screen {
    /// The screen's lines at this instant, text of the whole unsealed part copied: history, the
    /// closed tail, the open line, pending rows and live rows (trailing blank rows are not
    /// lines). The copy is as large as the tail; readers of one line use [`Screen::lines_from`].
    /// `Err(NotReady)` only when a reserve fails.
    pub fn lines(&self, tables: &Tables) -> Result<ScreenLines, ReadError> {
        self.lines_from(tables, self.frozen.first_line(), usize::MAX)
    }

    /// Like [`Screen::lines`], but the unsealed part is copied from line `first` on and stops
    /// once `max_bytes` of text and line records are spent (the line at `first` is always
    /// copied). Lines before the copy and past a cut read as absent; the open line, pending and
    /// live rows are copied only when the closed tail went in whole. Row positions of the result
    /// are not meaningful: use it to read lines by id.
    pub fn lines_from(
        &self,
        tables: &Tables,
        first: LineId,
        max_bytes: usize,
    ) -> Result<ScreenLines, ReadError> {
        let (view, codec) = self.frozen.reader_parts();
        let mut mem: Vec<LineText> = Vec::new();
        let (mem_first, whole) = self
            .frozen
            .tail_texts_from(first.get(), max_bytes, &mut mem)
            .ok_or(ReadError::NotReady)?;
        if !whole {
            return Ok(ScreenLines {
                view,
                codec,
                mem_first,
                mem,
            });
        }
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
            let row = RowView {
                cells: self.grid.row_cells(r),
                flags: self.grid.row_flags(r),
                extent: self.grid.row_extent(r),
            };
            !is_blank(&row, tables)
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
        Ok(ScreenLines {
            view,
            codec,
            mem_first,
            mem,
        })
    }

    /// Scans the sealed blocks not yet exact at `width` within `step`; the maintenance timer's
    /// entry. Uses the screen's own block cache.
    pub fn advance_widths(&mut self, width: u16, step: WidthStep) -> WidthProgress {
        self.frozen.advance_widths(width, step)
    }
}
