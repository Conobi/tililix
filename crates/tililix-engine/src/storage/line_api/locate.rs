//! Row maps and byte location over a `LineSpace`.

use super::rows::mode_of;
use super::space::{cell_place, Got, LineSpace};
use super::types::{LineCell, LineWindow, LocateLimits, LocateResume, Located, RowRef};
use super::BlockCache;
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
                let rows = if entry.block.cells(i).unwrap_or(0) <= u32::from(width.max(1)) {
                    1
                } else {
                    if dec.is_none() {
                        dec = Some(
                            cache
                                .get(&entry.block, self.codec)
                                .map_err(|_| corrupt(entry))?,
                        );
                    }
                    let Some(d) = &dec else { break };
                    d.line(i).map_or(1, |l| {
                        crate::storage::wrap::rows_of_text(l.text, mode_of(l.flags), width)
                    })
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
                let id = self
                    .sealed_end
                    .saturating_add(u64::try_from(i).unwrap_or(0));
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
        let Some(got) = self.line_free(id, cache)? else {
            return Err(ReadError::NotSealed {
                first_line: id_of(self.end()),
                end_line: id_of(self.end()),
            });
        };
        let ix = self.index(width, cache, true)?;
        let row0 = self.first_row_of(id, &ix, width, cache)?;
        let text = got.text();
        let mode = got.mode();
        let ascii = text.is_ascii();
        let (mut done, mut spent, mut prev) = (0_usize, 0_usize, 0_usize);
        if ascii {
            for &off in offsets {
                let cost = (off.saturating_sub(prev) / 8).saturating_add(1);
                if spent.saturating_add(cost) > lim.max_scan_bytes {
                    break;
                }
                spent = spent.saturating_add(cost);
                prev = off;
                let cell = u32::try_from(off).unwrap_or(u32::MAX);
                let (r, c, clipped) = cell_place(&got, width, cell);
                out.push(LineCell::At {
                    row: row0.saturating_add(u64::from(r)),
                    col: c,
                    clipped,
                });
                done = done.saturating_add(1);
            }
        } else {
            let mut segs = Wrapped::new(text, mode, width).peekable();
            let mut emit = 0_usize;
            let mut cells_end = 0_u32;
            'offs: for &off in offsets {
                loop {
                    let Some(seg) = segs.peek().copied() else {
                        // at or past the end of the text
                        if off != emit && off > em_len_of(text, mode) {
                            return Err(ReadError::BadResume);
                        }
                        let (r, c, clipped) = cell_place(&got, width, cells_end);
                        out.push(LineCell::At {
                            row: row0.saturating_add(u64::from(r)),
                            col: c,
                            clipped,
                        });
                        done = done.saturating_add(1);
                        continue 'offs;
                    };
                    if emit == off {
                        out.push(LineCell::At {
                            row: row0.saturating_add(u64::from(seg.at.row)),
                            col: seg.at.col,
                            clipped: seg.at.clipped,
                        });
                        done = done.saturating_add(1);
                        continue 'offs;
                    }
                    if emit > off {
                        return Err(ReadError::BadResume);
                    }
                    spent = spent.saturating_add(seg.text.len());
                    if spent > lim.max_scan_bytes {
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
        }
        let complete = done == offsets.len();
        Ok(Located {
            located: done,
            complete,
            next: LocateResume {
                line: id,
                byte: offsets.get(done).copied().unwrap_or(0),
            },
        })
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
