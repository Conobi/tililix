//! The match set keyed by line: what the find card navigates, highlights
//! and draws marks from. Matches are sorted oldest to newest, history
//! first, tail last; a match is its [`Key`] (line id, byte in line), which
//! does not change when older matches are found, on a resize or a reflow.
//!
//! The counter's number counts from the newest (see [`MatchSet::k_of`]),
//! so finding older matches grows the total but never renumbers a match
//! already shown. Navigation is `pick` and `step`.

use std::ops::Range;

use super::matcher::Key;
use super::store::LineId;

/// A find command: Next is older, Previous newer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Next,
    Previous,
}

/// What a nav or typing step wants, from an anchor in match-key space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    AtOrAbove,
    AtOrBelow,
}

/// A pick's answer: a match, not yet known (a later fill could change it),
/// or nothing to pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Index(usize),
    Wait,
    NoMatch,
}

/// The runs of equal lines of sorted `keys` inside `lines`: each line with
/// its matches.
fn runs(keys: &[Key], lines: Range<LineId>) -> impl Iterator<Item = (LineId, &[Key])> {
    let lo = keys.partition_point(|k| k.line < lines.start);
    let hi = keys.partition_point(|k| k.line < lines.end).max(lo);
    let mut at = lo;
    std::iter::from_fn(move || {
        if at >= hi {
            return None;
        }
        let line = keys[at].line;
        let end = at + keys[at..hi].partition_point(|k| k.line == line);
        let run = (line, &keys[at..end]);
        at = end;
        Some(run)
    })
}

/// Matches of one needle: older history (capped) and the tail (all).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchSet {
    history: Vec<Key>,
    tail: Vec<Key>,
    capped: bool,
    complete: bool,
    /// Every match on or after this line is known, except on `unread`.
    covered_from: LineId,
    /// Lines the copy has not read yet, oldest first: output moved them off
    /// the screen before the copy took them in (a catch-up reads the newest
    /// first, so they may also sit in its backward-fill gap). Their matches
    /// are unknown, whatever `complete` says.
    unread: Vec<Range<LineId>>,
}

impl Default for MatchSet {
    fn default() -> Self {
        Self::new()
    }
}

impl MatchSet {
    /// No matches yet, nothing covered, not complete.
    pub fn new() -> Self {
        MatchSet {
            history: Vec::new(),
            tail: Vec::new(),
            capped: false,
            complete: false,
            covered_from: LineId::MAX,
            unread: Vec::new(),
        }
    }

    /// A complete set from sorted keys (tests and models); everything is
    /// covered.
    pub fn from_keys(history: &[Key], tail: &[Key], capped: bool) -> Self {
        MatchSet {
            history: history.to_vec(),
            tail: tail.to_vec(),
            capped,
            complete: true,
            covered_from: 0,
            unread: Vec::new(),
        }
    }

    /// Overrides how far the set is known (tests and the planner).
    pub fn set_coverage(&mut self, covered_from: LineId, complete: bool) {
        self.covered_from = covered_from;
        self.complete = complete;
    }

    /// History and tail matches together.
    pub fn len(&self) -> usize {
        self.history.len() + self.tail.len()
    }

    /// No match on either side.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Matches in history (at most the cap).
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// Matches in the tail (never capped).
    pub fn tail_len(&self) -> usize {
        self.tail.len()
    }

    /// Older history matches exist that the cap left out.
    pub fn capped(&self) -> bool {
        self.capped
    }

    /// The whole copy was matched, or the cap was reached.
    pub fn complete(&self) -> bool {
        self.complete
    }

    /// The oldest line from which every match is known (but `unread`).
    pub fn covered_from(&self) -> LineId {
        self.covered_from
    }

    /// The copy has not read `line` yet: its matches are unknown.
    pub fn is_unread(&self, line: LineId) -> bool {
        self.unread.iter().any(|r| r.contains(&line))
    }

    /// The copy has not read some line in `after+1..=through`: a match picked
    /// at `after` may not be the newest one up to `through`.
    pub fn has_unread_between(&self, after: LineId, through: LineId) -> bool {
        let from = after.saturating_add(1);
        self.unread
            .iter()
            .any(|r| r.start <= through && from < r.end)
    }

    /// Records the lines the copy has not read yet; empty ranges are dropped.
    pub fn set_unread(&mut self, ranges: impl IntoIterator<Item = Range<LineId>>) {
        self.unread = ranges.into_iter().filter(|r| !r.is_empty()).collect();
    }

    /// Match `i`, oldest first (history, then tail).
    pub fn get(&self, i: usize) -> Option<Key> {
        match i.checked_sub(self.history.len()) {
            None => Some(self.history[i]),
            Some(j) => self.tail.get(j).copied(),
        }
    }

    /// The counter's number of match `i`: counted from the newest, 0 =
    /// newest. Older matches found later do not change it.
    pub fn k_of(&self, i: usize) -> usize {
        self.len().saturating_sub(i + 1)
    }

    /// The position of the match with this key.
    pub fn index_of(&self, key: Key) -> Option<usize> {
        let h = self.history.partition_point(|m| *m < key);
        if self.history.get(h) == Some(&key) {
            return Some(h);
        }
        let t = self.tail.partition_point(|m| *m < key);
        (self.tail.get(t) == Some(&key)).then_some(self.history.len() + t)
    }

    /// Adds history matches older than every kept one (sorted), keeping
    /// the newest while there is room under `cap`; false once capped.
    pub fn push_older(&mut self, keys: &[Key], cap: usize) -> bool {
        let room = cap.saturating_sub(self.history.len());
        let keep_from = keys.len().saturating_sub(room);
        self.history.splice(0..0, keys[keep_from..].iter().copied());
        self.capped |= keep_from > 0;
        !self.capped
    }

