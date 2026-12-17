//! The Kitty draw list inside `Frame::begin`: resolves under the same lock hold as the rows.
//!
//! The frame is its own [`ViewLocator`]: it places a fixed placement from the anchor's place in
//! the screen and the frame's own geometry (`origin`, the frame row of live row 0), so no list
//! of anchor rows crosses the crate boundary, in a live view and in a scrolled one.

use super::{Frame, FrameRow, RowKind, KITTY_LOCATE_MAX};
use crate::graphics::display::geometry::grid_size;
use crate::graphics::placement::Anchored;
use crate::graphics::resolve::ViewLocator;
use crate::graphics::scanner::{placeholder_cell, PlaceholderCell};
use crate::graphics::store::port::Anchor;
use crate::graphics::store::{GraphicsState, ImageStore};
use crate::readers::view::FrameLocals;
use crate::storage::wrap::row_col_of;
use crate::storage::{
    AboveScan, AnchorState, LineId, Pos, RowKey, Screen, TableSnapshot, ViewTop, ROWS_ABOVE_CAP,
};

/// Links of a relative-placement chain a root can be away from the placement shown (spec depth).
const CHAIN_DEPTH_MAX: u64 = 8;

/// How far above a window a placement can still reach into it, in rows: the tallest placement
/// plus the vertical offsets of a whole relative chain. Anything farther is not a candidate.
fn reach_rows(store: &ImageStore, cell: (u32, u32)) -> u64 {
    let (mut tallest, mut offset) = (0_u64, 0_u64);
    for (key, p) in store.index.iter() {
        if let Some(image) = store.image(key.image) {
            let data = image.data();
            let rows = grid_size(&p.geometry, data.width, data.height, cell).1;
            tallest = tallest.max(u64::from(rows));
        }
        if let Anchored::Relative { dv, .. } = p.anchored {
            offset = offset.max(u64::from(dv.unsigned_abs()));
        }
    }
    tallest.saturating_add(offset.saturating_mul(CHAIN_DEPTH_MAX))
}

/// The frame's own rows as a view: placeholders come from the cells, fixed placements are
/// located from the screen's anchors.
struct FrameLocator<'a> {
    screen: &'a Screen,
    rows: &'a [FrameRow],
    snapshot: Option<&'a TableSnapshot>,
    locals: &'a FrameLocals,
    cell: (u32, u32),
    cols: u16,
    /// Rows of the window this capture shows (a scrolled frame has not built them yet).
    window: u16,
    epoch: u64,
    /// The frame row of live row 0; `None` when it is beyond what the screen can say.
    origin: Option<i64>,
    /// One key per live row, top to bottom.
    live: &'a [RowKey],
    /// The rows hold the view this capture shows (a viewport frame fills its rows later).
    rows_current: bool,
    /// Lines walked above the grid that this capture may still pay for.
    budget: usize,
    /// Shared by every lookup of this capture: each wrapped line is walked once.
    scan: AboveScan,
    locates: u32,
    /// Walks refused for want of budget: placements a bigger budget would have placed.
    refused: u32,
    /// The oldest line an anchor can have and still reach the window (see [`reach_rows`]).
    lowest_line: u64,
    /// The first line that can hold an anchor at all.
    first_line: LineId,
    /// Anchors that can reach the window, with their positions, sorted by anchor; built on the
    /// first lookup from the storage anchor queries, so hidden placements cost no lookup.
    candidates: Option<Vec<(Anchor, Pos)>>,
}

fn mix(acc: u64, v: u64) -> u64 {
    acc.rotate_left(7).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ v
}

impl FrameLocator<'_> {
    /// The position of `anchor` when it can reach the window; `None` when it is dropped or far
    /// beyond any placement's reach.
    fn candidate(&mut self, anchor: Anchor) -> Option<Pos> {
        if self.candidates.is_none() {
            let mut found = Vec::new();
            let end = Pos {
                line: LineId::ORIGIN.saturating_add(u64::MAX),
                off: u32::MAX,
            };
            let start = Pos {
                line: self.first_line,
                off: 0,
            };
            self.screen.anchors_in_lines(start..end, &mut found);
            let lowest = self.lowest_line;
            found.retain(|(_, pos)| pos.line.get() >= lowest);
            found.sort_unstable_by_key(|(a, _)| *a);
            self.candidates = Some(found);
        }
        let found = self.candidates.as_deref()?;
        let at = found.binary_search_by_key(&anchor, |(a, _)| *a).ok()?;
        found.get(at).map(|(_, pos)| *pos)
    }

    /// The live row holding `pos`, with the column in it.
    fn live_cell(&self, line: u64, off: u32) -> Option<(usize, u32)> {
        let at = self
            .live
            .partition_point(|k| (k.line.get(), k.start) <= (line, off));
        let row = at.checked_sub(1)?;
        let key = self.live.get(row)?;
        (key.line.get() == line).then(|| (row, off.saturating_sub(key.start)))
    }
}

