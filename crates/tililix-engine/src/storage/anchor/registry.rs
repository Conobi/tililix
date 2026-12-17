//! The registry: slots with generations, the by-row and frozen indexes, and the event set.

use std::collections::{BTreeMap, BTreeSet};

use super::{Anchor, AnchorError, AnchorPolicy, DropReason};
use crate::storage::ids::{Pos, RowUid};

/// Buckets of the by-row filter: a power of two, so the bucket is the low bits of the (sequential) row uid.
const ROW_BUCKETS: usize = 4096;

fn bucket(uid: u64) -> usize {
    usize::try_from(uid & 4095).unwrap_or(0)
}

/// Anchors one screen tracks at most, placements and host ones together.
pub const MAX_ANCHORS: usize = 65_536;
/// The part of [`MAX_ANCHORS`] only the host (selection ends, the view) may use.
pub const HOST_ANCHORS: usize = 16;

/// Who an anchor is for: Kitty placements cannot take the host's reserved slots.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnchorQuota {
    /// A Kitty placement or any other consumer.
    Placements,
    /// The selection and the view.
    Host,
}

/// Where an anchor's text is. A pending row is a live row object that left the grid and waits
/// to freeze; both keep the row's uid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Place {
    /// On a row of the grid: its identity and the column.
    Live { uid: RowUid, col: u32 },
    /// On a row of the pending ring.
    Pending { uid: RowUid, col: u32 },
    /// In a stored line (or the open prefix).
    Frozen(Pos),
}

impl Place {
    /// The column in the row, or the offset in the line.
    pub(crate) fn col(self) -> u32 {
        match self {
            Place::Live { col, .. } | Place::Pending { col, .. } => col,
            Place::Frozen(p) => p.off,
        }
    }
}

/// One tracked anchor. `place` is `None` once dropped.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub(crate) place: Option<Place>,
    pub(crate) dropped: Option<DropReason>,
    pub(crate) policy: AnchorPolicy,
    pub(crate) quota: AnchorQuota,
    pub(crate) clamped: bool,
}

/// What happens to the anchors of one row object.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RowMove {
    /// The row went to the pending ring.
    ToPending,
    /// The row was discarded: drop with `reason`, or (clamp policy) move to `clamp`.
    Leave {
        reason: DropReason,
        clamp: Option<RowUid>,
    },
}

struct Slot {
    generation: u32,
    entry: Option<Entry>,
}

/// Slots, indexes and the event set of one screen.
#[derive(Default)]
pub(crate) struct Registry {
    slots: Vec<Slot>,
    free: Vec<u32>,
    placements: usize,
    host: usize,
    retired: usize,
    rows: BTreeMap<u64, Vec<u32>>,
    /// Keys of `rows` per bucket of the low bits of the row uid (empty until the first anchor on a row):
    /// a zero bucket proves a row has no anchor without walking the map.
    row_buckets: Vec<u32>,
    frozen: BTreeSet<(Pos, u32)>,
    events: BTreeSet<u32>,
}

impl Registry {
    /// Anchors registered, dropped ones included.
    pub(crate) fn len(&self) -> usize {
        self.placements.saturating_add(self.host)
    }

    /// Slots that will never be reused.
    #[cfg(test)]
    pub(crate) fn retired(&self) -> usize {
        self.retired
    }

    /// Whether any anchor sits on a live or pending row: the scroll loop's one-compare guard.
    #[inline]
    pub(crate) fn has_rows(&self) -> bool {
        !self.rows.is_empty()
    }

    /// Whether a row may carry an anchor: `false` is exact, `true` may be a bucket collision. One load.
    #[inline]
    pub(crate) fn row_may_have_anchor(&self, uid: RowUid) -> bool {
        self.row_buckets
            .get(bucket(uid.get()))
            .is_some_and(|&n| n != 0)
    }

    /// Adds `slot` to the row key `key`, counting the key when it is new.
    fn push_row(&mut self, key: u64, slot: u32) {
        let entry = self.rows.entry(key);
        if matches!(entry, std::collections::btree_map::Entry::Vacant(_)) {
            if self.row_buckets.is_empty() {
                self.row_buckets = vec![0; ROW_BUCKETS];
            }
            if let Some(n) = self.row_buckets.get_mut(bucket(key)) {
                *n = n.saturating_add(1);
            }
        }
        entry.or_default().push(slot);
    }

    /// Removes the row key `key`, uncounting it.
    fn take_row(&mut self, key: u64) -> Option<Vec<u32>> {
        let slots = self.rows.remove(&key)?;
        if let Some(n) = self.row_buckets.get_mut(bucket(key)) {
            *n = n.saturating_sub(1);
        }
        Some(slots)
    }

