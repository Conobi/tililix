//! Resolving the store into the draw list a renderer paints: which placements show, where,
//! at what size and in which order.

mod chain;
pub mod view;
mod virt;

use crate::graphics::display::geometry::{
    cell_offset, grid_size, layer_of, pixel_size, source_rect, Layer, Src,
};
use crate::graphics::placement::{Anchored, PlacementKey};
use crate::graphics::scanner::PlaceholderCell;
use crate::graphics::store::port::Anchor;
use crate::graphics::store::GraphicsState;
use crate::graphics::store::{ImageData, ImageStore};
use crate::storage::ScreenKey;
use crate::sync::Arc;

use view::ResolveKey;
pub use view::ViewState;

/// The most placements one frame lists.
pub const MAX_DRAWN_PLACEMENTS: usize = 1_024;
/// The most placeholder runs one resolve reads.
pub const MAX_RUNS: usize = 8_192;

/// How a listed placement was positioned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // the variant names are the kinds
pub enum Kind {
    Fixed,
    Relative,
    Virtual,
}

/// The view is not ready to resolve (no rows or no columns).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotReady;

/// One image to paint: where, how big, from which part of the image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // `offset_*` are pixels from the cell corner; `view_*` may be negative
pub struct ResolvedPlacement {
    pub key: PlacementKey,
    pub kind: Kind,
    pub layer: Layer,
    pub z: i32,
    pub view_row: i32,
    pub view_col: i32,
    pub cols: u32,
    pub rows: u32,
    pub offset_x: u32,
    pub offset_y: u32,
    pub source: Src,
    pub dest_w: u32,
    pub dest_h: u32,
}

/// The draw list of a frame, shared with the renderer by `Arc`; pixels are shared too.
#[derive(Clone, Debug)]
pub struct KittyFrame {
    /// Counts changed lists of this screen; never decreases.
    pub generation: u64,
    /// The screen the list belongs to.
    pub screen: ScreenKey,
    /// An image a placeholder names is still arriving.
    pub pending: bool,
    /// In draw order, at most [`MAX_DRAWN_PLACEMENTS`].
    pub placements: Vec<ResolvedPlacement>,
    /// The images the list uses, by id.
    pub images: Vec<Arc<ImageData>>,
}

impl KittyFrame {
    /// An empty list for `screen`.
    pub fn empty(screen: ScreenKey) -> KittyFrame {
        KittyFrame {
            generation: 0,
            screen,
            pending: false,
            placements: Vec::new(),
            images: Vec::new(),
        }
    }
}

/// What `resolve` needs to know about the visible window.
pub trait ViewLocator {
    /// Rows of the window.
    fn rows(&self) -> u16;
    /// Columns of the window.
    fn cols(&self) -> u16;
    /// Cell size in pixels; `(0, 0)` while unknown.
    fn cell_px(&self) -> (u32, u32);
    /// Changes whenever an anchor's row or a placeholder cell could have changed.
    fn epoch(&mut self) -> u64;
    /// Window row (negative above it) and column of `anchor`; `None` when it was dropped.
    fn locate(&mut self, anchor: Anchor) -> Option<(i32, u16)>;
    /// Appends the placeholder cells of window row `row`, in column order.
    fn placeholders(&self, row: u16, out: &mut Vec<PlaceholderCell>);
}

impl GraphicsState {
    /// Rebuilds `out` for `view`. `Ok(false)` (no work, no allocation) when nothing it depends
    /// on changed; `Ok(true)` when the list, the pending flag or the images changed.
    pub fn resolve(
        &mut self,
        view: &mut dyn ViewLocator,
        out: &mut Arc<KittyFrame>,
    ) -> Result<bool, NotReady> {
        if view.rows() == 0 || view.cols() == 0 {
            if !out.pending {
                let f = Arc::make_mut(out);
                f.pending = true;
                self.view.frames = self.view.frames.saturating_add(1);
                f.generation = self.view.frames;
            }
            return Err(NotReady);
        }
        let mut key = ResolveKey {
            mutations: self.images.mutations(),
            epoch: view.epoch(),
            cell: view.cell_px(),
            rows: view.rows(),
            cols: view.cols(),
        };
        if self.view.key == Some(key) && out.screen == self.screen {
            return Ok(false);
        }
        let mut pending = virt::build(&self.images, &mut self.view, view);
        if self.feed_visible_animations() {
            // A catch-up changed a shown frame: the image pointers just collected are stale.
            pending = virt::build(&self.images, &mut self.view, view);
        }
        key.mutations = self.images.mutations(); // after the call: a catch-up bumped it
        self.view.key = Some(key);
        let vs = &self.view;
        let same = out.screen == self.screen
            && out.pending == pending
            && out.placements == vs.scratch
            && out.images.len() == vs.images.len()
            && out
                .images
                .iter()
                .zip(&vs.images)
                .all(|(a, b)| Arc::ptr_eq(a, b));
        if same {
            return Ok(false);
        }
        let f = Arc::make_mut(out);
        f.screen = self.screen;
        f.pending = pending;
        f.placements.clear();
        f.placements.extend_from_slice(&vs.scratch);
        f.images.clear();
        f.images.extend(vs.images.iter().cloned());
        self.view.frames = self.view.frames.saturating_add(1);
        f.generation = self.view.frames;
        Ok(true)
    }

