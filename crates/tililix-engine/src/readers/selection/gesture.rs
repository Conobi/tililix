//! Presses and drags: the click is resolved against the live screen, then anchored.

use super::unit::bounds_at;
use super::{Bounds, End, Ends, Granularity, Hit, Selection, SelectionError, Synced, UnitCache};
use crate::storage::anchor::Place;
use crate::storage::{AnchorError, AnchorPolicy, BlockCache, Pos, Screen, ScreenKey, ScreenSet};

fn refusal(e: AnchorError) -> SelectionError {
    match e {
        AnchorError::Full => SelectionError::Full,
        AnchorError::AlreadyPruned => SelectionError::AlreadyPruned,
    }
}

/// Tracks both ends or neither: the first anchor is untracked when the second is refused.
pub(super) fn track_pair(screen: &mut Screen, a: Pos, b: Pos) -> Result<Ends, SelectionError> {
    let first = screen
        .track_host(a, AnchorPolicy::DropOnChange)
        .map_err(refusal)?;
    match screen.track_host(b, AnchorPolicy::DropOnChange) {
        Ok(second) => Ok([
            End {
                anchor: first,
                at: a,
            },
            End {
                anchor: second,
                at: b,
            },
        ]),
        Err(e) => {
            screen.untrack(first);
            Err(refusal(e))
        }
    }
}

/// The position a click names on the screen as it is now (Choice 2), or `Gone`.
pub(super) fn resolve(screen: &Screen, hit: &Hit) -> Result<Pos, SelectionError> {
    if hit.screen.is_some_and(|key| key != screen.key()) {
        return Err(SelectionError::Gone);
    }
    if screen.live_epoch() == hit.frame_live_epoch {
        return Ok(hit.pos);
    }
    match hit.uid {
        Some(uid) => {
            if let Some(row) = screen.find_row_uid(uid) {
                let last = screen.size().cols.saturating_sub(1);
                let col = u16::try_from(hit.col).unwrap_or(u16::MAX).min(last);
                return screen.pos_of_cell(row, col).ok_or(SelectionError::Gone);
            }
            match screen.place_of_pos(hit.pos) {
                Ok(Place::Frozen(_) | Place::Pending { .. }) => Ok(hit.pos),
                _ => Err(SelectionError::Gone),
            }
        }
        None => screen
            .place_of_pos(hit.pos)
            .map(|_| hit.pos)
            .map_err(|_| SelectionError::Gone),
    }
}

impl Selection {
    /// A press at `hit` on screen `key`, which must be the active one. A char press anchors
    /// only the press bounds; a word or line press also shows them. `Full` and `AlreadyPruned`
    /// track nothing, so a caller that holds a selection keeps it.
    pub fn start(
        set: &mut ScreenSet,
        key: ScreenKey,
        hit: Hit,
        g: Granularity,
        cache: &mut BlockCache,
    ) -> Result<Selection, SelectionError> {
        if set.active_key() != key {
            return Err(SelectionError::Gone);
        }
        let pos = resolve(set.get(key), &hit)?;
        let unit = bounds_at(set, key, pos, g, true, cache);
        let screen = set.get_mut(key);
        let origin = track_pair(screen, unit.first, unit.last)?;
        let shown = if g == Granularity::Char {
            None
        } else {
            match track_pair(screen, unit.first, unit.last) {
                Ok(ends) => Some(ends),
                Err(e) => {
                    for end in origin {
                        screen.untrack(end.anchor);
                    }
                    return Err(e);
                }
            }
        };
        Ok(Selection {
            shown,
            origin: Some(origin),
            screen: key,
            granularity: g,
            live: true,
            unit: None,
            unit_reads: u32::from(g != Granularity::Char),
        })
    }
}

impl Selection {
    /// One drag step to `hit`. Char granularity moves the free end from `origin`'s first cell
    /// to the cell; word and line the hull of the press bounds and the unit under the pointer.
    /// Resolves the anchors first (`sync`); a selection whose origin is gone, or that is dead,
    /// becomes a fresh press at `hit`. A step that resolves to `Gone` changes nothing and the
    /// next pointer event retries; a step equal to the shown range moves no anchor.
    pub fn extend(
        &mut self,
        set: &mut ScreenSet,
        hit: Hit,
        g: Granularity,
        cache: &mut BlockCache,
    ) -> Result<Synced, SelectionError> {
        let key = self.screen;
        let active = set.active_key();
        let pre = self.sync(set, active);
        if pre == Synced::Cleared {
            if active != key {
                return Ok(Synced::Cleared);
            }
            return self.restart(set, hit, g, cache);
        }
        let Some([o0, o1]) = self.origin else {
            return self.restart(set, hit, g, cache);
        };
        let pos = resolve(set.get(key), &hit)?;
        let (first, last) = if g == Granularity::Char {
            (o0.at, pos)
        } else {
            let unit = self.unit_for(set, pos, g, cache);
            (
                o0.at.min(o1.at).min(unit.first),
                o0.at.max(o1.at).max(unit.last),
            )
        };
        let moved = self.write_shown(set.get_mut(key), first, last)?;
        self.granularity = g;
        Ok(match (pre, moved) {
            (Synced::Clamped, _) => Synced::Clamped,
            (_, true) => Synced::Moved,
            (other, false) => other,
        })
    }

    /// A press at `hit` that replaces this selection; a refused press keeps it.
    fn restart(
        &mut self,
        set: &mut ScreenSet,
        hit: Hit,
        g: Granularity,
        cache: &mut BlockCache,
    ) -> Result<Synced, SelectionError> {
        let fresh = Selection::start(set, self.screen, hit, g, cache)?;
        self.release_in(set);
        *self = fresh;
        Ok(Synced::Moved)
    }

    /// The unit under `pos`, from the cache while the epochs match and `pos` is inside it.
    fn unit_for(
        &mut self,
        set: &ScreenSet,
        pos: Pos,
        g: Granularity,
        cache: &mut BlockCache,
    ) -> Bounds {
        let screen = set.get(self.screen);
        let key = (screen.live_epoch(), screen.history_state().clear_epoch);
        if let Some(c) = self.unit {
            if c.granularity == g && c.key == key && c.bounds.first <= pos && pos <= c.bounds.last {
                return c.bounds;
            }
        }
        let bounds = bounds_at(set, self.screen, pos, g, false, cache);
        self.unit = Some(UnitCache {
            granularity: g,
            key,
            bounds,
        });
        self.unit_reads = self.unit_reads.saturating_add(1);
        bounds
    }

    /// Sets the highlighted range, moving only the ends that differ; `true` when one moved.
    /// Both targets are checked before either end moves, so a refusal leaves the range as it was.
    fn write_shown(
        &mut self,
        screen: &mut Screen,
        first: Pos,
        last: Pos,
    ) -> Result<bool, SelectionError> {
        if let Some(ends) = self.shown.as_mut() {
            for (end, want) in ends.iter().zip([first, last]) {
                if end.at != want {
                    screen.place_of_pos(want).map_err(refusal)?;
                }
            }
            let mut moved = false;
            for (end, want) in ends.iter_mut().zip([first, last]) {
                if end.at == want {
                    continue;
                }
                screen.retarget(end.anchor, want).map_err(refusal)?;
                end.at = want;
                moved = true;
            }
            return Ok(moved);
        }
        self.shown = Some(track_pair(screen, first, last)?);
        Ok(true)
    }
}