    /// The entry a handle names, if the handle is current.
    pub(crate) fn entry(&self, a: Anchor) -> Option<&Entry> {
        let slot = self.slots.get(usize::try_from(a.slot()).ok()?)?;
        if slot.generation != a.generation() {
            return None;
        }
        slot.entry.as_ref()
    }

    /// The current handle of a slot.
    pub(crate) fn handle(&self, slot: u32) -> Option<Anchor> {
        let s = self.slots.get(usize::try_from(slot).ok()?)?;
        s.entry.is_some().then(|| Anchor::new(slot, s.generation))
    }

    /// The column of an anchor's place; `None` once dropped or for an unused slot.
    pub(crate) fn col_of(&self, slot: u32) -> Option<u32> {
        let s = self.slots.get(usize::try_from(slot).ok()?)?;
        s.entry?.place.map(Place::col)
    }

    fn entry_mut(&mut self, slot: u32) -> Option<&mut Entry> {
        self.slots
            .get_mut(usize::try_from(slot).ok()?)?
            .entry
            .as_mut()
    }

    /// Registers an anchor at `place`.
    pub(crate) fn track(
        &mut self,
        place: Place,
        policy: AnchorPolicy,
        quota: AnchorQuota,
    ) -> Result<Anchor, AnchorError> {
        let full = match quota {
            AnchorQuota::Host => self.host >= HOST_ANCHORS,
            AnchorQuota::Placements => self.placements >= MAX_ANCHORS.saturating_sub(HOST_ANCHORS),
        };
        if full {
            return Err(AnchorError::Full);
        }
        let idx = match self.free.pop() {
            Some(i) => i,
            None => {
                self.slots.try_reserve(1).map_err(|_| AnchorError::Full)?;
                let i = u32::try_from(self.slots.len()).map_err(|_| AnchorError::Full)?;
                self.slots.push(Slot {
                    generation: 1,
                    entry: None,
                });
                i
            }
        };
        let slot = usize::try_from(idx)
            .ok()
            .and_then(|i| self.slots.get_mut(i))
            .ok_or(AnchorError::Full)?;
        let generation = slot.generation;
        slot.entry = Some(Entry {
            place: Some(place),
            dropped: None,
            policy,
            quota,
            clamped: false,
        });
        match quota {
            AnchorQuota::Host => self.host = self.host.saturating_add(1),
            AnchorQuota::Placements => self.placements = self.placements.saturating_add(1),
        }
        self.index(idx, place);
        Ok(Anchor::new(idx, generation))
    }

    /// Forgets an anchor; its slot is reused unless its generation is used up.
    pub(crate) fn untrack(&mut self, a: Anchor) -> bool {
        let Some(e) = self.entry(a).copied() else {
            return false;
        };
        if let Some(p) = e.place {
            self.unindex(a.slot(), p);
        }
        self.events.remove(&a.slot());
        match e.quota {
            AnchorQuota::Host => self.host = self.host.saturating_sub(1),
            AnchorQuota::Placements => self.placements = self.placements.saturating_sub(1),
        }
        let Some(slot) = usize::try_from(a.slot())
            .ok()
            .and_then(|i| self.slots.get_mut(i))
        else {
            return false;
        };
        slot.entry = None;
        slot.generation = slot.generation.saturating_add(1);
        if slot.generation == u32::MAX {
            self.retired = self.retired.saturating_add(1);
        } else {
            self.free.push(a.slot());
        }
        true
    }

    fn index(&mut self, slot: u32, place: Place) {
        match place {
            Place::Frozen(p) => {
                self.frozen.insert((p, slot));
            }
            Place::Live { uid, .. } | Place::Pending { uid, .. } => {
                self.push_row(uid.get(), slot);
            }
        }
    }

    fn unindex(&mut self, slot: u32, place: Place) {
        match place {
            Place::Frozen(p) => {
                self.frozen.remove(&(p, slot));
            }
            Place::Live { uid, .. } | Place::Pending { uid, .. } => {
                if let Some(v) = self.rows.get_mut(&uid.get()) {
                    v.retain(|s| *s != slot);
                    if v.is_empty() {
                        self.take_row(uid.get());
                    }
                }
            }
        }
    }

    /// Moves a registered anchor to `place`, keeping its state otherwise.
    pub(crate) fn set_place(&mut self, slot: u32, place: Place) {
        let Some(old) = self.entry_mut(slot).map(|e| e.place.replace(place)) else {
            return;
        };
        if let Some(old) = old {
            self.unindex(slot, old);
        }
        self.index(slot, place);
    }

    /// Moves an anchor to `place` and reports it as clamped.
    pub(crate) fn clamp_to(&mut self, slot: u32, place: Place) {
        self.set_place(slot, place);
        if let Some(e) = self.entry_mut(slot) {
            e.clamped = true;
        }
        self.events.insert(slot);
    }