impl ViewLocator for FrameLocator<'_> {
    fn rows(&self) -> u16 {
        self.window
    }
    fn cols(&self) -> u16 {
        self.cols
    }
    fn cell_px(&self) -> (u32, u32) {
        self.cell
    }
    fn epoch(&mut self) -> u64 {
        self.epoch
    }
    fn locate(&mut self, anchor: Anchor) -> Option<(i32, u16)> {
        let origin = self.origin?;
        let pos = self.candidate(anchor)?;
        self.locates = self.locates.saturating_add(1);
        let clamp = |v: i64| i32::try_from(v).ok();
        if let Some((row, col)) = self.live_cell(pos.line.get(), pos.off) {
            let row = origin.checked_add(i64::try_from(row).ok()?)?;
            return Some((clamp(row)?, u16::try_from(col).unwrap_or(u16::MAX)));
        }
        if self.budget == 0 {
            self.refused = self.refused.saturating_add(1);
            return None;
        }
        self.budget = self.budget.saturating_sub(1);
        let up = self.screen.rows_above_live_with(&mut self.scan, anchor)?;
        if up == 0 || up >= ROWS_ABOVE_CAP {
            return None;
        }
        let row = origin.checked_sub(i64::from(up))?;
        let col = row_col_of(pos.off, self.cols.max(1)).1;
        Some((clamp(row)?, col))
    }
    fn placeholders(&self, row: u16, out: &mut Vec<PlaceholderCell>) {
        if !self.rows_current {
            return;
        }
        let Some(r) = self.rows.get(usize::from(row)) else {
            return;
        };
        let mut buf = [0_u8; 4];
        for (col, cell) in r.cells().iter().enumerate() {
            let (text, style) = match r.kind() {
                RowKind::Live => {
                    let Some(snapshot) = self.snapshot.filter(|_| r.flags().kitty_placeholder())
                    else {
                        return;
                    };
                    let text = match cell.cluster_index() {
                        Some(i) => snapshot.cluster(i),
                        None => match cell.scalar() {
                            Some(ch) => ch.encode_utf8(&mut buf),
                            None => continue,
                        },
                    };
                    (text, snapshot.style(cell.style()))
                }
                RowKind::Frozen => {
                    let text = match cell.cluster_index() {
                        Some(i) => self.locals.resolve_cluster(i),
                        None => match cell.scalar() {
                            Some(ch) => ch.encode_utf8(&mut buf),
                            None => continue,
                        },
                    };
                    (text, self.locals.resolve_style(cell.style()))
                }
                _ => return,
            };
            let Ok(col) = u16::try_from(col) else { break };
            if let Some(c) = placeholder_cell(col, text, &style) {
                out.push(c);
            }
        }
    }
}

impl Frame {
    /// The frame row of live row 0 for the view `top` selects, or `None` when the screen cannot
    /// say (an anchor `ROWS_ABOVE_CAP` or more rows above the grid).
    fn view_origin(
        &self,
        screen: &Screen,
        top: ViewTop,
        window: u16,
        live: &[RowKey],
    ) -> Option<i64> {
        let ViewTop::At(anchor) = top else {
            return Some(0);
        };
        let pos = match screen.anchor_pos(anchor) {
            AnchorState::At(p) | AnchorState::Clamped(p) => p,
            // a dropped anchor shows the newest rows: the grid's bottom is the window's bottom
            AnchorState::Dropped(_) => {
                return i64::from(window).checked_sub(i64::from(screen.size().rows));
            }
        };
        match screen.rows_above_live(anchor)? {
            0 => {
                let at =
                    live.partition_point(|k| (k.line.get(), k.start) <= (pos.line.get(), pos.off));
                let row = i64::try_from(at.saturating_sub(1)).ok()?;
                Some(row.checked_neg()?)
            }
            n if n < ROWS_ABOVE_CAP => Some(i64::from(n)),
            _ => None,
        }
    }

