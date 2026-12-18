//! `Screen::resize_grid`: build the new rows, fit a window, install them, freeze the overflow.

use super::cells::{cells_of_line, row_flags_of};
use super::fit::{choose_window, Window};
use super::pull::Picked;
use super::reflow::{collect_lines, map_cursor, place_line, Logical, SrcRow};
use super::{CursorTrack, ResizeError, ResizeOpts, ResizeReport, MAX_THAW_ROWS};
use crate::storage::anchor::Landing;
use crate::storage::block::LineFlags;
use crate::storage::cell::{Cell, Wide};
use crate::storage::freeze::FreezeReport;
use crate::storage::grid::{Grid, Row, RowFlags, RowPrompt, Size};
use crate::storage::ids::RowUid;
use crate::storage::screen::live::LiveLines;
use crate::storage::screen::Screen;
use crate::storage::screen_key::ScreenKey;
use crate::storage::tables::Tables;

/// One row of the rebuilt content, before it becomes a grid row.
struct NewRow {
    cells: Vec<Cell>,
    flags: RowFlags,
}

/// A track after the move: its row in the rebuilt content (before the window), column, flag.
#[derive(Clone, Copy)]
struct Mapped {
    row: usize,
    col: u16,
    pending: bool,
}

/// The unfinished stored line as cells, to be joined to the top live line.
struct Thawed {
    cells: Vec<Cell>,
    flags: RowFlags,
}

/// The host-settable flags only: the engine's hints are derived again when a row is minted.
fn host_flags(flags: RowFlags) -> RowFlags {
    flags
        .with_simple(false)
        .with_styled(false)
        .with_grapheme(false)
}

/// The live rows as plain values; `None` when a reserve fails (nothing has changed yet).
fn copy_rows(grid: &Grid) -> Option<Vec<SrcRow>> {
    let mut out: Vec<SrcRow> = Vec::new();
    out.try_reserve_exact(usize::from(grid.rows())).ok()?;
    for r in 0..grid.rows() {
        let src = grid.row_cells(r);
        let mut cells: Vec<Cell> = Vec::new();
        cells.try_reserve_exact(src.len()).ok()?;
        cells.extend_from_slice(src);
        let flags = grid.row_flags(r);
        out.push(SrcRow {
            cells,
            wrap: flags.wrap(),
            cont: flags.wrap_continuation(),
            no_reflow: flags.no_reflow(),
            flags: host_flags(flags),
        });
    }
    Some(out)
}

/// The live rows cut or padded to `size.cols`, wrap flags kept except on a row that grew. In a row whose
/// width changed a wide cell cut in two and every spacer head become empty cells.
fn cut_rows(grid: &Grid, size: Size) -> Option<Vec<NewRow>> {
    let cols = usize::from(size.cols);
    let mut out: Vec<NewRow> = Vec::new();
    out.try_reserve_exact(usize::from(grid.rows())).ok()?;
    for r in 0..grid.rows() {
        let src = grid.row_cells(r);
        let mut cells: Vec<Cell> = Vec::new();
        cells.try_reserve_exact(cols).ok()?;
        if src.len() == cols {
            cells.extend_from_slice(src);
        } else {
            cells.extend(src.iter().take(cols).map(|c| {
                if c.wide() == Wide::SpacerHead {
                    Cell::EMPTY
                } else {
                    *c
                }
            }));
            if let Some(last) = cells.last_mut() {
                if last.wide() == Wide::Wide {
                    *last = Cell::EMPTY;
                }
            }
            cells.resize(cols, Cell::EMPTY);
        }
        // A row that grew no longer ends where it wrapped, as in libghostty.
        let mut flags = host_flags(grid.row_flags(r));
        let grew = cols > src.len();
        if grew && r > 0 {
            if let Some(above) = usize::from(r).checked_sub(1).and_then(|i| out.get_mut(i)) {
                // The row above ended its wrap: this one no longer continues it.
                if !above.flags.wrap() {
                    flags = flags.with_wrap_continuation(false);
                }
            }
        }
        out.push(NewRow {
            cells,
            flags: if grew { flags.with_wrap(false) } else { flags },
        });
    }
    Some(out)
}