    /// Puts a registered anchor, dropped or not, on `place`: clears the drop and the clamped mark
    /// and forgets its pending event (the host moved it itself).
    pub(crate) fn revive(&mut self, slot: u32, place: Place) {
        let Some(e) = self.entry_mut(slot) else {
            return;
        };
        let old = e.place.replace(place);
        e.dropped = None;
        e.clamped = false;
        if let Some(old) = old {
            self.unindex(slot, old);
        }
        self.index(slot, place);
        self.events.remove(&slot);
    }

    /// Drops an anchor: no place, one event, the slot stays. The first reason stays.
    pub(crate) fn drop_slot(&mut self, slot: u32, reason: DropReason) {
        let Some(e) = self.entry_mut(slot) else {
            return;
        };
        let old = e.place.take();
        let fresh = e.dropped.is_none();
        if fresh {
            e.dropped = Some(reason);
        }
        if let Some(old) = old {
            self.unindex(slot, old);
        }
        if fresh {
            self.events.insert(slot);
        }
    }

    /// Applies `mv` to every anchor on the row `uid`; returns how many were touched.
    pub(crate) fn move_row(&mut self, uid: RowUid, mv: RowMove) -> usize {
        if !self.row_may_have_anchor(uid) {
            return 0;
        }
        let Some(slots) = self.take_row(uid.get()) else {
            return 0;
        };
        let touched = slots.len();
        match mv {
            RowMove::ToPending => {
                for s in &slots {
                    if let Some(e) = self.entry_mut(*s) {
                        let col = e.place.map_or(0, Place::col);
                        e.place = Some(Place::Pending { uid, col });
                    }
                }
                for s in slots {
                    self.push_row(uid.get(), s);
                }
            }
            RowMove::Leave { reason, clamp } => {
                for s in slots {
                    let Some(e) = self.entry_mut(s) else { continue };
                    let col = e.place.map_or(0, Place::col);
                    match (e.policy, clamp) {
                        (AnchorPolicy::ClampOnChange, Some(to)) => {
                            e.place = Some(Place::Live { uid: to, col });
                            e.clamped = true;
                            self.push_row(to.get(), s);
                            self.events.insert(s);
                        }
                        _ => {
                            e.place = None;
                            if e.dropped.is_none() {
                                e.dropped = Some(reason);
                                self.events.insert(s);
                            }
                        }
                    }
                }
            }
        }
        touched
    }

    /// The slots on the row `uid`.
    pub(crate) fn on_row(&self, uid: RowUid) -> &[u32] {
        if !self.row_may_have_anchor(uid) {
            return &[];
        }
        self.rows.get(&uid.get()).map_or(&[], Vec::as_slice)
    }

    /// Frozen anchors strictly below `first`.
    pub(crate) fn frozen_below(&self, first: Pos) -> Vec<u32> {
        self.frozen.range(..(first, 0)).map(|(_, s)| *s).collect()
    }

    /// Frozen anchors with `from <= pos < to` (no upper bound when `to` is `None`), in order.
    pub(crate) fn frozen_between(&self, from: Pos, to: Option<Pos>) -> Vec<(Pos, u32)> {
        match to {
            Some(to) => self.frozen.range((from, 0)..(to, 0)).copied().collect(),
            None => self.frozen.range((from, 0)..).copied().collect(),
        }
    }

    /// Slots whose place satisfies `f`.
    pub(crate) fn slots_where(&self, f: impl Fn(Place) -> bool) -> Vec<u32> {
        let mut out = Vec::new();
        for (i, s) in self.slots.iter().enumerate() {
            if s.entry.and_then(|e| e.place).is_some_and(&f) {
                if let Ok(i) = u32::try_from(i) {
                    out.push(i);
                }
            }
        }
        out
    }

    /// Takes the slots with a pending event, in slot order.
    pub(crate) fn take_events(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.events).into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::ids::{LineId, RowUid};

    fn pos(n: u64) -> Pos {
        Pos {
            line: LineId::ORIGIN.saturating_add(n),
            off: 0,
        }
    }

    fn frozen(n: u64) -> Place {
        Place::Frozen(pos(n))
    }

    fn track(r: &mut Registry) -> Anchor {
        r.track(
            frozen(1),
            AnchorPolicy::DropOnChange,
            AnchorQuota::Placements,
        )
        .unwrap()
    }

    #[test]
    fn a_handle_resolves_until_untracked_and_never_again() {
        let mut r = Registry::default();
        let a = track(&mut r);
        assert!(r.entry(a).is_some());
        assert!(r.untrack(a));
        assert!(r.entry(a).is_none());
        let b = track(&mut r);
        assert_eq!(a.slot(), b.slot(), "the slot is reused");
        assert_ne!(a.generation(), b.generation());
        assert!(
            r.entry(a).is_none(),
            "the old handle never reaches the new entry"
        );
        assert!(!r.untrack(a), "a second untrack is a no-op");
    }