    /// Tells the animation clock which images the new list shows and catches up the ones that
    /// just came into view. True when that changed a shown frame (`Image::data()` is a new buffer).
    fn feed_visible_animations(&mut self) -> bool {
        let mut ids = std::mem::take(&mut self.view.visible);
        ids.clear();
        ids.extend(self.view.scratch.iter().map(|e| e.key.image));
        ids.sort_unstable();
        ids.dedup();
        ids.truncate(crate::graphics::animation::tick::MAX_VISIBLE_IDS);
        let moved = self.note_visible(&ids, self.view.now_ms);
        self.view.visible = ids;
        moved
    }

    /// The time the animation code reads; set by the frame capture.
    pub fn set_now_ms(&mut self, now_ms: u64) {
        self.view.now_ms = now_ms;
    }
}

/// Whether a `cols` x `rows` block with its corner at `(row, col)` shows in a window.
fn overlaps(row: i64, col: i64, cols: u32, rows: u32, win_rows: u16, win_cols: u16) -> bool {
    row.saturating_add(i64::from(rows)) > 0
        && row < i64::from(win_rows)
        && col.saturating_add(i64::from(cols)) > 0
        && col < i64::from(win_cols)
}

/// The entry of a fixed or relative placement whose corner is at `(row, col)`, when it shows.
pub(crate) fn entry_for(
    store: &ImageStore,
    key: PlacementKey,
    kind: Kind,
    row: i64,
    col: i64,
    view: &dyn ViewLocator,
) -> Option<ResolvedPlacement> {
    let p = store.placement(key)?;
    let data = store.image(key.image)?.data();
    let cell = view.cell_px();
    let (cols, rows) = grid_size(&p.geometry, data.width, data.height, cell);
    if cols == 0 || rows == 0 || !overlaps(row, col, cols, rows, view.rows(), view.cols()) {
        return None;
    }
    let src = source_rect(&p.geometry, data.width, data.height);
    let (dest_w, dest_h) = pixel_size(&p.geometry, src, cell);
    let (offset_x, offset_y) = cell_offset(&p.geometry, cell);
    let clamp = |v: i64| i32::try_from(v).unwrap_or(if v < 0 { i32::MIN } else { i32::MAX });
    Some(ResolvedPlacement {
        key,
        kind,
        layer: layer_of(p.geometry.z),
        z: p.geometry.z,
        view_row: clamp(row),
        view_col: clamp(col),
        cols,
        rows,
        offset_x,
        offset_y,
        source: src,
        dest_w,
        dest_h,
    })
}

/// Fixed placements, then relative ones, into `out`.
pub(crate) fn push_positioned(
    store: &ImageStore,
    view: &mut dyn ViewLocator,
    runs: &[virt::ScanRun],
    out: &mut Vec<ResolvedPlacement>,
    chain_errors: &mut u64,
) {
    let corners = chain::virtual_corners(runs);
    for (key, p) in store.index.iter() {
        let found = match p.anchored {
            Anchored::Fixed { anchor } => view
                .locate(anchor)
                .map(|(r, c)| (Kind::Fixed, i64::from(r), i64::from(c))),
            Anchored::Relative { .. } => chain::position(store, *key, view, &corners, chain_errors)
                .map(|(r, c)| (Kind::Relative, r, c)),
            Anchored::Virtual => None,
        };
        if let Some((kind, row, col)) = found {
            if let Some(e) = entry_for(store, *key, kind, row, col, &*view) {
                out.push(e);
            }
        }
    }
}