/// Tracks of the cut path: the row stays, the column is clamped. A pending wrap stays pending
/// on the new last column, otherwise the cursor sits one column right of its cell.
fn clamp_tracks(tracks: &[CursorTrack], old: Size, size: Size) -> Option<Vec<Mapped>> {
    let mut out: Vec<Mapped> = Vec::new();
    out.try_reserve_exact(tracks.len()).ok()?;
    let last = size.cols.saturating_sub(1);
    for t in tracks {
        let col = t.col.min(old.cols.saturating_sub(1));
        let (col, pending) = if !t.pending_wrap {
            (col.min(last), false)
        } else if col >= last {
            (last, true)
        } else {
            (col.saturating_add(1), false)
        };
        let row = usize::from(t.row.min(old.rows.saturating_sub(1)));
        out.push(Mapped { row, col, pending });
    }
    Some(out)
}

/// The reflow path: logical lines placed at `size.cols`, tracks mapped through the `(line,
/// offset)` of their old cell. `thawed` joins the first line. `None` when a reserve fails.
fn reflow_rows(
    mut lines: Vec<Logical>,
    thawed: Option<Thawed>,
    old: Size,
    size: Size,
    tracks: &[CursorTrack],
    heads: &[usize],
) -> Option<(Vec<NewRow>, Vec<Mapped>)> {
    if let Some(Thawed { cells: head, flags }) = thawed {
        let first = lines.first_mut()?;
        let shift = head.len();
        let mut cells: Vec<Cell> = Vec::new();
        cells
            .try_reserve_exact(shift.saturating_add(first.cells.len()))
            .ok()?;
        cells.extend(head);
        cells.extend_from_slice(&first.cells);
        first.cells = cells;
        first.flags = flags;
        for s in &mut first.row_starts {
            *s = s.saturating_add(shift);
        }
    }
    // The first old row of every line.
    let mut firsts: Vec<usize> = Vec::new();
    firsts.try_reserve_exact(lines.len()).ok()?;
    let mut at = 0_usize;
    for l in &lines {
        firsts.push(at);
        at = at.saturating_add(l.row_starts.len());
    }
    // Tracks as (line, track, offset in line, old column, old rows of the line), by line.
    let mut todo: Vec<(usize, usize, usize, usize, usize)> = Vec::new();
    todo.try_reserve_exact(tracks.len().saturating_add(heads.len()))
        .ok()?;
    for (i, t) in tracks.iter().enumerate() {
        let row = usize::from(t.row.min(old.rows.saturating_sub(1)));
        let li = firsts.partition_point(|&f| f <= row).saturating_sub(1);
        let (Some(line), Some(&first)) = (lines.get(li), firsts.get(li)) else {
            continue;
        };
        let start = line
            .row_starts
            .get(row.saturating_sub(first))
            .copied()
            .unwrap_or(0);
        let col = usize::from(t.col.min(old.cols.saturating_sub(1)));
        todo.push((li, i, start.saturating_add(col), col, line.row_starts.len()));
    }
    // Offsets in the rejoined open prefix: offsets of the first logical line.
    let first_rows = lines.first().map_or(1, |l| l.row_starts.len());
    for (k, &off) in heads.iter().enumerate() {
        todo.push((0, tracks.len().saturating_add(k), off, 0, first_rows));
    }
    todo.sort_unstable();
    let mut mapped: Vec<Mapped> = Vec::new();
    mapped
        .try_reserve_exact(tracks.len().saturating_add(heads.len()))
        .ok()?;
    mapped.extend(tracks.iter().map(|t| Mapped {
        row: usize::from(t.row),
        col: t.col,
        pending: t.pending_wrap,
    }));
    mapped.extend(heads.iter().map(|_| Mapped {
        row: 0,
        col: 0,
        pending: false,
    }));
    let mut rows: Vec<NewRow> = Vec::new();
    let mut next = 0_usize;
    for (li, line) in lines.iter().enumerate() {
        let placed = place_line(line, size.cols);
        let first_row = rows.len();
        rows.try_reserve(placed.len()).ok()?;
        if todo.get(next).is_some_and(|e| e.0 == li) {
            let mut starts: Vec<usize> = Vec::new();
            starts.try_reserve_exact(placed.len()).ok()?;
            starts.extend(placed.iter().map(|p| p.start));
            while let Some(&(l, ti, offset, col, old_rows)) = todo.get(next) {
                if l != li {
                    break;
                }
                let pending = tracks.get(ti).is_some_and(|t| t.pending_wrap);
                let (r, c, p) = map_cursor(
                    &starts,
                    line.cells.len(),
                    offset,
                    pending,
                    old_rows,
                    col,
                    size.cols,
                );
                if let Some(m) = mapped.get_mut(ti) {
                    *m = Mapped {
                        row: first_row.saturating_add(r),
                        col: c,
                        pending: p,
                    };
                }
                next = next.saturating_add(1);
            }
        }
        let base = host_flags(line.flags)
            .with_wrap(false)
            .with_wrap_continuation(false);
        for (i, p) in placed.into_iter().enumerate() {
            let head = if i == 0 {
                base
            } else {
                RowFlags::EMPTY.with_legacy_width(base.legacy_width())
            };
            rows.push(NewRow {
                cells: p.cells,
                flags: head
                    .with_wrap(p.wrap)
                    .with_wrap_continuation(p.continuation),
            });
        }
    }
    Some((rows, mapped))
}

