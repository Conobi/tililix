//! Row maps and byte location over a `LineSpace`.

use crate::sync::Arc;

use super::rows::{rows_by_cells, rows_of_line};
use super::space::{cell_place, Got, LineSpace};
use super::types::{LineCell, LineWindow, LocateLimits, LocateResume, Located, RowRef};
use super::BlockCache;
use crate::storage::block::LineFlags;
use crate::storage::freeze::id_of;
use crate::storage::history::ReadError;
use crate::storage::ids::{LineId, Pos};
use crate::storage::wrap::{Wrapped, CLUSTER_LIMITS};
use crate::unicode::clusters;

const PLACEHOLDER: char = '\u{10EEEE}';

impl LineSpace<'_> {
    /// The line holding row `row` (relative to `first`) and the row's index inside it.
    pub(crate) fn line_of_row(
        &self,
        width: u16,
        row: u64,
        cache: &mut BlockCache,
    ) -> Result<Option<(LineId, u32)>, ReadError> {
        let ix = self.index(width, cache, true)?;
        let abs = row.saturating_add(ix.base);
        let sealed_total = ix.ends.last().copied().unwrap_or(0);
        if abs < sealed_total {
            let b = ix.ends.partition_point(|&e| e <= abs);
            let Some(entry) = self.list.get(b) else {
                return Ok(None);
            };
            let mut at = if b == 0 {
                0
            } else {
                ix.ends.get(b.saturating_sub(1)).copied().unwrap_or(0)
            };
            let n = entry.block.line_count();
            let mut dec = None;
            for i in 0..n {
                let cells = entry.block.cells(i).unwrap_or(0);
                let flags = entry.block.flags(i).unwrap_or(LineFlags::empty());
                let rows = if let Some(known) = rows_by_cells(cells, flags, width) {
                    known
                } else {
                    if dec.is_none() {
                        dec = Some(
                            cache
                                .get(&entry.block, self.codec)
                                .map_err(|_| corrupt(entry))?,
                        );
                    }
                    let Some(d) = &dec else { break };
                    d.line(i)
                        .map_or(1, |l| rows_of_line(l.text, l.cells, l.flags, width))
                };
                let next = at.saturating_add(u64::from(rows));
                if abs < next {
                    let id = entry.start.saturating_add(u64::try_from(i).unwrap_or(0));
                    if id < self.first {
                        break;
                    }
                    return Ok(Some((
                        id_of(id),
                        u32::try_from(abs.saturating_sub(at)).unwrap_or(0),
                    )));
                }
                at = next;
            }
            return Ok(None);
        }
        let mut at = sealed_total;
        for (i, l) in self.mem.iter().enumerate() {
            let rows = u64::from(Got::Mem(l).rows(width));
            let next = at.saturating_add(rows);
            if abs < next {
                let id = self.mem_first.saturating_add(u64::try_from(i).unwrap_or(0));
                return Ok(Some((
                    id_of(id),
                    u32::try_from(abs.saturating_sub(at)).unwrap_or(0),
                )));
            }
            at = next;
        }
        Ok(None)
    }

    /// Row and column of `pos`; a position below the kept history is row 0.
    pub(crate) fn row_of(
        &self,
        width: u16,
        pos: Pos,
        cache: &mut BlockCache,
    ) -> Result<RowRef, ReadError> {
        let id = pos.line.get();
        if id < self.first {
            return Ok(RowRef { row: 0, col: 0 });
        }
        let Some(got) = self.line_free(id, cache)? else {
            return Err(ReadError::NotSealed {
                first_line: id_of(self.end()),
                end_line: id_of(self.end()),
            });
        };
        let ix = self.index(width, cache, true)?;
        let base = self.first_row_of(id, &ix, width, cache)?;
        let (r, c, _) = cell_place(&got, width, pos.off);
        Ok(RowRef {
            row: base.saturating_add(u64::from(r)),
            col: c,
        })
    }

    /// The position at `row`, `col`; `None` when the row does not exist.
    pub(crate) fn pos_at_row(
        &self,
        width: u16,
        row: u64,
        col: u16,
        cache: &mut BlockCache,
    ) -> Result<Option<Pos>, ReadError> {
        let Some((line, k)) = self.line_of_row(width, row, cache)? else {
            return Ok(None);
        };
        let Some(got) = self.line_free(line.get(), cache)? else {
            return Ok(None);
        };
        Ok(Some(Pos {
            line,
            off: cell_at(&got, width, k, col),
        }))
    }

    /// The lines a window of `rows` rows from `top_row` touches.
    pub(crate) fn view_lines(
        &self,
        width: u16,
        top_row: u64,
        rows: u16,
        cache: &mut BlockCache,
        out: &mut Vec<LineWindow>,
    ) -> Result<(), ReadError> {
        if rows == 0 {
            return Ok(());
        }
        let Some((mut line, mut k)) = self.line_of_row(width, top_row, cache)? else {
            return Ok(());
        };
        let mut left = u32::from(rows);
        while left > 0 {
            let Some(got) = self.line_free(line.get(), cache)? else {
                break;
            };
            let total = got.rows(width);
            let take = total.saturating_sub(k).min(left);
            out.try_reserve(1).map_err(|_| ReadError::BudgetTooLarge)?;
            out.push(LineWindow {
                line,
                first_off: cell_at(&got, width, k, 0),
                line_start: k == 0,
                line_end: k.saturating_add(take) >= total,
            });
            left = left.saturating_sub(take);
            line = line.saturating_add(1);
            k = 0;
        }
        Ok(())
    }

    /// Resolves ascending emitted-byte `offsets` of `line` to cells at `width`.
    ///
    /// Offsets index the joined text of `line` and the stored lines that continue it (the
    /// pieces a size limit cut a long line into): an offset past a piece's text goes to the next
    /// piece, and rows stay absolute. Without a continuation an offset past the end is placed at
    /// the end (ASCII) or refused with `BadResume`. Every piece visited is charged to the shared
    /// scan budget; an incomplete call returns in `next` the piece it reached and that piece's
    /// first byte in the joined text, and the caller resumes with `line = next.line` and the
    /// remaining offsets minus `next.byte`. A call always places its first offset and walks at
    /// least one piece, so resuming always makes progress however small the budget.
    pub(crate) fn locate(
        &self,
        width: u16,
        line: LineId,
        offsets: &[usize],
        lim: &LocateLimits,
        cache: &mut BlockCache,
        out: &mut Vec<LineCell>,
    ) -> Result<Located, ReadError> {
        if offsets.windows(2).any(|w| w.first() > w.get(1)) {
            return Err(ReadError::BadResume);
        }
        let id = line.get();
        out.try_reserve(offsets.len())
            .map_err(|_| ReadError::BudgetTooLarge)?;
        if id < self.first {
            out.extend(offsets.iter().map(|_| LineCell::Pruned));
            return Ok(Located {
                located: offsets.len(),
                complete: true,
                next: LocateResume::default(),
            });
        }
        let mut index = None;
        let (mut piece, mut base, mut done) = (id, 0_usize, 0_usize);
        let mut spent = Spent::default();
        let mut visited = 0_usize;
        while done < offsets.len() {
            let Some(got) = self.line_free(piece, cache)? else {
                return Err(ReadError::NotSealed {
                    first_line: id_of(self.end()),
                    end_line: id_of(self.end()),
                });
            };
            let len = emitted_len(&got);
            let joined = piece.saturating_add(1) < self.end() && self.continues(piece)?;
            let rest = offsets.get(done..).unwrap_or_default();
            let here = if joined {
                rest.partition_point(|&o| o.saturating_sub(base) < len)
            } else {
                rest.len()
            };
            if here == 0 {
                // A piece walked past: charged like the distance it covers, and the call stops
                // before it when the budget is gone. The first piece of a call is always walked,
                // so a resumed call (from `next`) advances at least one piece.
                let cost = skip_cost(&got, len);
                if visited > 0 && spent.units.saturating_add(cost) > lim.max_scan_bytes {
                    break;
                }
                spent.units = spent.units.saturating_add(cost);
                piece = piece.saturating_add(1);
                base = base.saturating_add(len);
                spent.prev = base;
                visited = visited.saturating_add(1);
                continue;
            }
            let ix = match &index {
                Some(ix) => Arc::clone(ix),
                None => {
                    let ix = self.index(width, cache, true)?;
                    index = Some(Arc::clone(&ix));
                    ix
                }
            };
            let row0 = self.first_row_of(piece, &ix, width, cache)?;
            let placed = place_in_piece(
                &got,
                width,
                row0,
                rest.get(..here).unwrap_or_default(),
                base,
                lim.max_scan_bytes,
                &mut spent,
                out,
            )?;
            done = done.saturating_add(placed);
            if placed < here {
                break;
            }
            piece = piece.saturating_add(1);
            base = base.saturating_add(len);
            visited = visited.saturating_add(1);
        }
        Ok(Located {
            located: done,
            complete: done == offsets.len(),
            next: LocateResume {
                line: piece,
                byte: base,
            },
        })
    }
}

