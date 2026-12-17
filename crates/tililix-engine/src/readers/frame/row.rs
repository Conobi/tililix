//! One row of a frame: its cells, and the identity and stamp a reader compares.

use crate::storage::{Cell, RowFlags, RowKey, RowUid};

/// What a frame row shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RowKind {
    /// A copy of a live grid row.
    Live,
    /// A row of scrolled-back history.
    Frozen,
    /// Nothing: a blank row.
    Blank,
    /// A quarantined history block: a marker row.
    Corrupt,
}

/// Row identity: equality only, never reused.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RowId {
    /// No identity (blank and corrupt rows).
    None,
    /// A live row object.
    Live(RowUid),
    /// A history row, by its key.
    Frozen(RowKey),
}

/// One window row. It moves between indexes, cells and all, when the screen scrolls.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FrameRow {
    pub(in crate::readers) cells: Vec<Cell>,
    pub(in crate::readers) key: Option<RowKey>,
    pub(in crate::readers) uid: Option<RowUid>,
    pub(in crate::readers) flags: RowFlags,
    pub(in crate::readers) kind: RowKind,
    pub(in crate::readers) stamp: u64,
}

impl FrameRow {
    /// A blank row with no cells: what `Default` and an out-of-range read give.
    pub(crate) const EMPTY: FrameRow = FrameRow {
        cells: Vec::new(),
        key: None,
        uid: None,
        flags: RowFlags::EMPTY,
        kind: RowKind::Blank,
        stamp: 0,
    };

    /// A live row for tests of the code that builds rows.
    #[doc(hidden)]
    pub fn live_for_test(uid: RowUid, key: Option<RowKey>, cells: Vec<Cell>) -> FrameRow {
        FrameRow {
            cells,
            key,
            uid: Some(uid),
            flags: RowFlags::EMPTY,
            kind: RowKind::Live,
            stamp: 0,
        }
    }

    /// The cells, as many as the frame has columns.
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// What the row shows.
    pub fn kind(&self) -> RowKind {
        self.kind
    }

    /// The row's place in the line numbering; `None` for blank and corrupt rows.
    pub fn key(&self) -> Option<RowKey> {
        self.key
    }

    /// Whether the row continues on the next one.
    pub fn wraps(&self) -> bool {
        self.flags.wrap()
    }

    /// The row's flags.
    pub fn flags(&self) -> RowFlags {
        self.flags
    }

    /// The row's identity.
    pub fn id(&self) -> RowId {
        match (self.kind, self.uid, self.key) {
            (RowKind::Live, Some(uid), _) => RowId::Live(uid),
            (RowKind::Frozen, _, Some(key)) => RowId::Frozen(key),
            _ => RowId::None,
        }
    }
}

impl Default for FrameRow {
    fn default() -> FrameRow {
        FrameRow::EMPTY
    }
}