/// A row that holds nothing and links to no other row.
fn is_blank(row: &NewRow, tables: &Tables) -> bool {
    let f = row.flags;
    f.semantic_prompt() == RowPrompt::None
        && !(f.wrap() || f.wrap_continuation() || f.no_reflow() || f.kitty_placeholder())
        && row.cells.iter().all(|c| c.is_empty(tables))
}

/// Rows of the wrapped paragraph that holds row `cursor`, under that row.
fn paragraph_tail(rows: &[NewRow], cursor: usize) -> usize {
    rows.iter()
        .skip(cursor)
        .take_while(|r| r.flags.wrap())
        .count()
        .min(rows.len().saturating_sub(cursor).saturating_sub(1))
}

/// Drops blank rows from the bottom but keeps rows `0..=floor` (the lowest tracked row).
fn trim_blank_tail(rows: &mut Vec<NewRow>, floor: usize, tables: &Tables) {
    while rows.len() > floor.saturating_add(1) && rows.last().is_some_and(|r| is_blank(r, tables)) {
        rows.pop();
    }
}

impl Screen {
    /// The unfinished stored line as cells, when the live top row continues it and it is within
    /// the thaw bound ([`MAX_THAW_ROWS`] rows at the new width); `None` leaves it open.
    fn thaw_open_prefix(&self, tables: &mut Tables, cols: u16) -> Option<Thawed> {
        let rows = usize::try_from(self.frozen.open_cells())
            .ok()?
            .div_ceil(usize::from(cols.max(1)));
        let top = self.grid.row_flags(0);
        if rows > MAX_THAW_ROWS || !top.wrap_continuation() || top.no_reflow() {
            return None;
        }
        let line = self.frozen.open_line()?;
        if line.flags.has(LineFlags::NO_REFLOW) {
            return None;
        }
        let cells = cells_of_line(&line, tables)?;
        Some(Thawed {
            cells,
            flags: row_flags_of(line.flags),
        })
    }

