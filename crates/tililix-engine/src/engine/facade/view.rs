//! The wheel and the scrollbar: moving the view anchor. Relative moves walk from the anchored
//! line and read no row total; absolute ones (`ToRow`, `Top`, `Bottom`) use the row index's
//! estimates and the tail counter, and report how far to trust the distance they moved.

use super::history::{ScrolledBy, ViewScroll};
use super::walk::{
    piece_at, rows_of_text, walk, Dest, Unreadable, WalkLines, WALK_MAX_BYTES, WALK_MAX_LINES,
};
use super::{Engine, Machine};
use crate::readers::view::{TailCount, TAIL_STEP_LINES};
use crate::storage::block::LineFlags;
use crate::storage::freeze::id_of;
use crate::storage::line_api::{
    offset_at_row, row_before, LineText, ScreenLines, REFINE_MAX_BYTES,
};
use crate::storage::{
    AnchorPolicy, AnchorState, BlockCache, BlockSpan, HistorySnapshot, Pos, ReadError, Rows,
    Screen, ScreenKey, SealedRows, Tables, ViewTop, MIN_CACHE_BYTES,
};

/// Passes over the tail counter an absolute move makes; the counts persist, and what is not
/// counted yet is a lower bound.
const ABSOLUTE_TAIL_PASSES: usize = 2;

impl Engine {
    /// Moves the view and returns where it is now.
    ///
    /// The alternate screen is always `Follow`. A read that cannot finish (a revoked snapshot, no
    /// free host anchor slot) leaves the view where it was. Row counts never block a move. The
    /// view anchor is a host slot, so full graphics quotas never block it.
    pub fn scroll_view(&mut self, by: ViewScroll) -> ViewTop {
        self.m.scroll_view_by(by).top
    }

    /// Like [`scroll_view`](Self::scroll_view), also reporting how far the view moved, which a
    /// cell-age consumer needs (the rows asked for may clamp).
    pub fn scroll_view_by(&mut self, by: ViewScroll) -> ScrolledBy {
        self.m.scroll_view_by(by)
    }
}

fn unmoved(top: ViewTop) -> ScrolledBy {
    ScrolledBy {
        top,
        rows_moved: 0,
        rows_moved_exact: true,
        stopped_early: false,
    }
}

impl Machine {
    /// Drops the view anchor and returns to `Follow`.
    pub(crate) fn release_view(&mut self) {
        if let ViewTop::At(a) = self.view {
            self.screens.get_mut(ScreenKey::Primary).untrack(a);
        }
        self.view = ViewTop::Follow;
    }

    /// The alternate screen and a read that cannot finish move nothing.
    fn scroll_view_by(&mut self, by: ViewScroll) -> ScrolledBy {
        if self.term.active != ScreenKey::Primary {
            self.release_view();
            return unmoved(self.view);
        }
        self.move_view(by).unwrap_or_else(|| unmoved(self.view))
    }