    /// Catches: a slot recycled at generation `u32::MAX`, which would let a handle that
    /// survived four billion reuses resolve to a stranger.
    #[test]
    fn a_slot_is_retired_when_its_generation_reaches_the_maximum() {
        let mut r = Registry::default();
        let a = track(&mut r);
        r.untrack(a);
        r.slots[0].generation = u32::MAX - 2;
        let b = track(&mut r);
        assert_eq!((b.slot(), b.generation()), (0, u32::MAX - 2));
        r.untrack(b);
        let c = track(&mut r);
        assert_eq!(
            (c.slot(), c.generation()),
            (0, u32::MAX - 1),
            "the last usable generation"
        );
        r.untrack(c);
        let d = track(&mut r);
        assert_ne!(d.slot(), 0, "slot 0 is retired for good");
        assert_eq!((r.retired(), r.len()), (1, 1));
    }

    #[test]
    fn the_host_keeps_sixteen_slots_placements_cannot_take() {
        let mut r = Registry::default();
        for _ in 0..(MAX_ANCHORS - HOST_ANCHORS) {
            track(&mut r);
        }
        assert_eq!(
            r.track(
                frozen(1),
                AnchorPolicy::DropOnChange,
                AnchorQuota::Placements
            ),
            Err(AnchorError::Full)
        );
        for _ in 0..HOST_ANCHORS {
            r.track(frozen(1), AnchorPolicy::DropOnChange, AnchorQuota::Host)
                .unwrap();
        }
        assert_eq!(
            r.track(frozen(1), AnchorPolicy::DropOnChange, AnchorQuota::Host),
            Err(AnchorError::Full)
        );
        assert_eq!(r.len(), MAX_ANCHORS);
    }

    #[test]
    fn a_dropped_anchor_keeps_its_slot_and_queues_one_event() {
        let mut r = Registry::default();
        let a = track(&mut r);
        r.drop_slot(a.slot(), DropReason::Pruned);
        r.drop_slot(a.slot(), DropReason::Cleared);
        let e = r.entry(a).expect("still registered");
        assert_eq!(
            (e.place, e.dropped),
            (None, Some(DropReason::Pruned)),
            "the first reason stays"
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r.take_events(), vec![a.slot()]);
        assert!(r.take_events().is_empty());
    }

    #[test]
    fn a_row_move_only_touches_the_anchors_on_that_row() {
        let mut r = Registry::default();
        let uid = RowUid::from_raw;
        let a = r
            .track(
                Place::Live {
                    uid: uid(1),
                    col: 3,
                },
                AnchorPolicy::DropOnChange,
                AnchorQuota::Placements,
            )
            .unwrap();
        let b = r
            .track(
                Place::Live {
                    uid: uid(2),
                    col: 0,
                },
                AnchorPolicy::ClampOnChange,
                AnchorQuota::Placements,
            )
            .unwrap();
        assert_eq!(r.move_row(uid(1), RowMove::ToPending), 1);
        assert_eq!(
            r.entry(a).unwrap().place,
            Some(Place::Pending {
                uid: uid(1),
                col: 3
            })
        );
        assert_eq!(
            r.entry(b).unwrap().place,
            Some(Place::Live {
                uid: uid(2),
                col: 0
            })
        );
        let n = r.move_row(
            uid(2),
            RowMove::Leave {
                reason: DropReason::Discarded,
                clamp: Some(uid(9)),
            },
        );
        assert_eq!(n, 1);
        assert_eq!(
            r.entry(b).unwrap().place,
            Some(Place::Live {
                uid: uid(9),
                col: 0
            })
        );
        assert!(r.entry(b).unwrap().clamped);
        r.move_row(
            uid(1),
            RowMove::Leave {
                reason: DropReason::Pruned,
                clamp: None,
            },
        );
        assert_eq!(r.entry(a).unwrap().dropped, Some(DropReason::Pruned));
    }

    #[test]
    fn revive_puts_a_dropped_anchor_back_and_forgets_its_event() {
        let mut r = Registry::default();
        let a = track(&mut r);
        r.drop_slot(a.slot(), DropReason::Pruned);
        r.revive(a.slot(), frozen(7));
        let e = r.entry(a).unwrap();
        assert_eq!(
            (e.place, e.dropped, e.clamped),
            (Some(frozen(7)), None, false)
        );
        assert!(r.take_events().is_empty());
        assert_eq!(r.frozen_between(pos(7), None), vec![(pos(7), a.slot())]);
        assert_eq!(r.col_of(a.slot()), Some(0));
    }
}