    /// Re-lays the live content out at `size` (the screen is settled and `size` differs from the
    /// grid's): build the new rows, pick the window, thaw rows above it when asked, install the
    /// rows, freeze what scrolled above the window and renumber the live lines.
    pub(crate) fn resize_grid(
        &mut self,
        tables: &mut Tables,
        size: Size,
        opts: ResizeOpts,
        tracks: &mut [CursorTrack],
        report: &mut ResizeReport,
    ) -> Result<(), ResizeError> {
        let old = self.grid.size();
        let keep_history = self.history && self.key == ScreenKey::Primary;
        let open = self.frozen.has_open_line();
        let wider = size.cols != old.cols;
        let thawed = if opts.reflow && keep_history && open && (wider || opts.pull_history) {
            self.thaw_open_prefix(tables, size.cols)
        } else {
            None
        };
        let rejoined = thawed.is_some();
        // Anchors travel as extra tracks through the same mapping as the cursor; everything up
        // to the commit point is read-only, so a refused resize moves none of them.
        let probes = self.anchor_probes(rejoined).ok_or(ResizeError::TooLarge)?;
        let mut all: Vec<CursorTrack> = Vec::new();
        all.try_reserve_exact(tracks.len().saturating_add(probes.rows.len()))
            .map_err(|_| ResizeError::TooLarge)?;
        all.extend_from_slice(tracks);
        all.extend(probes.rows.iter().map(|&(_, t)| t));
        let mut head_offs: Vec<usize> = Vec::new();
        head_offs
            .try_reserve_exact(probes.heads.len())
            .map_err(|_| ResizeError::TooLarge)?;
        head_offs.extend(probes.heads.iter().map(|&(_, o)| o));
        let built = if (opts.reflow && wider) || rejoined {
            copy_rows(&self.grid).and_then(|src| {
                reflow_rows(
                    collect_lines(&src, tables),
                    thawed,
                    old,
                    size,
                    &all,
                    &head_offs,
                )
            })
        } else {
            cut_rows(&self.grid, size).zip(clamp_tracks(&all, old, size))
        };
        let (mut rows, mapped_all) = built.ok_or(ResizeError::TooLarge)?;
        // The first `tracks.len()` entries are the cursors; the rest are the anchors (live rows,
        // then the open prefix). The blank-tail floor and the window use the cursors only.
        let (mapped, anchor_mapped) = mapped_all.split_at(tracks.len().min(mapped_all.len()));
        if open && !rejoined {
            // The stored line stays open: the top row keeps continuing it.
            if let Some(first) = rows.first_mut() {
                first.flags = first.flags.with_wrap_continuation(true);
            }
        }
        let floor = mapped.iter().map(|m| m.row).max().unwrap_or(0);
        let full = rows.len();
        trim_blank_tail(&mut rows, floor, tables);
        let rows_len = rows.len();
        let last = rows.len().saturating_sub(1);
        let cursor = mapped.first().map_or(last, |m| m.row.min(last));
        let pull = opts.pull_history && keep_history && (rejoined || !open);
        // A grid that does not get shorter keeps the blank rows that were under the cursor, as far as
        // they fit: an empty screen does not slide over history. A shorter one cuts them first.
        let (n, below) = if size.rows >= old.rows {
            let room = usize::from(size.rows)
                .saturating_sub(1)
                .saturating_sub(cursor);
            (
                full,
                full.saturating_sub(1).saturating_sub(cursor).min(room),
            )
        } else {
            (rows.len(), last.saturating_sub(cursor))
        };
        // The cursor's line is its whole wrapped paragraph: the rows of it under the cursor row
        // stay in view, and only what lies below the paragraph is cut.
        let tail = paragraph_tail(&rows, cursor);
        let below = below.max(tail);
        let mut win = choose_window(n, usize::from(size.rows), cursor, below, pull);
        // A paragraph taller than the grid ends at the bottom and its top rows go to history,
        // rather than losing its tail; the cursor then sits on the top shown row.
        let para_end = cursor.saturating_add(tail).saturating_add(1);
        if win.start.saturating_add(win.keep) < para_end {
            let keep = usize::from(size.rows).max(1).min(para_end);
            win = Window {
                start: para_end.saturating_sub(keep),
                keep,
                dropped: n.saturating_sub(para_end),
                want_pull: 0,
            };
        }
        let picked = if win.want_pull > 0 {
            self.pick_rows(tables, win.want_pull, size.cols)
        } else {
            Picked::none(None)
        };
        let Picked {
            rows: pulled,
            lines: pulled_lines,
            stopped_at,
            oldest,
            prefix: cut_prefix,
        } = picked;
        let lead = pulled.len();
        let prefix_cells = cut_prefix.as_ref().map_or(0, |p| p.cells);
        let mut landings = self
            .pulled_landings(&pulled, oldest, prefix_cells, size.cols)
            .ok_or(ResizeError::TooLarge)?;
        landings
            .try_reserve(anchor_mapped.len())
            .map_err(|_| ResizeError::TooLarge)?;
        let slots = probes
            .rows
            .iter()
            .map(|&(s, _)| s)
            .chain(probes.heads.iter().map(|&(s, _)| s));
        for (slot, m) in slots.zip(anchor_mapped) {
            landings.push(Landing {
                slot,
                idx: lead.saturating_add(m.row),
                col: m.col,
            });
        }
        let (lo, hi) = (
            win.start,
            win.start.saturating_add(win.keep).saturating_add(lead),
        );
        // Every row is minted before anything is committed.
        let content = pulled
            .into_iter()
            .map(|(p, flags)| NewRow {
                cells: p.cells,
                flags,
            })
            .chain(rows);
        let mut head: Vec<Row> = Vec::new();
        let mut shown: Vec<Row> = Vec::new();
        head.try_reserve_exact(lo)
            .map_err(|_| ResizeError::TooLarge)?;
        let mut head_uids: Vec<RowUid> = Vec::new();
        head_uids
            .try_reserve_exact(lo)
            .map_err(|_| ResizeError::TooLarge)?;
        shown
            .try_reserve_exact(hi.saturating_sub(lo))
            .map_err(|_| ResizeError::TooLarge)?;
        for (i, nr) in content.take(hi).enumerate() {
            let row = self
                .grid
                .mint_row(&nr.cells, nr.flags)
                .map_err(|_| ResizeError::TooLarge)?;
            if i < lo {
                head_uids.push(row.uid());
                head.push(row);
            } else {
                shown.push(row);
            }
        }
        // Commit point: the grid takes the rows or nothing has changed.
        self.grid
            .rebuild(size, shown)
            .map_err(|_| ResizeError::TooLarge)?;
        if let Some(oldest) = oldest {
            self.commit_pull(oldest, cut_prefix.as_ref());
            report.tail_changed = true;
        } else if rejoined {
            self.frozen.drop_open_line();
        }
        self.land_anchors(&landings, &head_uids, lo, keep_history);
        let mut freeze = FreezeReport::default();
        self.frozen.begin_batch(head.len(), size.cols);
        for row in head {
            if keep_history {
                let at = self.freeze_start(&row);
                let cuts = freeze.pieces_cut;
                self.frozen.freeze_row(&row, tables, &mut freeze);
                self.land_frozen(at, freeze.pieces_cut.saturating_sub(cuts));
                freeze.rows = freeze.rows.saturating_add(1);
            }
            self.grid.recycle(row);
        }
        self.after_freeze(&freeze);
        self.frozen.note(&freeze);
        self.lines = LiveLines {
            first: self.frozen.frozen_end(),
            prefix_cells: self.frozen.open_cells(),
        };
        if self.frozen.has_open_line() && !self.grid.row_flags(0).wrap_continuation() {
            // Freezing the head rows left a line open that the new top row does not continue:
            // close it for good, as `settle` does, so the numbering matches the stored lines.
            let mut tail = FreezeReport::default();
            self.frozen.close_orphan(&mut tail);
            self.after_freeze(&tail);
            self.reconcile_lines();
            self.frozen.note(&tail);
        }
        self.bump_layout_gen();
        let bottom = usize::from(size.rows.saturating_sub(1));
        for (t, m) in tracks.iter_mut().zip(mapped) {
            let row = m.row.saturating_add(lead).saturating_sub(lo);
            t.row = u16::try_from(row.min(bottom)).unwrap_or(u16::MAX);
            t.col = m.col.min(size.cols.saturating_sub(1));
            t.pending_wrap = m.pending;
        }
        report.rows_frozen = u32::try_from(freeze.rows).unwrap_or(u32::MAX);
        report.lines_thawed = pulled_lines;
        if stopped_at.is_some() {
            self.frozen.note_corrupt();
        }
        report.pull_stopped_at = stopped_at;
        let dropped = rows_len.saturating_sub(win.start.saturating_add(win.keep));
        report.dropped_rows = u16::try_from(dropped).unwrap_or(u16::MAX);
        Ok(())
    }
}