    /// `None` when a read could not finish: the caller keeps the view.
    fn move_view(&mut self, by: ViewScroll) -> Option<ScrolledBy> {
        let Machine {
            screens,
            tail,
            view_cache,
            view,
            #[cfg(test)]
            view_tail_copies,
            ..
        } = self;
        let cache = view_cache.get_or_insert_with(|| BlockCache::new(MIN_CACHE_BYTES));
        let size = screens.get(ScreenKey::Primary).size();
        let (width, grid) = (size.cols.max(1), u64::from(size.rows));
        let hs = screens.get(ScreenKey::Primary).history_state();
        let snap =
            (hs.first_line < hs.sealed_end).then(|| screens.get_mut(ScreenKey::Primary).history());
        let screen = screens.get(ScreenKey::Primary);
        let mut keys = Vec::new();
        screen.live_keys(&mut keys);
        let follow = keys.first().map_or(
            Pos {
                line: hs.frozen_end,
                off: 0,
            },
            |k| Pos {
                line: k.line,
                off: k.start,
            },
        );
        let start = match *view {
            ViewTop::Follow => None,
            ViewTop::At(a) => match screen.anchor_pos(a) {
                AnchorState::Dropped(_) => None,
                AnchorState::At(p) | AnchorState::Clamped(p) => Some(p),
            },
        };
        let mut ctx = Ctx {
            lines: Lines {
                snap: snap.as_ref(),
                screen,
                tables: screens.tables(),
                cache,
                width,
                first: hs.first_line.get(),
                sealed_end: hs.sealed_end.get(),
                frozen_end: hs.frozen_end.get(),
                follow,
                live: None,
                loads: 0,
                lines_left: WALK_MAX_LINES,
                bytes_left: WALK_MAX_BYTES,
            },
            tail,
            grid,
            totals: None,
        };
        let moved = ctx.run(by, start)?;
        #[cfg(test)]
        {
            *view_tail_copies += ctx.lines.loads;
        }
        let screen = screens.get_mut(ScreenKey::Primary);
        let new = match moved.dest {
            Dest::Follow => ViewTop::Follow,
            Dest::At(pos) => ViewTop::At(screen.track_host(pos, AnchorPolicy::ClampOnChange).ok()?),
        };
        if let ViewTop::At(old) = *view {
            screen.untrack(old);
        }
        *view = new;
        Some(ScrolledBy {
            top: new,
            rows_moved: moved.rows,
            rows_moved_exact: moved.exact,
            stopped_early: moved.stopped_early,
        })
    }
}

/// What a move decided, before the anchor is set.
struct Moved {
    dest: Dest,
    rows: i64,
    exact: bool,
    stopped_early: bool,
}

/// The rows of the whole history as the scrollbar counts them: sealed (estimated while blocks are
/// not counted), the closed tail (counted lines plus one row per uncounted one), then the open
/// line, pending rows and the grid.
#[derive(Clone, Copy)]
struct Totals {
    sealed: Rows,
    tail_counted: u64,
    tail_uncounted: u64,
    below: u64,
    grid: u64,
}

impl Totals {
    fn total(&self) -> u64 {
        self.sealed
            .rows
            .saturating_add(self.tail_counted)
            .saturating_add(self.tail_uncounted)
            .saturating_add(self.below)
    }

    fn max_top(&self) -> u64 {
        self.total().saturating_sub(self.grid)
    }

    fn exact(&self) -> bool {
        self.sealed.exact && self.tail_uncounted == 0
    }
}

/// The reads of a move: the lines it steps over, the tail counter and, once an absolute move
/// asks, the totals.
struct Ctx<'a> {
    lines: Lines<'a>,
    tail: &'a mut TailCount,
    grid: u64,
    totals: Option<Totals>,
}

