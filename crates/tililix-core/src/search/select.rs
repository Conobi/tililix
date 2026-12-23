//! Which match the find card has selected, by line key: where typing and
//! Next/Previous go, and what a new match set does to the selection. Pure:
//! plain values in, plain values out. A key names a match by line id and byte
//! in line, so it survives resizes and older matches being found.

use super::matcher::Key;
use super::matches::{pick, step, MatchSet, Nav, Target, Want};
use super::store::LineId;

/// A post for needle `generation` applies while the card is open and it
/// answers the newest needle, `current` (posts never go back, so `>=`).
pub fn applies(open: bool, current: u64, generation: u64) -> bool {
    open && generation >= current
}

/// The lines the view shows, inclusive, in the numbering of the match set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewLines {
    pub first: LineId,
    pub last: LineId,
}

impl ViewLines {
    fn bottom_right(&self) -> Key {
        Key {
            line: self.last,
            byte: u32::MAX,
        }
    }

    fn top_left(&self) -> Key {
        Key {
            line: self.first,
            byte: 0,
        }
    }

    /// The key's line is one the view shows.
    pub fn holds(&self, key: Key) -> bool {
        (self.first..=self.last).contains(&key.line)
    }
}

/// Where a pick starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickFrom {
    BottomRight,
    TopLeft,
    Key(Key),
}

/// A typing or Next/Previous pick, kept while the scan could still change its
/// answer and retried at each new match set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingPick {
    pub from: PickFrom,
    pub want: Want,
    /// The user-scroll epoch of the user's command; `None` for a quiet pick.
    /// A command scrolls to its match only if the epoch is unchanged.
    pub command: Option<u64>,
}

/// The selection after a post or a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    pub key: Option<Key>,
    pub pending: Option<PendingPick>,
    /// Bring `key` into view (a user command's pick).
    pub scroll: bool,
}

/// The pick a new query makes: stay on the current match while it is in the
/// view and still in `set`, otherwise the newest match at or above the view's
/// bottom-right. A user command.
pub fn typing_pick(
    set: Option<&MatchSet>,
    key: Option<Key>,
    view: Option<&ViewLines>,
    epoch: u64,
) -> PendingPick {
    let stays = match (set, key, view) {
        (Some(set), Some(key), Some(view)) => view.holds(key) && set.index_of(key).is_some(),
        _ => false,
    };
    PendingPick {
        from: match key {
            Some(key) if stays => PickFrom::Key(key),
            _ => PickFrom::BottomRight,
        },
        want: Want::AtOrAbove,
        command: Some(epoch),
    }
}

/// Resolves `pending` against `set`; keeps it while the scan could still
/// change the answer or the view is unknown.
fn resolve(
    set: &MatchSet,
    pending: PendingPick,
    view: Option<&ViewLines>,
    epoch: u64,
) -> Selection {
    let anchor = match pending.from {
        PickFrom::Key(key) => Some(key),
        PickFrom::BottomRight => view.map(ViewLines::bottom_right),
        PickFrom::TopLeft => view.map(ViewLines::top_left),
    };
    let Some(anchor) = anchor else {
        return Selection {
            pending: Some(pending),
            ..Selection::default()
        };
    };
    match pick(set, anchor, pending.want) {
        Target::Index(i) => Selection {
            key: set.get(i),
            pending: None,
            scroll: pending.command == Some(epoch),
        },
        Target::Wait => Selection {
            pending: Some(pending),
            ..Selection::default()
        },
        Target::NoMatch => Selection::default(),
    }
}

/// Next (older) or Previous (newer): a step from the current match, or, with
/// none, `AtOrAbove` from the view's bottom-right (Next) or `AtOrBelow` from
/// its top-left (Previous). Always scrolls: a user command, now.
pub fn navigate(
    set: &MatchSet,
    key: Option<Key>,
    nav: Nav,
    view: Option<&ViewLines>,
    epoch: u64,
) -> Selection {
    match key.and_then(|k| set.index_of(k)) {
        Some(i) => Selection {
            key: set.get(step(set, i, nav)),
            pending: None,
            scroll: true,
        },
        None => {
            let (from, want) = match nav {
                Nav::Next => (PickFrom::BottomRight, Want::AtOrAbove),
                Nav::Previous => (PickFrom::TopLeft, Want::AtOrBelow),
            };
            resolve(
                set,
                PendingPick {
                    from,
                    want,
                    command: Some(epoch),
                },
                view,
                epoch,
            )
        }
    }
}

