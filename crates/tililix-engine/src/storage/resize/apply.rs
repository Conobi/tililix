//! `Screen::resize_grid`: build the new rows, fit a window, install them, freeze the overflow.

use super::cells::{cells_of_line, row_flags_of};
use super::fit::choose_window;
use super::pull::Picked;
use super::reflow::{collect_lines, map_cursor, place_line, Logical, SrcRow};
use super::{CursorTrack, ResizeError, ResizeOpts, ResizeReport, MAX_THAW_ROWS};
use crate::storage::block::LineFlags;
use crate::storage::cell::{Cell, Wide};
use crate::storage::freeze::FreezeReport;
use crate::storage::grid::{Grid, Row, RowFlags, RowPrompt, Size};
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

/// The live rows cut or padded to `size.cols`, wrap flags kept. In a row whose width changed a
/// wide cell cut in two and every spacer head become empty cells.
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
        out.push(NewRow {
            cells,
            flags: host_flags(grid.row_flags(r)),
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
    todo.try_reserve_exact(tracks.len()).ok()?;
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
    todo.sort_unstable();
    let mut mapped: Vec<Mapped> = Vec::new();
    mapped.try_reserve_exact(tracks.len()).ok()?;
    mapped.extend(tracks.iter().map(|t| Mapped {
        row: usize::from(t.row),
        col: t.col,
        pending: t.pending_wrap,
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
fn is_blank(row: &NewRow) -> bool {
    let f = row.flags;
    f.semantic_prompt() == RowPrompt::None
        && !(f.wrap() || f.wrap_continuation() || f.no_reflow() || f.kitty_placeholder())
        && row.cells.iter().all(|c| *c == Cell::EMPTY)
}

/// Drops blank rows from the bottom but keeps rows `0..=floor` (the lowest tracked row).
fn trim_blank_tail(rows: &mut Vec<NewRow>, floor: usize) {
    while rows.len() > floor.saturating_add(1) && rows.last().is_some_and(is_blank) {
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
        let built = if (opts.reflow && wider) || rejoined {
            copy_rows(&self.grid)
                .and_then(|src| reflow_rows(collect_lines(&src), thawed, old, size, tracks))
        } else {
            cut_rows(&self.grid, size).zip(clamp_tracks(tracks, old, size))
        };
        let (mut rows, mapped) = built.ok_or(ResizeError::TooLarge)?;
        if open && !rejoined {
            // The stored line stays open: the top row keeps continuing it.
            if let Some(first) = rows.first_mut() {
                first.flags = first.flags.with_wrap_continuation(true);
            }
        }
        let floor = mapped.iter().map(|m| m.row).max().unwrap_or(0);
        trim_blank_tail(&mut rows, floor);
        let last = rows.len().saturating_sub(1);
        let cursor = mapped.first().map_or(last, |m| m.row.min(last));
        let pull = opts.pull_history && keep_history && (rejoined || !open);
        let win = choose_window(
            rows.len(),
            usize::from(size.rows),
            cursor,
            last.saturating_sub(cursor),
            pull,
        );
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
        shown
            .try_reserve_exact(hi.saturating_sub(lo))
            .map_err(|_| ResizeError::TooLarge)?;
        for (i, nr) in content.take(hi).enumerate() {
            let row = self
                .grid
                .mint_row(&nr.cells, nr.flags)
                .map_err(|_| ResizeError::TooLarge)?;
            if i < lo {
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
        let mut freeze = FreezeReport::default();
        self.frozen.begin_batch();
        for row in head {
            if keep_history {
                self.frozen.freeze_row(&row, tables, &mut freeze);
                freeze.rows = freeze.rows.saturating_add(1);
            }
            self.grid.recycle(row);
        }
        self.after_freeze(&freeze);
        self.frozen.note(&freeze);
        // anchors: the reflow inputs (`Logical::row_starts`, `PlacedRow::start`) are remapped here.
        self.lines = LiveLines {
            first: self.frozen.frozen_end(),
            prefix_cells: self.frozen.open_cells(),
        };
        self.bump_layout_gen();
        let bottom = usize::from(size.rows.saturating_sub(1));
        for (t, m) in tracks.iter_mut().zip(&mapped) {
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
        report.dropped_rows = u16::try_from(win.dropped).unwrap_or(u16::MAX);
        Ok(())
    }
}
