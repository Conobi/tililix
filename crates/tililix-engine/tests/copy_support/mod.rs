//! Helpers over the selection `Pane`: selecting ranges and copying them through the real driver.
#![allow(dead_code)]

use tililix_engine::readers::copy::{copy_with, CopyCut, CopyError, CopyLimits};
use tililix_engine::readers::selection::{Granularity::Char, Hit, Selection};
use tililix_engine::storage::{
    BlockCache, CellAttrs, Pos, ScreenKey, ScreenSet, StyleId, DEFAULT_CACHE_BYTES,
};

use crate::selection_support::Pane;

pub fn cache() -> BlockCache {
    BlockCache::new(DEFAULT_CACHE_BYTES)
}

/// Selects live cells (`r1`, `c1`) to (`r2`, `c2`) as a drag does.
pub fn select_live(p: &mut Pane, (r1, c1): (u16, u16), (r2, c2): (u16, u16)) {
    p.press(p.hit(r1, c1), Char).expect("a press");
    p.extend(p.hit(r2, c2), Char).expect("an extend");
}

/// A hit on position `pos` of the screen the user sees now (no row identity: a stored or known line).
pub fn hit_at(p: &Pane, pos: Pos) -> Hit {
    Hit::new(0, 0, None, pos, p.screen().live_epoch())
}

/// Selects line `k` offset `off` of `a` to that of `b`, lines counted from the oldest kept one.
pub fn select(p: &mut Pane, a: (u64, u32), b: (u64, u32)) {
    let (ha, hb) = (hit_at(p, at(p, a.0, a.1)), hit_at(p, at(p, b.0, b.1)));
    p.press(ha, Char).expect("a press");
    p.extend(hb, Char).expect("an extend");
}

/// Line `k` (counted from the oldest kept line) at offset `off`.
pub fn at(p: &Pane, k: u64, off: u32) -> Pos {
    Pos {
        line: p.first_line().saturating_add(k),
        off,
    }
}

pub fn copy_text(p: &mut Pane) -> Result<Option<String>, CopyError> {
    copy_limited(p, CopyLimits::default())
}

pub fn copy_limited(p: &mut Pane, limits: CopyLimits) -> Result<Option<String>, CopyError> {
    let Pane { rig, sel, .. } = p;
    let sel = sel.as_mut().expect("a selection");
    let set = rig.screens_mut();
    copy_with(
        limits,
        |f: &mut dyn FnMut(&mut ScreenSet, &mut Selection)| f(&mut *set, &mut *sel),
        &mut cache(),
    )
}

/// The cut alone, taken under the "lock" (`&mut ScreenSet`).
pub fn take(p: &mut Pane, limits: CopyLimits) -> Result<Option<CopyCut>, CopyError> {
    let Pane { rig, sel, .. } = p;
    CopyCut::take_with(
        rig.screens_mut(),
        sel.as_mut().expect("a selection"),
        limits,
    )
}

/// Writes `ch` into a live cell past the parser (a parser never stores a control scalar).
pub fn put_scalar(p: &mut Pane, row: u16, col: u16, ch: char) {
    let g = p.rig.screens_mut().get_mut(ScreenKey::Primary).grid_mut();
    let _ = g.put(row, col, ch, 1, StyleId::DEFAULT, CellAttrs::default());
}
