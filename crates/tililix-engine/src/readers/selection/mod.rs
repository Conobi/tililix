//! Selection: two ends held as storage anchors and one pure rule for what a change under them
//! means. The widget owns the [`Selection`] value; the engine owns where its text went. Every
//! call that touches anchors takes the terminal lock (`&mut ScreenSet`) and does bounded work:
//! at most four anchors resolved or moved, plus one line read for a word or a line.

mod gesture;
pub mod offset;
mod reconcile;
mod sync;
mod unit;

pub use reconcile::{reconcile, EndState, Reconciled};
pub use unit::LINE_RADIUS_CELLS;

use crate::storage::{Anchor, Pos, RowUid, ScreenKey};

/// How much text one press or drag step covers.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Granularity {
    /// The cell under the pointer.
    Char,
    /// The word under the pointer.
    Word,
    /// The logical line under the pointer.
    Line,
}

/// A pointer event on the frame the user sees, which may be older than the engine (a held frame,
/// a capture before an IL or a resize). `uid` is the row identity for a click on a live row and
/// `None` for a frozen one; `pos` is what the frame resolved.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Hit {
    /// Viewport row.
    pub row: usize,
    /// Viewport column.
    pub col: usize,
    /// Identity of the clicked live row.
    pub uid: Option<RowUid>,
    /// The position the frame resolved for the cell.
    pub pos: Pos,
    /// `Frame::live_epoch()` of the frame the click was made on.
    pub frame_live_epoch: u64,
    /// The screen the frame showed. A hit made by `Frame::hit_at` carries it and a press or drag
    /// on another screen is `Gone` (live epochs are per screen and can be equal); `None` is not
    /// checked, for a caller that already made sure.
    pub screen: Option<ScreenKey>,
}

impl Hit {
    /// A hit; the struct is `non_exhaustive` so fields can be added.
    pub const fn new(
        row: usize,
        col: usize,
        uid: Option<RowUid>,
        pos: Pos,
        frame_live_epoch: u64,
    ) -> Hit {
        Hit {
            row,
            col,
            uid,
            pos,
            frame_live_epoch,
            screen: None,
        }
    }

    /// This hit as made on a frame of `screen`.
    #[must_use]
    pub const fn on_screen(mut self, screen: ScreenKey) -> Hit {
        self.screen = Some(screen);
        self
    }
}

/// The cells a press or drag step covers, both inclusive.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Bounds {
    /// First cell in reading order.
    pub first: Pos,
    /// Last cell in reading order.
    pub last: Pos,
}

/// Why a gesture selected nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum SelectionError {
    /// The clicked text no longer exists; nothing is selected and nothing is shown.
    Gone,
    /// The host's anchor slots are used up; an old selection is kept.
    Full,
    /// The position is below the oldest kept line.
    AlreadyPruned,
}

/// What `sync` found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Synced {
    /// The highlighted range is where it was.
    Unchanged,
    /// Text moved under it; the range follows.
    Moved,
    /// The top end was clamped to the oldest kept line.
    Clamped,
    /// Nothing honest is left: the selection is released and dead.
    Cleared,
}

/// One end: its anchor and where it was at the last resolve.
#[derive(Clone, Copy, Debug)]
struct End {
    anchor: Anchor,
    at: Pos,
}

type Ends = [End; 2];

/// The last unit a drag step read, valid while the epochs match.
#[derive(Clone, Copy, Debug)]
struct UnitCache {
    granularity: Granularity,
    key: (u64, u64),
    bounds: Bounds,
}

/// A selection of one pane: the highlighted range (`shown`) and the press bounds a Shift+click
/// or a word or line drag extends from (`origin`), each held as two host anchors on one screen.
/// Plain data (`Send + Sync`); it must be `release`d (or cleared by `sync`) while the engine
/// lives, or its slots stay used.
#[must_use]
#[derive(Debug)]
pub struct Selection {
    shown: Option<Ends>,
    origin: Option<Ends>,
    screen: ScreenKey,
    granularity: Granularity,
    live: bool,
    unit: Option<UnitCache>,
    unit_reads: u32,
}

impl Selection {
    /// The highlighted range in reading order, ends inclusive and raw (a wide character is
    /// widened where the range is used); `None` before the first drag step or once dead.
    pub fn span(&self) -> Option<(Pos, Pos)> {
        if !self.live {
            return None;
        }
        let [a, b] = self.shown?;
        Some((a.at.min(b.at), a.at.max(b.at)))
    }

    /// Whether a Shift+click can extend from the press bounds.
    pub fn has_origin(&self) -> bool {
        self.live && self.origin.is_some()
    }

    /// The screen the selection lives on.
    pub fn screen(&self) -> ScreenKey {
        self.screen
    }

    /// The granularity of the last press or drag step.
    pub fn granularity(&self) -> Granularity {
        self.granularity
    }

    /// The anchors held, at most four.
    pub fn anchors(&self) -> impl Iterator<Item = Anchor> + '_ {
        self.shown
            .iter()
            .chain(self.origin.iter())
            .flatten()
            .map(|end| end.anchor)
    }

    /// Whether `a` is one of this selection's anchors (an anchor event's owner).
    pub fn owns(&self, a: Anchor) -> bool {
        self.anchors().any(|x| x == a)
    }

    /// Whether any anchor slot is still held.
    pub fn holds_anchors(&self) -> bool {
        self.anchors().next().is_some()
    }

    /// Line reads made so far (a unit cache hit makes none).
    #[doc(hidden)]
    pub fn unit_reads(&self) -> u32 {
        self.unit_reads
    }
}
