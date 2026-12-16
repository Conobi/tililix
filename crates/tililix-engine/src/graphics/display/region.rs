//! Placements and scrolls inside margins (libghostty's `scrollMarginsBegin` and its restore).

use crate::graphics::budget::{cost, WorkMeter};
use crate::graphics::display::cells::{live_fixed_in, Live};
use crate::graphics::display::geometry::{clip_bottom, clip_top, grid_size};
use crate::graphics::placement::Geometry;
use crate::graphics::store::port::{sink, Anchor, ScreenPort};
use crate::graphics::store::ImageStore;
use crate::storage::Region;

#[derive(Clone, Copy, Debug)]
struct Restore {
    anchor: Anchor,
    row: u16,
    col: u16,
}

/// What `after_region_scroll` puts back. Empty for a full-screen region or an empty store.
#[derive(Debug, Default)]
pub struct ScrollPlan {
    restores: Vec<Restore>,
    visited: u32,
}

impl ScrollPlan {
    /// Fixed placements the hook looked at (0 when it had nothing to do).
    pub fn visited(&self) -> u32 {
        self.visited
    }
}

enum Verdict {
    Stay,
    Move(i64),
    Clip(Geometry, i64),
    Delete,
}

fn decide(
    store: &ImageStore,
    l: &Live,
    region: Region,
    cols: u16,
    delta: i32,
    cell: (u32, u32),
) -> Verdict {
    let (Some(p), Some(image)) = (store.placement(l.key), store.image(l.key.image)) else {
        return Verdict::Stay;
    };
    let data = image.data();
    let (grid_cols, grid_rows) = grid_size(&p.geometry, data.width, data.height, cell);
    if grid_cols == 0 || grid_rows == 0 {
        return Verdict::Stay;
    }
    let (top, bottom) = (i64::from(region.top), i64::from(region.bottom));
    let (y, x) = (i64::from(l.row), i64::from(l.col));
    let rows = i64::from(grid_rows);
    if y < top || y.saturating_add(rows).saturating_sub(1) > bottom {
        return Verdict::Stay;
    }
    let last_col = x
        .saturating_add(i64::from(grid_cols))
        .saturating_sub(1)
        .min(i64::from(cols).saturating_sub(1));
    if x < i64::from(region.left) || last_col > i64::from(region.right) {
        return Verdict::Stay;
    }
    let new_y = y.saturating_add(i64::from(delta));
    let top_clip = top.saturating_sub(new_y).max(0);
    let bottom_clip = new_y
        .saturating_add(rows)
        .saturating_sub(1)
        .saturating_sub(bottom)
        .max(0);
    if top_clip >= rows || bottom_clip >= rows {
        return Verdict::Delete;
    }
    let count = |n: i64| u32::try_from(n).unwrap_or(u32::MAX);
    if top_clip > 0 {
        return match clip_top(
            &p.geometry,
            data.width,
            data.height,
            cell,
            count(top_clip),
            grid_rows,
        ) {
            Some(g) => Verdict::Clip(g, top),
            None => Verdict::Delete,
        };
    }
    if bottom_clip > 0 {
        return match clip_bottom(
            &p.geometry,
            data.width,
            data.height,
            cell,
            count(bottom_clip),
            grid_rows,
        ) {
            Some(g) => Verdict::Clip(g, new_y),
            None => Verdict::Delete,
        };
    }
    Verdict::Move(new_y)
}

/// Before storage scrolls `region` by `delta` rows (negative up): clips and deletes the fixed
/// placements the scroll pushes over the margins, and records where each survivor must end up.
/// Pays `NODE` per placement looked at, unrefusably: a scroll has no reply to carry `Busy`, and
/// the debt makes the program's next command wait.
pub fn before_region_scroll(
    store: &mut ImageStore,
    scr: &mut dyn ScreenPort,
    region: Region,
    delta: i32,
    meter: &mut WorkMeter,
) -> ScrollPlan {
    let size = scr.size();
    if delta == 0 || region == Region::full(size) || store.index.anchors_len() == 0 {
        return ScrollPlan::default();
    }
    // A scroll that moves rows in place leaves the anchors outside the region rows where they
    // are, so only those rows are looked at; one that shifts the whole window (top margin at
    // the top, full width) moves every anchor.
    let shifts_window =
        region.top == 0 && region.left == 0 && region.right == size.cols.saturating_sub(1);
    let rows = if shifts_window {
        0..size.rows
    } else {
        region.top..region.bottom.saturating_add(1).min(size.rows)
    };
    let live = live_fixed_in(store, scr, rows);
    let visited = u32::try_from(live.len()).unwrap_or(u32::MAX);
    meter.spend_unrefusable(cost::NODE.saturating_mul(u64::from(visited)));
    let cell = scr.cell_px();
    let mut restores = Vec::with_capacity(live.len());
    let (mut clips, mut deletes) = (Vec::new(), Vec::new());
    for l in &live {
        let row = match decide(store, l, region, size.cols, delta, cell) {
            Verdict::Stay => i64::from(l.row),
            Verdict::Move(y) => y,
            Verdict::Clip(g, y) => {
                clips.push((l.key, g));
                y
            }
            Verdict::Delete => {
                deletes.push(l.key);
                continue;
            }
        };
        let last = i64::from(size.rows.saturating_sub(1));
        restores.push(Restore {
            anchor: l.anchor,
            row: u16::try_from(row.clamp(0, last)).unwrap_or(0),
            col: l.col,
        });
    }
    for (key, g) in clips {
        store.replace_geometry(key, g);
    }
    for key in deletes {
        store.remove_subtree(key, sink(scr));
    }
    ScrollPlan { restores, visited }
}

/// After storage scrolled: moves every recorded anchor to its final cell, looked up now so a
/// renumbering of lines during the scroll does not matter.
pub fn after_region_scroll(store: &mut ImageStore, scr: &mut dyn ScreenPort, plan: ScrollPlan) {
    if plan.restores.is_empty() {
        return;
    }
    for r in &plan.restores {
        let pos = scr.pos_of_cell(r.row, r.col);
        scr.retarget(r.anchor, pos);
    }
    store.touch();
}
