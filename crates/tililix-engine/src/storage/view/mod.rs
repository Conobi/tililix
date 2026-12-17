//! The viewport: which rows a frame shows, which of them the renderer already holds, and the
//! rows themselves, produced without decoding more than the window's blocks.

mod fill;
mod plan;

use crate::storage::block::LinkOwned;
use crate::storage::cell::Cell;
use crate::storage::grid::RowFlags;
use crate::storage::history::HistorySnapshot;
use crate::storage::ids::{Gen, LineId, RowKey, RowUid};
use crate::storage::style::{LinkId, Style, StyleId};
use crate::storage::{Anchor, FrozenLine};

/// Where a view starts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewTop {
    /// The newest rows: the live grid at the bottom, history above it.
    Follow,
    /// The row holding this anchor at the top; a dropped anchor falls back to `Follow`.
    At(Anchor),
}

/// A live row the renderer already holds: its identity and the generation it was copied at.
#[derive(Clone, Copy, Debug)]
pub struct HeldRow {
    /// The row's identity.
    pub uid: RowUid,
    /// The capture generation the renderer copied it at.
    pub stamp: Gen,
}

/// Where [`ViewPlan::fill`] puts the rows. Cells of a stored row use frame-local ids handed out
/// by the `local_*` methods, so a frame never depends on the shared tables staying unchanged.
pub trait RowSink {
    /// A live row copied: its uid, change clock, flags and cells (shared-table ids).
    fn push_live_copy(&mut self, uid: RowUid, changed_at: u64, flags: RowFlags, cells: &[Cell]);
    /// A held live row that did not change.
    fn push_live_keep(&mut self, uid: RowUid);
    /// A stored row: flags and cells with frame-local ids.
    fn push_frozen(&mut self, flags: RowFlags, cells: &[Cell]);
    /// A row above the content.
    fn push_blank(&mut self);
    /// A row of a block that failed to decode.
    fn push_corrupt(&mut self);
    /// Frame-local id for a style (its `link` field already holds the frame-local link id).
    fn local_style(&mut self, style: &Style) -> StyleId;
    /// Frame-local cluster-pool index for a grapheme cluster (used with `Content::cluster`).
    fn local_cluster(&mut self, text: &str) -> u32;
    /// Frame-local id for a hyperlink.
    fn local_link(&mut self, link: &LinkOwned) -> LinkId;

    /// A stored row with its place in the line numbering. Defaults to [`RowSink::push_frozen`].
    fn push_frozen_at(&mut self, key: RowKey, flags: RowFlags, cells: &[Cell]) {
        let _ = key;
        self.push_frozen(flags, cells);
    }
    /// A live or pending row copied, with its key. Defaults to [`RowSink::push_live_copy`].
    fn push_live_copy_at(
        &mut self,
        key: RowKey,
        uid: RowUid,
        changed_at: u64,
        flags: RowFlags,
        cells: &[Cell],
    ) {
        let _ = key;
        self.push_live_copy(uid, changed_at, flags, cells);
    }
    /// A held live row that did not change, with its key. Defaults to [`RowSink::push_live_keep`].
    fn push_live_keep_at(&mut self, key: RowKey, uid: RowUid) {
        let _ = key;
        self.push_live_keep(uid);
    }
}

/// Most bytes of stored text a plan copies; the rest of the window is blank.
pub(crate) const MAX_PLAN_COPY: usize = 4 * 1024 * 1024;

/// How a sealed segment starts.
pub(crate) enum SealedStart {
    /// The last `rows` rows of the sealed history (blank-padded above when it is shorter).
    Last,
    /// From a cell offset of a line, forward.
    From { line: LineId, off: u32 },
}

/// A live or pending row in a plan: kept or copied.
pub(crate) enum LivePlan {
    Keep(RowUid, RowKey),
    Copy {
        uid: RowUid,
        key: RowKey,
        changed_at: u64,
        flags: RowFlags,
        cells: Vec<Cell>,
    },
}

pub(crate) enum Segment {
    Blank(u16),
    Sealed {
        snap: HistorySnapshot,
        start: SealedStart,
        rows: u16,
    },
    Copied {
        lines: Vec<FrozenLine>,
        skip: u32,
        rows: u16,
    },
    Live(Vec<LivePlan>),
}

/// What a frame shows, top to bottom. It owns a snapshot and copies of the unsealed text, so
/// `fill` runs without the screen.
pub struct ViewPlan {
    pub(crate) width: u16,
    pub(crate) window: u16,
    pub(crate) segments: Vec<Segment>,
}
