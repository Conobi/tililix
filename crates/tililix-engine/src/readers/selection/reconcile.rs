//! The rule that turns "what storage says about both ends" into keep, clamp or clear.

use crate::storage::{DropReason, Pos};

/// What storage says about one end.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EndState {
    /// On its text, at this position.
    At(Pos),
    /// Gone; `was` is the position it had when the selection last resolved it.
    Dropped {
        /// Where it was.
        was: Pos,
        /// Why storage dropped it.
        reason: DropReason,
    },
}

impl EndState {
    fn pos(self) -> Pos {
        match self {
            EndState::At(p) | EndState::Dropped { was: p, .. } => p,
        }
    }

    fn is_dropped(self) -> bool {
        matches!(self, EndState::Dropped { .. })
    }
}

/// What to do with the selection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reconciled {
    /// Both ends are on their text.
    Keep,
    /// Nothing honest is left to show.
    Clear,
    /// Move end `end` (an index into the array given) to `to`, the top of what is left.
    ClampFirst {
        /// Index of the end to move.
        end: usize,
        /// The oldest kept position.
        to: Pos,
    },
}

/// One rule for the three fork fixes (prune, scrollback clear, rows leaving a screen without
/// history). `oldest` is `Pos { line: first kept line, off: 0 }`. Ends are ordered by their
/// known position, ties by array index; total over every `DropReason`.
///
/// 1. both ends `At`: `Keep`;
/// 2. the reading-order last end dropped, whatever its reason: `Clear`;
/// 3. only the first dropped: `Pruned` or `Cleared` clamp it to `oldest`, any other reason clears
///    (rows deleted in the middle leave a hole that has no honest clamp).
pub fn reconcile(ends: [EndState; 2], oldest: Pos) -> Reconciled {
    let [a, b] = ends;
    let (index, first, last) = if b.pos() < a.pos() {
        (1, b, a)
    } else {
        (0, a, b)
    };
    if last.is_dropped() {
        return Reconciled::Clear;
    }
    match first {
        EndState::At(_) => Reconciled::Keep,
        EndState::Dropped {
            reason: DropReason::Pruned | DropReason::Cleared,
            ..
        } => Reconciled::ClampFirst {
            end: index,
            to: oldest,
        },
        EndState::Dropped { .. } => Reconciled::Clear,
    }
}