    /// Resolves the Kitty placements of `graphics` into `self.kitty`, once, last in
    /// `begin`. A changed list bumps the frame generation and marks the report changed.
    #[cold]
    #[inline(never)]
    pub(super) fn capture_graphics(
        &mut self,
        screen: &Screen,
        top: ViewTop,
        graphics: Option<&mut GraphicsState>,
        now_ms: u64,
        locator: Option<&mut dyn ViewLocator>,
    ) {
        let Some(graphics) = graphics else { return };
        graphics.set_now_ms(now_ms);
        let scrolled = matches!(top, ViewTop::At(_));
        if scrolled {
            let mut live = std::mem::take(&mut self.view.live_keys);
            screen.live_keys(&mut live);
            self.view.live_keys = live;
        }
        let window = if scrolled {
            self.view.window
        } else {
            u16::try_from(self.rows.len()).unwrap_or(u16::MAX)
        };
        let origin = {
            let live = if scrolled {
                &self.view.live_keys
            } else {
                &self.keys
            };
            self.view_origin(screen, top, window, live)
        };
        let rows_current = !scrolled || self.view.rows_match;
        let hs = screen.history_state();
        let cell = self.cell_px;
        let reach = match self.reach {
            Some((mutations, at, rows))
                if mutations == graphics.images.mutations() && at == cell =>
            {
                rows
            }
            _ => {
                let rows = reach_rows(&graphics.images, cell);
                self.reach = Some((graphics.images.mutations(), cell, rows));
                rows
            }
        };
        let Frame {
            rows,
            keys,
            snapshot,
            kitty,
            layout_gen,
            live_epoch,
            cell_px,
            cols,
            generation,
            report,
            view,
            ..
        } = self;
        let live: &[RowKey] = if scrolled { &view.live_keys } else { keys };
        // A view that is not ready still changes the pending flag, so a new generation of the
        // list counts as a change whichever way `resolve` answered.
        let before = kitty.generation;
        let (rebuilt, locates) = match locator {
            Some(host) => (graphics.resolve(host, kitty).unwrap_or(false), 0),
            None => {
                let mut epoch = mix(*layout_gen, *live_epoch);
                for k in live {
                    epoch = mix(epoch, mix(k.line.get(), u64::from(k.start)));
                }
                for v in [
                    u64::try_from(screen.pending_len()).unwrap_or(u64::MAX),
                    u64::from(screen.frozen().open_cells()),
                    hs.first_line.get(),
                    hs.frozen_end.get(),
                    hs.sealed_end.get(),
                    hs.tail_epoch,
                    hs.clear_epoch,
                    origin.map_or(u64::MAX, |o| u64::from_ne_bytes(o.to_ne_bytes())),
                    view.top_pos
                        .map_or(0, |p| mix(p.line.get(), u64::from(p.off))),
                    u64::from(rows_current),
                ] {
                    epoch = mix(epoch, v);
                }
                for r in rows.iter().filter(|r| r.flags().kitty_placeholder()) {
                    epoch = mix(epoch, r.stamp);
                }
                let mut own = FrameLocator {
                    screen,
                    rows: rows.as_slice(),
                    snapshot: snapshot.as_deref(),
                    locals: &view.locals,
                    cell: *cell_px,
                    cols: u16::try_from(*cols).unwrap_or(u16::MAX),
                    window,
                    epoch,
                    origin,
                    live,
                    rows_current,
                    budget: KITTY_LOCATE_MAX,
                    scan: AboveScan::default(),
                    locates: 0,
                    refused: 0,
                    lowest_line: live.first().map_or(0, |k| k.line.get()).saturating_sub(
                        u64::try_from(origin.unwrap_or(0).max(0))
                            .unwrap_or(0)
                            .saturating_add(reach),
                    ),
                    first_line: hs.first_line,
                    candidates: None,
                };
                let rebuilt = graphics.resolve(&mut own, kitty).unwrap_or(false);
                report.locate_walks = report.locate_walks.max(own.scan.walks());
                report.locate_refused = report.locate_refused.max(own.refused);
                (rebuilt, own.locates)
            }
        };
        report.locates = report.locates.max(locates);
        if rebuilt || kitty.generation != before {
            *generation = generation.saturating_add(1);
            report.changed = true;
        }
        if scrolled && !rows_current {
            let virtual_images = graphics
                .images
                .index
                .iter()
                .any(|(_, p)| matches!(p.anchored, Anchored::Virtual));
            if virtual_images {
                report.graphics_deferred = true;
                report.needs_retry = true;
            }
        }
    }
}
