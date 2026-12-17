//! Keeping a selection true to its text: `sync`, and giving its anchors back.

use super::reconcile::{reconcile, EndState, Reconciled};
use super::{End, Ends, Selection, Synced};
use crate::storage::{AnchorState, DropReason, Pos, Screen, ScreenKey, ScreenSet};

/// Where storage has an end now, or why it dropped it.
fn resolve_end(screen: &Screen, end: End) -> Result<Pos, DropReason> {
    match screen.anchor_pos(end.anchor) {
        AnchorState::At(p) | AnchorState::Clamped(p) => Ok(p),
        AnchorState::Dropped(reason) => Err(reason),
    }
}

/// The verdict for a pair and the fresh position of each survivor. `reconcile` gets the
/// positions of the last resolve for both ends: fresh and stale positions do not compare
/// (a screen without history renumbers its lines), and the rule only uses them to order the ends.
fn judge(screen: &Screen, ends: &Ends, oldest: Pos) -> (Reconciled, [Option<Pos>; 2]) {
    let [a, b] = *ends;
    let (na, nb) = (resolve_end(screen, a), resolve_end(screen, b));
    let state = |end: End, now: Result<Pos, DropReason>| match now {
        Ok(_) => EndState::At(end.at),
        Err(reason) => EndState::Dropped {
            was: end.at,
            reason,
        },
    };
    let verdict = reconcile([state(a, na), state(b, nb)], oldest);
    (verdict, [na.ok(), nb.ok()])
}

/// What happened to the highlighted pair.
enum Fate {
    Same,
    Moved,
    Clamped,
    Gone,
}

fn settle_shown(screen: &mut Screen, ends: &mut Ends, oldest: Pos) -> Fate {
    let (verdict, now) = judge(screen, ends, oldest);
    match verdict {
        Reconciled::Keep => {
            let mut moved = false;
            for (end, p) in ends.iter_mut().zip(now) {
                if let Some(p) = p.filter(|p| *p != end.at) {
                    end.at = p;
                    moved = true;
                }
            }
            if moved {
                Fate::Moved
            } else {
                Fate::Same
            }
        }
        Reconciled::ClampFirst { end, to } => {
            let Some(target) = ends.get(end).copied() else {
                return Fate::Gone;
            };
            if screen.retarget(target.anchor, to).is_err() {
                return Fate::Gone;
            }
            for (i, (e, p)) in ends.iter_mut().zip(now).enumerate() {
                if i == end {
                    e.at = to;
                } else if let Some(p) = p {
                    e.at = p;
                }
            }
            Fate::Clamped
        }
        Reconciled::Clear => Fate::Gone,
    }
}

impl Selection {
    /// Resolves the anchors and applies `reconcile`. Call it inside every capture's lock hold
    /// before `begin`, and before a copy reads. If `active` is not the selection's screen the
    /// selection is released (there is no "kept but hidden"). Dropped anchors are untracked,
    /// a clamped end is `retarget`ed, a dropped `origin` is only voided. At most four anchors
    /// are resolved and one moved.
    pub fn sync(&mut self, set: &mut ScreenSet, active: ScreenKey) -> Synced {
        if !self.live {
            return Synced::Cleared;
        }
        if self.screen != active {
            self.release_in(set);
            return Synced::Cleared;
        }
        let screen = set.get_mut(self.screen);
        let oldest = Pos {
            line: screen.history_state().first_line,
            off: 0,
        };
        let mut result = Synced::Unchanged;
        if let Some(mut ends) = self.shown {
            match settle_shown(screen, &mut ends, oldest) {
                Fate::Gone => {
                    self.release_in(set);
                    return Synced::Cleared;
                }
                Fate::Clamped => result = Synced::Clamped,
                Fate::Moved => result = Synced::Moved,
                Fate::Same => {}
            }
            self.shown = Some(ends);
        }
        if let Some(mut ends) = self.origin {
            let (verdict, now) = judge(screen, &ends, oldest);
            if verdict == Reconciled::Keep {
                for (end, p) in ends.iter_mut().zip(now) {
                    if let Some(p) = p {
                        end.at = p;
                    }
                }
                self.origin = Some(ends);
            } else {
                for end in ends {
                    screen.untrack(end.anchor);
                }
                self.origin = None;
            }
        }
        if self.shown.is_none() && self.origin.is_none() {
            self.live = false;
            self.unit = None;
            return Synced::Cleared;
        }
        result
    }

    /// Untracks every anchor and marks the selection dead.
    pub(super) fn release_in(&mut self, set: &mut ScreenSet) {
        let screen = set.get_mut(self.screen);
        for end in self
            .shown
            .take()
            .into_iter()
            .chain(self.origin.take())
            .flatten()
        {
            screen.untrack(end.anchor);
        }
        self.live = false;
        self.unit = None;
    }

    /// Gives every anchor back. Call it when the selection is replaced, dropped by a key, or
    /// the pane closes; a selection dropped without it holds its slots until the engine goes.
    pub fn release(mut self, set: &mut ScreenSet) {
        self.release_in(set);
    }
}