impl Ctx<'_> {
    fn run(&mut self, by: ViewScroll, start: Option<Pos>) -> Option<Moved> {
        let width = self.lines.width;
        let relative = match by {
            ViewScroll::Lines(n) => Some(i64::from(n)),
            ViewScroll::Pages(n) => {
                Some(i64::from(n).saturating_mul(i64::try_from(self.grid).ok()?))
            }
            _ => None,
        };
        if let Some(rows) = relative {
            let from = start.unwrap_or(self.lines.follow);
            let w = walk(&mut self.lines, width, from, rows).ok()?;
            let dest = match w.dest {
                Dest::At(p) => self.before_follow(p),
                Dest::Follow => Dest::Follow,
            };
            return Some(Moved {
                dest,
                rows: w.moved,
                exact: true,
                stopped_early: w.stopped_early,
            });
        }
        let old = self.offset_of(start)?;
        let mut stopped_early = false;
        let dest = match by {
            ViewScroll::Top => self.oldest(),
            ViewScroll::ToRow(r) => self.place_row(r)?,
            ViewScroll::ToPos { pos, context_rows } => {
                let (dest, stopped) = self.place_pos(pos, context_rows)?;
                stopped_early = stopped;
                dest
            }
            ViewScroll::ToLineRow {
                line,
                row_in_line,
                context_rows,
            } => {
                let (pos, stopped) = if line.get() < self.lines.first {
                    (self.oldest_pos(), false)
                } else {
                    piece_at(&mut self.lines, width, line, row_in_line).ok()?
                };
                let (dest, ctx_stopped) = self.place_pos(pos, context_rows)?;
                stopped_early = stopped || ctx_stopped;
                dest
            }
            _ => Dest::Follow,
        };
        let new = self.offset_of(match dest {
            Dest::At(p) => Some(p),
            Dest::Follow => None,
        })?;
        let diff = i128::from(new.rows).saturating_sub(i128::from(old.rows));
        Some(Moved {
            dest,
            rows: i64::try_from(diff).unwrap_or(if diff < 0 { i64::MIN } else { i64::MAX }),
            exact: old.exact && new.exact,
            stopped_early,
        })
    }

    fn oldest_pos(&self) -> Pos {
        Pos {
            line: id_of(self.lines.first),
            off: 0,
        }
    }

    /// The first row of the history; `Follow` when nothing is above the live grid.
    fn oldest(&self) -> Dest {
        self.before_follow(self.oldest_pos())
    }

    /// `At(p)`, or `Follow` when `p` is the live grid's top row or below.
    fn before_follow(&self, p: Pos) -> Dest {
        let f = self.lines.follow;
        if (p.line.get(), p.off) >= (f.line.get(), f.off) {
            Dest::Follow
        } else {
            Dest::At(p)
        }
    }

    /// `pos` shown `context` rows below the top; a pruned `pos` shows the oldest row. The flag
    /// says the context walk ran out of its limit, so fewer context rows are shown than asked.
    fn place_pos(&mut self, pos: Pos, context: u16) -> Option<(Dest, bool)> {
        if pos.line.get() < self.lines.first {
            return Some((self.oldest(), false));
        }
        let room = u16::try_from(self.grid.saturating_sub(1)).unwrap_or(u16::MAX);
        let up = i64::from(context.min(room));
        let width = self.lines.width;
        let w = walk(&mut self.lines, width, pos, up.saturating_neg()).ok()?;
        let dest = match w.dest {
            Dest::At(p) => self.before_follow(p),
            Dest::Follow => Dest::Follow,
        };
        Some((dest, w.stopped_early))
    }

    /// The totals, reading the tail counter a little further first.
    fn totals(&mut self) -> Option<Totals> {
        if let Some(t) = self.totals {
            return Some(t);
        }
        let l = &mut self.lines;
        for _ in 0..ABSOLUTE_TAIL_PASSES {
            let step = self
                .tail
                .advance(l.screen.frozen(), l.width, TAIL_STEP_LINES);
            if self.tail.is_complete() || (step.lines_counted == 0 && step.cells_spent == 0) {
                break;
            }
        }
        let sealed = match l.snap {
            Some(s) => s.sealed_rows(l.width, l.cache).ok()?,
            None => Rows {
                rows: 0,
                exact: true,
            },
        };
        let open = u64::from(l.screen.frozen().open_cells()).div_ceil(u64::from(l.width));
        let pending = u64::try_from(l.screen.pending_len()).unwrap_or(u64::MAX);
        let t = Totals {
            sealed,
            tail_counted: self.tail.rows(),
            tail_uncounted: l.frozen_end.saturating_sub(self.tail.counted_end()),
            below: open.saturating_add(pending).saturating_add(self.grid),
            grid: self.grid,
        };
        self.totals = Some(t);
        Some(t)
    }

    /// Row of the top of the view at `pos` (`None` is `Follow`), as the scrollbar counts it.
    fn offset_of(&mut self, pos: Option<Pos>) -> Option<Rows> {
        let t = self.totals()?;
        let Some(p) = pos else {
            return Some(Rows {
                rows: t.max_top(),
                exact: t.exact(),
            });
        };
        let (line, width) = (p.line.get(), self.lines.width);
        if line < self.lines.sealed_end {
            let l = &mut self.lines;
            return l.snap?.row_of_pos(width, p, l.cache).ok();
        }
        if line < self.lines.frozen_end {
            let counted = self.tail.rows_before(line);
            let before = counted.unwrap_or_else(|| {
                self.tail
                    .rows()
                    .saturating_add(line.saturating_sub(self.tail.counted_end()))
            });
            let inside = if p.off == 0 {
                0
            } else {
                u64::from(row_before(&self.lines.text(line).ok()?, width, p.off))
            };
            return Some(Rows {
                rows: t.sealed.rows.saturating_add(before).saturating_add(inside),
                exact: t.sealed.exact && counted.is_some(),
            });
        }
        let w = walk(&mut self.lines, width, p, i64::MAX).ok()?;
        Some(Rows {
            rows: t.max_top().saturating_sub(w.moved.unsigned_abs()),
            exact: t.exact() && !w.stopped_early,
        })
    }

    /// The place of absolute row `r`, a scrollbar drag. The block it lands in is counted first
    /// (bounded), so the landing is exact when that block's rows were all that was missing.
    fn place_row(&mut self, r: u64) -> Option<Dest> {
        let t = self.totals()?;
        if r < t.sealed.rows.min(t.max_top()) {
            let l = &mut self.lines;
            let snap = l.snap?;
            if let Some(g) = snap.guess_pos_at_row(l.width, r, l.cache).ok()? {
                if !g.exact {
                    let _ = snap.refine(l.width, g.pos.line, l.cache, REFINE_MAX_BYTES);
                    self.totals = None;
                }
            }
        }
        let t = self.totals()?;
        let r = r.min(t.max_top());
        if r >= t.max_top() {
            return Some(Dest::Follow);
        }
        let width = self.lines.width;
        if r < t.sealed.rows {
            let l = &mut self.lines;
            let g = l.snap?.guess_pos_at_row(width, r, l.cache).ok()??;
            return Some(Dest::At(g.pos));
        }
        let below = r.saturating_sub(t.sealed.rows);
        if below < t.tail_counted {
            let (line, k) = self.tail.line_at_row(below)?;
            let off = if k == 0 {
                0
            } else {
                offset_at_row(&self.lines.text(line).ok()?, width, k)
            };
            return Some(Dest::At(Pos {
                line: id_of(line),
                off,
            }));
        }
        let below = below.saturating_sub(t.tail_counted);
        if below < t.tail_uncounted {
            let line = self.tail.counted_end().saturating_add(below);
            return Some(Dest::At(Pos {
                line: id_of(line),
                off: 0,
            }));
        }
        let live = self.lines.live().ok()?;
        Some(
            live.pos_at_copied_row(width, below.saturating_sub(t.tail_uncounted))
                .map_or(Dest::Follow, Dest::At),
        )
    }
}