/// Budget units a piece costs to walk past: ASCII text is eight bytes per unit, like the
/// distance between two placed offsets; other text must be scanned whole.
fn skip_cost(got: &Got<'_>, len: usize) -> usize {
    if got.text().is_ascii() {
        (len / 8).saturating_add(1)
    } else {
        len.max(1)
    }
}

/// Scan work a locate call has spent, over all the pieces it visits.
#[derive(Default)]
struct Spent {
    /// Units of the shared budget.
    units: usize,
    /// The last joined offset the ASCII path placed: the next one pays for the distance from it.
    prev: usize,
    /// Offsets placed by this call: the first is always placed, whatever it costs (bounded by
    /// one piece), so a caller that resumes from `next` always makes progress.
    placed: usize,
}

/// Places `offsets` (joined-text bytes; `base` is where this piece starts in it) in one stored
/// line, pushing a cell per offset placed; returns how many it placed before `budget` ran out.
#[allow(clippy::too_many_arguments)]
fn place_in_piece(
    got: &Got<'_>,
    width: u16,
    row0: u64,
    offsets: &[usize],
    base: usize,
    budget: usize,
    spent: &mut Spent,
    out: &mut Vec<LineCell>,
) -> Result<usize, ReadError> {
    let (text, mode) = (got.text(), got.mode());
    let mut done = 0_usize;
    if text.is_ascii() {
        for &joined in offsets {
            let off = joined.saturating_sub(base);
            let cost = (joined.saturating_sub(spent.prev) / 8).saturating_add(1);
            if spent.placed > 0 && spent.units.saturating_add(cost) > budget {
                break;
            }
            spent.placed = spent.placed.saturating_add(1);
            spent.units = spent.units.saturating_add(cost);
            spent.prev = joined;
            let cell = u32::try_from(off).unwrap_or(u32::MAX);
            let (r, c, clipped) = cell_place(got, width, cell);
            out.push(LineCell::At {
                row: row0.saturating_add(u64::from(r)),
                col: c,
                clipped,
            });
            done = done.saturating_add(1);
        }
        return Ok(done);
    }
    let mut segs = Wrapped::new(text, mode, width).peekable();
    let mut emit = 0_usize;
    let mut cells_end = 0_u32;
    'offs: for &off in offsets {
        let off = off.saturating_sub(base);
        loop {
            let Some(seg) = segs.peek().copied() else {
                // at or past the end of the text
                if off != emit && off > em_len_of(text, mode) {
                    return Err(ReadError::BadResume);
                }
                let (r, c, clipped) = cell_place(got, width, cells_end);
                out.push(LineCell::At {
                    row: row0.saturating_add(u64::from(r)),
                    col: c,
                    clipped,
                });
                done = done.saturating_add(1);
                spent.placed = spent.placed.saturating_add(1);
                continue 'offs;
            };
            if emit == off {
                out.push(LineCell::At {
                    row: row0.saturating_add(u64::from(seg.at.row)),
                    col: seg.at.col,
                    clipped: seg.at.clipped,
                });
                done = done.saturating_add(1);
                spent.placed = spent.placed.saturating_add(1);
                continue 'offs;
            }
            if emit > off {
                return Err(ReadError::BadResume);
            }
            spent.units = spent.units.saturating_add(seg.text.len());
            if spent.units > budget && spent.placed > 0 {
                break 'offs;
            }
            emit = emit.saturating_add(if seg.text.starts_with(PLACEHOLDER) {
                1
            } else {
                seg.text.len()
            });
            cells_end = seg.cell.saturating_add(u32::from(seg.cells));
            segs.next();
        }
    }
    Ok(done)
}