/// The selection after a new match set: a waiting pick is resolved first;
/// otherwise the key stays while the set holds it, and also while the scan has
/// not reached its line yet (a new needle's set fills newest first) or the
/// copy has not read it (output moved it off the screen first); it is
/// dropped once its line is covered or the set complete without it (pruned,
/// capped, rewritten). Never scrolls.
pub fn after_update(
    set: &MatchSet,
    key: Option<Key>,
    pending: Option<PendingPick>,
    view: Option<&ViewLines>,
    epoch: u64,
) -> Selection {
    if let Some(pending) = pending {
        return resolve(set, pending, view, epoch);
    }
    let kept = key.filter(|k| {
        set.index_of(*k).is_some()
            || (!set.complete() && k.line < set.covered_from())
            || set.is_unread(k.line)
    });
    Selection {
        key: kept,
        ..Selection::default()
    }
}

/// [`after_update`] for a waiting pick that has waited long enough: lines the
/// copy has not read stop holding it back (a flood can keep the copy behind for
/// as long as it runs), so the pick settles on the newest match known.
pub fn after_update_patient(
    set: &MatchSet,
    key: Option<Key>,
    pending: Option<PendingPick>,
    view: Option<&ViewLines>,
    epoch: u64,
    out_of_patience: bool,
) -> Selection {
    if !(out_of_patience && pending.is_some()) {
        return after_update(set, key, pending, view, epoch);
    }
    let mut known = set.clone();
    known.set_unread([]);
    after_update(&known, key, pending, view, epoch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(line: LineId, byte: u32) -> Key {
        Key { line, byte }
    }

    fn set(history: &[Key], tail: &[Key]) -> MatchSet {
        MatchSet::from_keys(history, tail, false)
    }

    fn view(first: LineId, last: LineId) -> ViewLines {
        ViewLines { first, last }
    }

    #[test]
    fn an_answer_for_an_older_needle_is_dropped() {
        assert!(!applies(true, 5, 4), "an older needle's answer");
        assert!(applies(true, 4, 4));
        assert!(!applies(false, 4, 4), "the card closed");
    }

    #[test]
    fn a_complete_set_keeps_a_key_on_lines_the_copy_has_not_read() {
        let mut s = set(&[k(10, 0)], &[k(90, 1)]);
        s.set_unread([20..30, 40..80]);
        let kept = after_update(&s, Some(k(50, 3)), None, None, 0);
        assert_eq!(kept.key, Some(k(50, 3)), "its line is not read yet");
        let gone = after_update(&s, Some(k(85, 3)), None, None, 0);
        assert_eq!(gone.key, None, "a read line without the match");
        let between = after_update(&s, Some(k(35, 3)), None, None, 0);
        assert_eq!(between.key, None, "read between two unread runs");
    }

    #[test]
    fn typing_picks_the_newest_match_above_the_view_bottom() {
        let s = set(&[k(10, 0), k(20, 4)], &[k(90, 1)]);
        let v = view(30, 40);
        let pending = typing_pick(Some(&s), None, Some(&v), 7);
        let got = resolve(&s, pending, Some(&v), 7);
        assert_eq!(got.key, Some(k(20, 4)), "newest at or above line 40");
        assert!(got.scroll, "a command with an unchanged epoch");
        let moved = resolve(&s, pending, Some(&v), 8);
        assert!(!moved.scroll, "the user scrolled since");
    }

    #[test]
    fn typing_stays_on_a_match_still_in_view() {
        let s = set(&[k(10, 0), k(32, 4)], &[]);
        let v = view(30, 40);
        let pending = typing_pick(Some(&s), Some(k(32, 4)), Some(&v), 0);
        assert_eq!(pending.from, PickFrom::Key(k(32, 4)));
        let off = typing_pick(Some(&s), Some(k(10, 0)), Some(&v), 0);
        assert_eq!(off.from, PickFrom::BottomRight, "out of view");
        let gone = typing_pick(Some(&s), Some(k(33, 0)), Some(&v), 0);
        assert_eq!(gone.from, PickFrom::BottomRight, "no longer a match");
    }

    #[test]
    fn typing_waits_for_lines_the_copy_has_not_read_below_the_best_match() {
        // The copy knows the matches up to line 110 but has not read 120..200
        // yet: the newest match at or above line 199 is not 110.
        let mut s = set(&[k(10, 0), k(110, 0)], &[]);
        s.set_unread(std::iter::once(120..200));
        let v = view(176, 199);
        let pending = typing_pick(Some(&s), None, Some(&v), 0);
        let early = resolve(&s, pending, Some(&v), 0);
        assert_eq!(early.key, None, "an early set must not settle the pick");
        assert_eq!(early.pending, Some(pending), "the pick waits");
        // The copy catches up: the newest match is now known.
        let mut full = set(&[k(10, 0), k(110, 0), k(190, 0)], &[]);
        full.set_unread([]);
        let got = resolve(&full, pending, Some(&v), 0);
        assert_eq!(got.key, Some(k(190, 0)));
        // Unread lines older than the match change nothing.
        let mut older = set(&[k(110, 0)], &[]);
        older.set_unread(std::iter::once(20..30));
        assert_eq!(resolve(&older, pending, Some(&v), 0).key, Some(k(110, 0)));
    }

    #[test]
    fn a_pick_out_of_patience_settles_on_the_newest_known_match() {
        let mut s = set(&[k(10, 0), k(110, 0)], &[]);
        s.set_unread(std::iter::once(120..u64::MAX));
        let v = view(176, 199);
        let pending = typing_pick(None, None, Some(&v), 0);
        let waiting = after_update_patient(&s, None, Some(pending), Some(&v), 0, false);
        assert_eq!((waiting.key, waiting.pending), (None, Some(pending)));
        let settled = after_update_patient(&s, None, Some(pending), Some(&v), 0, true);
        assert_eq!((settled.key, settled.pending), (Some(k(110, 0)), None));
    }

    #[test]
    fn a_pick_waits_while_the_scan_could_still_change_it() {
        let mut s = MatchSet::new();
        s.push_older(&[k(95, 0)], 10);
        s.set_coverage(90, false);
        let v = view(10, 20);
        let pending = typing_pick(Some(&s), None, Some(&v), 0);
        let got = resolve(&s, pending, Some(&v), 0);
        assert_eq!((got.key, got.pending.is_some()), (None, true));
        let unknown = resolve(&s, pending, None, 0);
        assert!(unknown.pending.is_some(), "the view is not known yet");
    }

    #[test]
    fn next_steps_older_and_previous_newer_and_both_scroll() {
        let s = set(&[k(1, 0), k(5, 0)], &[k(9, 0)]);
        let next = navigate(&s, Some(k(5, 0)), Nav::Next, None, 0);
        assert_eq!((next.key, next.scroll), (Some(k(1, 0)), true));
        let previous = navigate(&s, Some(k(5, 0)), Nav::Previous, None, 0);
        assert_eq!(previous.key, Some(k(9, 0)));
        let wrap = navigate(&s, Some(k(1, 0)), Nav::Next, None, 0);
        assert_eq!(wrap.key, Some(k(9, 0)), "wraps to the newest");
    }

    #[test]
    fn next_without_a_selection_starts_from_the_view() {
        let s = set(&[k(1, 0), k(25, 0), k(60, 0)], &[]);
        let v = view(30, 40);
        let next = navigate(&s, None, Nav::Next, Some(&v), 0);
        assert_eq!(next.key, Some(k(25, 0)));
        let previous = navigate(&s, None, Nav::Previous, Some(&v), 0);
        assert_eq!(previous.key, Some(k(60, 0)));
    }

    #[test]
    fn an_update_keeps_a_key_the_set_holds_and_drops_a_lost_one() {
        let s = set(&[k(1, 0)], &[k(9, 0)]);
        let kept = after_update(&s, Some(k(9, 0)), None, None, 0);
        assert_eq!((kept.key, kept.scroll), (Some(k(9, 0)), false));
        let lost = after_update(&s, Some(k(4, 0)), None, None, 0);
        assert_eq!(lost.key, None, "complete without it");
    }

    #[test]
    fn an_update_keeps_a_key_the_scan_has_not_reached() {
        let mut s = MatchSet::new();
        s.push_newer(&[k(80, 0)], 10);
        s.set_coverage(70, false);
        assert_eq!(
            after_update(&s, Some(k(5, 0)), None, None, 0).key,
            Some(k(5, 0)),
            "older than anything scanned"
        );
        assert_eq!(
            after_update(&s, Some(k(75, 0)), None, None, 0).key,
            None,
            "scanned and absent"
        );
    }
}