/// The stored lines a walk steps over: sealed blocks, the closed tail and the live copy.
struct Lines<'a> {
    snap: Option<&'a HistorySnapshot>,
    screen: &'a Screen,
    tables: &'a Tables,
    cache: &'a mut BlockCache,
    width: u16,
    first: u64,
    sealed_end: u64,
    frozen_end: u64,
    follow: Pos,
    /// The open line, pending rows and live rows, copied the first time a walk needs them.
    live: Option<ScreenLines>,
    loads: u32,
    lines_left: usize,
    bytes_left: u64,
}

impl Lines<'_> {
    /// The copy of the lines from the open line down.
    fn live(&mut self) -> Result<&ScreenLines, Unreadable> {
        if self.live.is_none() {
            let copy = self
                .screen
                .lines_from(self.tables, id_of(self.frozen_end), usize::MAX)
                .map_err(|_| Unreadable)?;
            self.loads = self.loads.saturating_add(1);
            self.live = Some(copy);
        }
        self.live.as_ref().ok_or(Unreadable)
    }

    /// The live line `line`, when the copy holds it.
    fn live_line(&mut self, line: u64) -> Result<Option<LineText>, Unreadable> {
        let sl = self.live()?;
        let sp = sl.space();
        Ok(line
            .checked_sub(sp.mem_first)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| sp.mem.get(i))
            .cloned())
    }

    /// Charges one line of `cells` cells to the limit. A line wider than the grid is decoded to
    /// count it, so it costs the text's real bytes (a cluster of 65 scalars is 260 bytes in a
    /// cell or two); a line of one-cell clusters costs its cells, as its text is no longer.
    fn charge(&mut self, line: u64, cells: u32) {
        self.lines_left = self.lines_left.saturating_sub(1);
        if cells <= u32::from(self.width) {
            return;
        }
        let cost = match self.text_uncharged(line) {
            Ok(t) if !t.flags.has(LineFlags::SIMPLE_WIDTH) => t.text.len() as u64,
            _ => u64::from(cells),
        };
        self.bytes_left = self.bytes_left.saturating_sub(cost);
    }

    /// What a line that does not decode reads as: empty, one row, as the width scan counts it.
    fn blank() -> LineText {
        LineText {
            text: String::new(),
            cells: 0,
            flags: LineFlags::empty(),
        }
    }
}

