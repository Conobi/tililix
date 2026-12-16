//! Thawing stored lines into the rows above the live content.

use crate::storage::block::{LineFlags, StyledRun};
use crate::storage::freeze::FrozenLine;
use crate::storage::grid::RowFlags;
use crate::storage::history::ReadError;
use crate::storage::ids::LineId;
use crate::storage::notice::NoticeKind;
use crate::storage::resize::cells::{cells_of_line, row_flags_of};
use crate::storage::resize::place::{place_cells, PlacedRow};
use crate::storage::resize::MAX_THAW_ROWS;
use crate::storage::screen::Screen;
use crate::storage::tables::Tables;
use crate::storage::wrap::byte_of_cell;
use crate::unicode::WidthMode;

/// Rows picked from history, oldest first, with their row flags, and what committing them does.
/// Nothing in the store has changed when this exists.
pub(super) struct Picked {
    /// The rows to put above the live content.
    pub(super) rows: Vec<(PlacedRow, RowFlags)>,
    /// Stored lines the rows came from (a cut line counts once).
    pub(super) lines: u32,
    /// The thaw stopped before this line: its block is corrupt.
    pub(super) stopped_at: Option<LineId>,
    /// The store retreats to this line on commit; `None` when nothing was picked.
    pub(super) oldest: Option<LineId>,
    /// The head of the oldest line, kept stored as the open line when only its tail rows fit.
    pub(super) prefix: Option<FrozenLine>,
}

impl Picked {
    /// Nothing picked.
    pub(super) fn none(stopped_at: Option<LineId>) -> Picked {
        Picked {
            rows: Vec::new(),
            lines: 0,
            stopped_at,
            oldest: None,
            prefix: None,
        }
    }
}

impl FrozenLine {
    /// The line cut at cell `n`: text up to that cluster, runs that start before it, `CONTINUES`
    /// cleared, every other flag kept. `None` when `n` is inside a wide cluster or past the end.
    pub(crate) fn prefix(&self, n: u32) -> Option<FrozenLine> {
        let mode = if self.flags.has(LineFlags::LEGACY_WIDTH) {
            WidthMode::Legacy
        } else {
            WidthMode::Grapheme
        };
        let byte = usize::try_from(byte_of_cell(&self.text, mode, n)?).ok()?;
        let mut runs: Vec<StyledRun> = Vec::new();
        runs.try_reserve_exact(self.runs.len()).ok()?;
        runs.extend(self.runs.iter().filter(|r| r.start < n).cloned());
        Some(FrozenLine {
            id: self.id,
            text: self.text.get(..byte)?.to_owned(),
            cells: n,
            flags: self.flags.without(LineFlags::CONTINUES),
            runs,
        })
    }
}

impl Screen {
    /// Picks the newest stored lines until `want` rows exist at `width`. When the rows overshoot,
    /// the oldest line is cut at a row start and its head is kept as `prefix` (the open line after
    /// the commit); a line that cannot be cut there is left out whole. Reads newest first, one
    /// block decode per block. A corrupt block ends the pick (`stopped_at`), as does a line over
    /// [`MAX_THAW_ROWS`] rows or whose cells cannot be reserved.
    pub(super) fn pick_rows(&self, tables: &mut Tables, want: usize, width: u16) -> Picked {
        let w = usize::from(width.max(1));
        let mut picked: Vec<(FrozenLine, Vec<PlacedRow>)> = Vec::new(); // newest first
        let (mut rows, mut stopped_at) = (0_usize, None);
        for item in self.frozen.rev_lines() {
            if rows >= want {
                break;
            }
            let line = match item {
                Ok(l) => l,
                Err(ReadError::Corrupt { first_line, .. }) => {
                    stopped_at = Some(first_line);
                    break;
                }
                Err(_) => break,
            };
            let estimate = usize::try_from(line.cells)
                .unwrap_or(usize::MAX)
                .div_ceil(w)
                .max(1);
            if estimate > MAX_THAW_ROWS || picked.try_reserve(1).is_err() {
                break;
            }
            let Some(cells) = cells_of_line(&line, tables) else {
                break;
            };
            let placed = place_cells(&cells, width);
            rows = rows.saturating_add(placed.len());
            picked.push((line, placed));
        }
        // `rows` exceeded `want` only through the oldest line: its first `over` rows stay stored.
        let (mut skip, mut prefix) = (0_usize, None);
        let over = rows.saturating_sub(want);
        if over > 0 {
            prefix = picked.last().and_then(|(l, p)| {
                let start = u32::try_from(p.get(over)?.start).ok()?;
                l.prefix(start)
            });
            if prefix.is_some() {
                skip = over;
            } else if let Some((_, p)) = picked.pop() {
                rows = rows.saturating_sub(p.len());
            }
        }
        let Some(oldest) = picked.last().map(|(l, _)| l.id) else {
            return Picked::none(stopped_at);
        };
        let lines = u32::try_from(picked.len()).unwrap_or(u32::MAX);
        let mut out: Vec<(PlacedRow, RowFlags)> = Vec::new();
        if out.try_reserve_exact(rows.saturating_sub(skip)).is_err() {
            return Picked::none(stopped_at);
        }
        for (i, (line, placed)) in picked.into_iter().rev().enumerate() {
            let first = row_flags_of(line.flags);
            let later = RowFlags::EMPTY.with_legacy_width(line.flags.has(LineFlags::LEGACY_WIDTH));
            let from = if i == 0 { skip } else { 0 };
            for (k, p) in placed.into_iter().enumerate().skip(from) {
                let base = if k == 0 { first } else { later };
                let flags = base
                    .with_wrap(p.wrap)
                    .with_wrap_continuation(p.continuation);
                out.push((p, flags));
            }
        }
        Picked {
            rows: out,
            lines,
            stopped_at,
            oldest: Some(oldest),
            prefix,
        }
    }

    /// Retreats the store to `oldest` (reopening `prefix` as the open line) and posts one
    /// `Thawed` notice for the range that left. Bumps the tail epoch.
    pub(super) fn commit_pull(&mut self, oldest: LineId, prefix: Option<&FrozenLine>) {
        let cut = self.frozen.retreat_to(oldest, prefix);
        let from = cut.to.get();
        // Anchors, once they exist, are remapped to the thawed lines here.
        self.post(NoticeKind::Thawed, from, from.saturating_add(cut.removed));
    }
}