/// Bytes the line's text emits (a Kitty placeholder is one byte).
fn emitted_len(got: &Got<'_>) -> usize {
    let text = got.text();
    if text.is_ascii() {
        text.len()
    } else {
        em_len_of(text, got.mode())
    }
}

fn corrupt(e: &crate::storage::history::Entry) -> ReadError {
    ReadError::Corrupt {
        first_line: id_of(e.start),
        end_line: id_of(e.end()),
    }
}

/// Emitted length of a line's text.
fn em_len_of(text: &str, mode: crate::unicode::WidthMode) -> usize {
    clusters(text, mode, CLUSTER_LIMITS)
        .map(|(c, _)| {
            if c.starts_with(PLACEHOLDER) {
                1
            } else {
                c.len()
            }
        })
        .sum::<usize>()
}

/// The cell offset where row `k` of `line` wrapped at `width` starts.
pub(crate) fn offset_at_row(line: &super::space::LineText, width: u16, k: u32) -> u32 {
    cell_at(&Got::Mem(line), width, k, 0)
}

/// The cell offset at row `k`, column `col` of a line wrapped at `width`.
fn cell_at(got: &Got<'_>, width: u16, k: u32, col: u16) -> u32 {
    let w = u32::from(width.max(1));
    if got.cells() <= w {
        return k.saturating_mul(w).saturating_add(u32::from(col));
    }
    let mut last: Option<(u32, u32)> = None;
    for seg in Wrapped::new(got.text(), got.mode(), width) {
        if seg.at.row > k {
            break;
        }
        if seg.at.row == k {
            if u32::from(col) < u32::from(seg.at.col).saturating_add(u32::from(seg.cells)) {
                return seg.cell;
            }
            last = Some((
                seg.cell.saturating_add(u32::from(seg.cells)),
                u32::from(seg.at.col).saturating_add(u32::from(seg.cells)),
            ));
        }
    }
    match last {
        Some((cell, endcol)) => cell.saturating_add(u32::from(col).saturating_sub(endcol)),
        None => got.cells().saturating_add(u32::from(col)),
    }
}