impl WalkLines for Lines<'_> {
    fn first(&self) -> u64 {
        self.first
    }

    fn follow(&self) -> Pos {
        self.follow
    }

    fn rows(&mut self, line: u64) -> Result<u32, Unreadable> {
        let id = id_of(line);
        let cells = self.screen.frozen().line_cells(id).unwrap_or(0);
        self.charge(line, cells);
        if line < self.sealed_end {
            let snap = self.snap.ok_or(Unreadable)?;
            return match snap.line_rows(self.width, id, self.cache) {
                Ok(r) => Ok(r.max(1)),
                Err(ReadError::Corrupt { .. }) => Ok(1),
                Err(_) => Err(Unreadable),
            };
        }
        if line < self.frozen_end {
            if cells <= u32::from(self.width) {
                return Ok(1);
            }
            return Ok(match self.screen.frozen().tail_line(line) {
                Some(l) => rows_of_text(&LineText::from(&l), self.width),
                None => 1,
            });
        }
        let width = self.width;
        Ok(self.live_line(line)?.map_or(1, |t| rows_of_text(&t, width)))
    }

    fn text(&mut self, line: u64) -> Result<LineText, Unreadable> {
        let text = self.text_uncharged(line)?;
        self.lines_left = self.lines_left.saturating_sub(1);
        self.bytes_left = self.bytes_left.saturating_sub(text.text.len() as u64);
        Ok(text)
    }

    fn span(&mut self, line: u64) -> Option<BlockSpan> {
        if line >= self.sealed_end {
            return None;
        }
        self.snap?
            .block_span(self.width, id_of(line))
            .ok()
            .flatten()
    }

    fn spent(&self) -> bool {
        self.lines_left == 0 || self.bytes_left == 0
    }
}

impl Lines<'_> {
    /// The text of `line`; every decode the walker asks for is charged by `text`.
    fn text_uncharged(&mut self, line: u64) -> Result<LineText, Unreadable> {
        let id = id_of(line);
        if line < self.sealed_end {
            let snap = self.snap.ok_or(Unreadable)?;
            return match snap.line_cached(id, self.cache) {
                Ok(Some(l)) => Ok(LineText::from(&l)),
                Ok(None) | Err(ReadError::Corrupt { .. }) => Ok(Self::blank()),
                Err(_) => Err(Unreadable),
            };
        }
        if line < self.frozen_end {
            return Ok(self
                .screen
                .frozen()
                .tail_line(line)
                .map_or_else(Self::blank, |l| LineText::from(&l)));
        }
        Ok(self.live_line(line)?.unwrap_or_else(Self::blank))
    }
}