    /// Records that the scan found older matches than the cap keeps (the scan
    /// budget trims before the set sees them).
    pub fn mark_capped(&mut self) {
        self.capped = true;
    }

    /// Adds history matches newer than every kept one (sorted), then drops
    /// the oldest past `cap`.
    pub fn push_newer(&mut self, keys: &[Key], cap: usize) {
        self.history.extend_from_slice(keys);
        if self.history.len() > cap {
            let over = self.history.len() - cap;
            self.history.drain(..over);
            self.capped = true;
        }
    }

    /// Merges history matches (sorted) of re-read lines into the middle of
    /// the set; a key already there is kept once. Past `cap` the oldest go.
    pub fn insert_sorted(&mut self, keys: &[Key], cap: usize) {
        let mut merged: Vec<Key> = Vec::with_capacity(self.history.len() + keys.len());
        let (mut i, mut j) = (0, 0);
        while i < self.history.len() || j < keys.len() {
            let take_old =
                j == keys.len() || (i < self.history.len() && self.history[i] <= keys[j]);
            let next = if take_old { self.history[i] } else { keys[j] };
            if merged.last() != Some(&next) {
                merged.push(next);
            }
            if take_old {
                i += 1;
                if j < keys.len() && keys[j] == next {
                    j += 1;
                }
            } else {
                j += 1;
            }
        }
        let over = merged.len().saturating_sub(cap);
        self.capped |= over > 0;
        self.history = merged.split_off(over);
    }

    /// Replaces the tail matches (sorted).
    pub fn replace_tail(&mut self, keys: &[Key]) {
        self.tail = keys.to_vec();
    }

    /// The lines of `view` that hold matches, with their match bytes in
    /// order; two binary searches, no scan of the set.
    pub fn lines_in_view(&self, view: Range<LineId>) -> impl Iterator<Item = (LineId, &[Key])> {
        runs(&self.history, view.clone()).chain(runs(&self.tail, view))
    }

    /// Drops matches on lines before `first_line` (pruned). Dropping a kept
    /// match also clears the cap: every match the cap left out was older,
    /// so it is pruned too.
    pub fn drop_below(&mut self, first_line: LineId) {
        let n = self.history.partition_point(|k| k.line < first_line);
        self.history.drain(..n);
        if n > 0 {
            self.capped = false;
        }
        let n = self.tail.partition_point(|k| k.line < first_line);
        self.tail.drain(..n);
        self.covered_from = self.covered_from.max(first_line);
    }

    /// Drops matches on the lines `range` (an edit rewrote them; the caller
    /// then merges a scan of the new text with [`MatchSet::insert_sorted`]).
    pub fn remove_lines(&mut self, range: Range<LineId>) {
        for col in [&mut self.history, &mut self.tail] {
            let lo = col.partition_point(|k| k.line < range.start);
            let hi = col.partition_point(|k| k.line < range.end).max(lo);
            col.drain(lo..hi);
        }
    }

    /// Drops history matches on `end_line` or later (the copy's end moved
    /// back). The tail is left alone: it is replaced every turn.
    pub fn cut_from(&mut self, end_line: LineId) {
        let at = self.history.partition_point(|k| k.line < end_line);
        self.history.truncate(at);
    }

    /// The lines holding matches, sorted and distinct: input for the
    /// scrollbar marks pass.
    pub fn marks_input(&self) -> Vec<LineId> {
        let mut lines: Vec<LineId> = self
            .history
            .iter()
            .chain(&self.tail)
            .map(|k| k.line)
            .collect();
        lines.dedup();
        lines
    }
}

/// The match a step wants from `anchor`: `AtOrAbove` the newest whose key
/// is at or before it (none: the oldest), `AtOrBelow` the oldest at or
/// after it (none: the newest). `Wait` while the scan could still change
/// the answer; `NoMatch` once complete with nothing.
pub fn pick(set: &MatchSet, anchor: Key, want: Want) -> Target {
    let len = set.len();
    let first_after = |inclusive: bool| -> usize {
        let before = |m: &Key| if inclusive { *m <= anchor } else { *m < anchor };
        let h = set.history.partition_point(before);
        if h < set.history.len() {
            return h;
        }
        h + set.tail.partition_point(before)
    };
    match want {
        Want::AtOrAbove => match first_after(true).checked_sub(1) {
            // A line between the match and the anchor that the copy has not read
            // may hold a newer match: the answer is not final yet.
            Some(i)
                if set
                    .get(i)
                    .is_some_and(|m| set.has_unread_between(m.line, anchor.line)) =>
            {
                Target::Wait
            }
            Some(i) => Target::Index(i),
            None if !set.complete => Target::Wait,
            None if len == 0 => Target::NoMatch,
            None => Target::Index(0),
        },
        Want::AtOrBelow => {
            if !set.complete && set.covered_from > anchor.line {
                return Target::Wait;
            }
            match first_after(false) {
                i if i < len => Target::Index(i),
                _ if len == 0 && set.complete => Target::NoMatch,
                _ if len == 0 => Target::Wait,
                _ => Target::Index(len - 1),
            }
        }
    }
}

/// Next (older) or Previous (newer) from position `from`, wrapping; an
/// out-of-range position counts as the newest. 0 on an empty set.
pub fn step(set: &MatchSet, from: usize, nav: Nav) -> usize {
    let len = set.len();
    if len == 0 {
        return 0;
    }
    let from = from.min(len - 1);
    match nav {
        Nav::Next => (from + len - 1) % len,
        Nav::Previous => (from + 1) % len,
    }
}

#[cfg(test)]
mod tests;
