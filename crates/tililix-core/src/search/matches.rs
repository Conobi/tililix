//! The match set and the navigation rules. Matches are sorted oldest →
//! newest, history first, screen last, keyed by `(row, byte in row)` of
//! their start; keys stay valid while the copy's epoch is the same.

use std::collections::VecDeque;
use std::ops::Range;

use super::index::{AbsRow, Index};
use super::{mark_picks, MAX_MARKS};

/// A match: start and end (inclusive last byte), as (row, byte in row).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Match {
    pub start: (AbsRow, u32),
    pub end: (AbsRow, u32),
}

/// Matches sorted oldest → newest, history first, screen last. History
/// keeps at most the cap newest; screen matches always all count.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MatchSet {
    history: VecDeque<Match>,
    screen: Vec<Match>,
    screen_rows: Range<AbsRow>,
    capped: bool,
    complete: bool,
    /// Every match starting at or after this row is known.
    covered_from: AbsRow,
    epoch: u32,
}

impl MatchSet {
    /// No matches yet for the copy of `epoch`; nothing covered.
    pub fn new(epoch: u32) -> Self {
        Self {
            covered_from: AbsRow::MAX,
            epoch,
            ..Self::default()
        }
    }

    /// A complete set from sorted lists (tests and models).
    pub fn from_matches(
        epoch: u32,
        history: Vec<Match>,
        screen: Vec<Match>,
        screen_rows: Range<AbsRow>,
        capped: bool,
    ) -> Self {
        let covered_from = history
            .first()
            .map_or(screen_rows.start, |m| m.start.0.min(screen_rows.start));
        Self {
            history: history.into(),
            screen,
            screen_rows,
            capped,
            complete: true,
            covered_from,
            epoch,
        }
    }

    /// History and screen matches together.
    pub fn len(&self) -> usize {
        self.history.len() + self.screen.len()
    }

    /// No match on either side.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Matches starting in history rows (at most the cap).
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// Older history matches may exist beyond the kept ones.
    pub fn capped(&self) -> bool {
        self.capped
    }

    /// Every row of the copy has been matched for this needle and the copy
    /// reaches the terminal's oldest row, or the set is capped.
    pub fn complete(&self) -> bool {
        self.complete
    }

    /// The epoch of the copy whose row numbers the matches use.
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    /// The oldest row from which every match is known (fill progress).
    pub fn covered_from(&self) -> AbsRow {
        self.covered_from
    }

    /// The screen rows the screen matches were found in.
    pub fn screen_rows(&self) -> Range<AbsRow> {
        self.screen_rows.clone()
    }

    /// Match `i`, oldest first (history, then screen).
    pub fn get(&self, i: usize) -> Option<&Match> {
        match i.checked_sub(self.history.len()) {
            None => self.history.get(i),
            Some(j) => self.screen.get(j),
        }
    }

    /// k counted from the newest: 0 = newest.
    pub fn k_of(&self, i: usize) -> usize {
        self.len().saturating_sub(i + 1)
    }

    /// The position of the match starting at `start`.
    pub fn index_of(&self, start: (AbsRow, u32)) -> Option<usize> {
        if let Ok(i) = self.history.binary_search_by(|m| m.start.cmp(&start)) {
            return Some(i);
        }
        self.screen
            .binary_search_by(|m| m.start.cmp(&start))
            .ok()
            .map(|j| self.history.len() + j)
    }

    /// Matches touching rows `rows`, oldest first. Starts and ends are both
    /// sorted (every match has the needle's length), so two binary searches.
    pub fn in_rows(&self, rows: Range<AbsRow>) -> impl Iterator<Item = &Match> {
        let h_lo = self.history.partition_point(|m| m.end.0 < rows.start);
        let h_hi = self
            .history
            .partition_point(|m| m.start.0 < rows.end)
            .max(h_lo);
        let s_lo = self.screen.partition_point(|m| m.end.0 < rows.start);
        let s_hi = self
            .screen
            .partition_point(|m| m.start.0 < rows.end)
            .max(s_lo);
        self.history
            .range(h_lo..h_hi)
            .chain(self.screen[s_lo..s_hi].iter())
    }

    /// Every match, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &Match> {
        self.history.iter().chain(self.screen.iter())
    }

    /// Marks the set complete when it is capped, or when it covers the
    /// copy's oldest row and the copy reaches the terminal's oldest row.
    pub fn settle(&mut self, index: &Index, copy_reaches_top: bool) {
        self.complete =
            self.capped || (copy_reaches_top && self.covered_from <= index.history_rows().start);
    }

    /// Replaces the screen matches with those found in screen rows `rows`;
    /// coverage then reaches at least the screen's first row.
    pub(crate) fn replace_screen(&mut self, screen: Vec<Match>, rows: Range<AbsRow>) {
        self.covered_from = self.covered_from.min(rows.start);
        self.screen = screen;
        self.screen_rows = rows;
    }

    /// Adds history matches newer than every kept one (sorted), then drops
    /// the oldest past `cap`.
    pub(crate) fn push_newer_history(&mut self, found: Vec<Match>, cap: usize) {
        self.history.extend(found);
        if self.history.len() > cap {
            let over = self.history.len() - cap;
            self.history.drain(..over);
            self.capped = true;
        }
    }

    /// Adds history matches older than every kept one (sorted) while there
    /// is room under `cap`, keeping the newest of them; false once capped.
    pub(crate) fn push_older_history(&mut self, found: Vec<Match>, cap: usize) -> bool {
        let room = cap.saturating_sub(self.history.len());
        let keep_from = found.len().saturating_sub(room);
        for m in found[keep_from..].iter().rev() {
            self.history.push_front(*m);
        }
        if keep_from > 0 {
            self.capped = true;
        }
        !self.capped
    }

    /// Keeps only the screen matches starting in `rows`, the screen rows the
    /// copy still holds: rows that became history left the screen.
    pub(crate) fn keep_screen_in(&mut self, rows: Range<AbsRow>) {
        self.screen.retain(|m| rows.contains(&m.start.0));
        self.screen_rows = rows;
    }

    /// History coverage now reaches row `row`.
    pub(crate) fn cover_from(&mut self, row: AbsRow) {
        self.covered_from = self.covered_from.min(row);
    }

    /// Drops matches starting before `row` (pruned rows). A trim that drops
    /// a kept match also clears the cap: every match the cap left out started
    /// before the oldest kept one, so it is pruned too.
    pub(crate) fn trim_before(&mut self, row: AbsRow) {
        let n = self.history.partition_point(|m| m.start.0 < row);
        self.history.drain(..n);
        if n > 0 {
            self.capped = false;
        }
        self.covered_from = self.covered_from.max(row);
    }

    /// Drops history matches ending at or after `row`: they ran into rows
    /// that are read again.
    pub(crate) fn drop_history_ending_from(&mut self, row: AbsRow) {
        while self.history.back().is_some_and(|m| m.end.0 >= row) {
            self.history.pop_back();
        }
    }
}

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

/// Why the copy began a new epoch, weakest first (a post reports the
/// strongest since the last one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Restart {
    /// The first copy of this screen.
    Open,
    /// The grid changed size: every row was rewritten.
    Grid,
    /// Output outran the worker.
    Behind,
    /// The tracked row was pruned, cleared (ED3) or reset (RIS).
    Lost,
}

/// What the main thread does with its selection when a new set arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    /// Still in the set, at this position.
    Keep(usize),
    /// `pick(AtOrAbove)` from the view's bottom-right, quietly.
    NearView,
    /// `pick(want)` from this anchor, quietly.
    Pick { anchor: (AbsRow, u32), want: Want },
    /// The newest match.
    Newest,
    /// No selection ("0/N").
    Clear,
    /// There was no selection.
    Nothing,
}

/// The match a step wants from `anchor`: `AtOrAbove` the newest whose start
/// is ≤ anchor (none: the oldest), `AtOrBelow` the oldest whose start is
/// ≥ anchor (none: the newest). `Wait` while the scan could still change
/// the answer; `NoMatch` once complete with nothing.
pub fn pick(set: &MatchSet, anchor: (AbsRow, u32), want: Want) -> Target {
    let len = set.len();
    let first_after = |key: (AbsRow, u32), inclusive: bool| -> usize {
        let h = set.history.partition_point(|m| {
            if inclusive {
                m.start <= key
            } else {
                m.start < key
            }
        });
        if h < set.history.len() {
            return h;
        }
        h + set.screen.partition_point(|m| {
            if inclusive {
                m.start <= key
            } else {
                m.start < key
            }
        })
    };
    match want {
        Want::AtOrAbove => match first_after(anchor, true).checked_sub(1) {
            Some(i) => Target::Index(i),
            None if !set.complete => Target::Wait,
            None if len == 0 => Target::NoMatch,
            None => Target::Index(0),
        },
        Want::AtOrBelow => {
            if !set.complete && set.covered_from > anchor.0 {
                return Target::Wait;
            }
            match first_after(anchor, false) {
                i if i < len => Target::Index(i),
                _ if len == 0 && set.complete => Target::NoMatch,
                _ if len == 0 => Target::Wait,
                _ => Target::Index(len - 1),
            }
        }
    }
}

/// Next (older) or Previous (newer) from position `from`, wrapping. 0 on an
/// empty set (callers check `len() > 0` first).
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

/// How a selection keyed by its start follows a new set. `before` and
/// `before_epoch` are the screen rows and epoch of the set the selection was
/// made in; `restart` the strongest restart since. A kept key stays; a
/// rewritten screen line selects the newest match; a trimmed or pruned one
/// clears. After a `Grid` restart the match nearest the view is picked;
/// after `Behind`/`Lost` a screen match is picked again at its screen
/// position and a history match clears. A new epoch with no restart reported
/// counts as `Lost`: the key's row numbers belong to another copy.
pub fn follow(
    selected: Option<(AbsRow, u32)>,
    before: Range<AbsRow>,
    before_epoch: u32,
    set: &MatchSet,
    restart: Option<Restart>,
) -> Follow {
    let Some(key) = selected else {
        return Follow::Nothing;
    };
    let restart = match restart {
        None if set.epoch() != before_epoch => Some(Restart::Lost),
        r => r,
    };
    match restart {
        Some(Restart::Grid) => Follow::NearView,
        Some(Restart::Behind | Restart::Lost) => match key
            .0
            .checked_sub(before.start)
            .filter(|_| before.contains(&key.0))
        {
            Some(y) => Follow::Pick {
                anchor: (set.screen_rows().start + y, key.1),
                want: Want::AtOrAbove,
            },
            None => Follow::Clear,
        },
        None | Some(Restart::Open) => match set.index_of(key) {
            Some(i) => Follow::Keep(i),
            None if before.contains(&key.0) => Follow::Newest,
            None => Follow::Clear,
        },
    }
}

/// Scrollback rows of the marks: every match's start row, sampled to
/// [`MAX_MARKS`] by index.
pub fn mark_rows(set: &MatchSet) -> Vec<AbsRow> {
    mark_picks(set.len(), MAX_MARKS)
        .into_iter()
        .filter_map(|i| set.get(i).map(|m| m.start.0))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;

    pub(crate) fn m(row: AbsRow, byte: u32, len: u32) -> Match {
        Match {
            start: (row, byte),
            end: (row, byte + len - 1),
        }
    }

    fn set(history: &[Match], screen: &[Match]) -> MatchSet {
        MatchSet::from_matches(7, history.to_vec(), screen.to_vec(), 10..14, false)
    }

    #[test]
    fn k_counts_from_the_newest() {
        let s = set(&[m(1, 0, 2), m(2, 0, 2)], &[m(11, 3, 2)]);
        assert_eq!(s.len(), 3);
        assert_eq!((s.k_of(2), s.k_of(0)), (0, 2));
        assert_eq!(s.index_of((2, 0)), Some(1));
        assert_eq!(s.index_of((11, 3)), Some(2));
        assert_eq!(s.index_of((11, 4)), None);
        assert_eq!(s.get(2), Some(&m(11, 3, 2)));
        assert!(s.complete() && !s.capped());
        assert_eq!(s.screen_rows(), 10..14);
    }

    #[test]
    fn trimming_drops_the_oldest_and_keeps_keys() {
        let mut s = set(&[m(1, 0, 2), m(3, 0, 2), m(5, 0, 2)], &[m(12, 0, 2)]);
        s.trim_before(3);
        assert_eq!(
            s.iter().copied().collect::<Vec<_>>(),
            vec![m(3, 0, 2), m(5, 0, 2), m(12, 0, 2)]
        );
        assert_eq!(s.index_of((5, 0)), Some(1), "keys are rows, not positions");
        assert!(s.covered_from() >= 3);
    }

    #[test]
    fn a_prune_past_the_oldest_kept_match_clears_the_cap() {
        let capped = || {
            MatchSet::from_matches(
                1,
                vec![m(3, 0, 2), m(5, 0, 2)],
                vec![m(12, 0, 2)],
                10..14,
                true,
            )
        };
        let mut s = capped();
        s.trim_before(3);
        assert!(s.capped(), "the unkept older matches may still be there");
        s.trim_before(4);
        assert!(
            !s.capped(),
            "every unkept match was older than row 3, and is pruned"
        );
        assert_eq!(s.history_len(), 1);
    }

    #[test]
    fn mark_rows_are_sorted_and_sampled() {
        let few = set(&[m(1, 0, 1), m(1, 4, 1), m(9, 0, 1)], &[m(12, 0, 1)]);
        assert_eq!(mark_rows(&few), vec![1, 1, 9, 12]);
        let many: Vec<Match> = (0..5000).map(|i| m(i, 0, 1)).collect();
        let rows = mark_rows(&set(&many, &[]));
        assert_eq!(rows.len(), crate::search::MAX_MARKS);
        assert!(rows.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!((rows[0], rows[rows.len() - 1]), (0, 4999));
    }

    /// Sorted matches spread over rows 0..40, those starting on every third
    /// row spanning into the next. Ends stay sorted with the starts (as for
    /// real matches, which all have the needle's length): whether a match
    /// spans depends on its row only, so a later start never ends earlier.
    pub(crate) fn matches_strategy() -> impl Strategy<Value = Vec<Match>> {
        proptest::collection::btree_set((0u64..40, 0u32..8), 0..30).prop_map(|starts| {
            starts
                .into_iter()
                .map(|(row, byte)| Match {
                    start: (row, byte),
                    end: (row + u64::from(row % 3 == 0), byte + 1),
                })
                .collect()
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn in_rows_finds_exactly_the_matches_touching_the_rows(all in matches_strategy(), lo in 0u64..45, len in 0u64..10) {
            let split = all.partition_point(|m| m.start.0 < 30);
            let s = MatchSet::from_matches(1, all[..split].to_vec(), all[split..].to_vec(), 30..40, false);
            let rows = lo..lo + len;
            let got: Vec<Match> = s.in_rows(rows.clone()).copied().collect();
            let want: Vec<Match> = all.iter().copied().filter(|m| m.start.0 < rows.end && m.end.0 >= rows.start).collect();
            prop_assert_eq!(got, want);
        }
    }

    /// A partial set: matches known from `covered_from` on.
    fn partial(all: &[Match], covered_from: AbsRow, complete: bool) -> MatchSet {
        let mut s = MatchSet::from_matches(
            1,
            all.iter()
                .copied()
                .filter(|m| m.start.0 >= covered_from)
                .collect(),
            vec![],
            40..40,
            false,
        );
        s.covered_from = covered_from;
        s.complete = complete;
        s
    }

    fn model_pick(all: &[Match], anchor: (AbsRow, u32), want: Want) -> Target {
        if all.is_empty() {
            return Target::NoMatch;
        }
        match want {
            Want::AtOrAbove => {
                Target::Index(all.iter().rposition(|m| m.start <= anchor).unwrap_or(0))
            }
            Want::AtOrBelow => Target::Index(
                all.iter()
                    .position(|m| m.start >= anchor)
                    .unwrap_or(all.len() - 1),
            ),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn pick_at_or_above_matches_the_model(all in matches_strategy(), row in 0u64..45, byte in 0u32..9) {
            let s = partial(&all, 0, true);
            prop_assert_eq!(pick(&s, (row, byte), Want::AtOrAbove), model_pick(&all, (row, byte), Want::AtOrAbove));
        }

        #[test]
        fn pick_at_or_below_matches_the_model(all in matches_strategy(), row in 0u64..45, byte in 0u32..9) {
            let s = partial(&all, 0, true);
            prop_assert_eq!(pick(&s, (row, byte), Want::AtOrBelow), model_pick(&all, (row, byte), Want::AtOrBelow));
        }

        #[test]
        fn pick_waits_while_the_fill_has_not_passed_the_anchor(all in matches_strategy(), covered in 0u64..45, row in 0u64..45, byte in 0u32..9, below in any::<bool>()) {
            let s = partial(&all, covered, false);
            let want = if below { Want::AtOrBelow } else { Want::AtOrAbove };
            let known: Vec<Match> = all.iter().copied().filter(|m| m.start.0 >= covered).collect();
            match pick(&s, (row, byte), want) {
                Target::Wait => {}
                Target::Index(i) => {
                    // An answer never changes when the fill brings older matches.
                    let full = model_pick(&all, (row, byte), want);
                    let offset = all.len() - known.len();
                    prop_assert_eq!(Target::Index(i + offset), full, "answered early");
                }
                Target::NoMatch => prop_assert!(false, "NoMatch before complete"),
            }
        }

        #[test]
        fn step_moves_older_and_newer_and_wraps(n in 1usize..30, from in 0usize..30) {
            let all: Vec<Match> = (0..n as u64).map(|i| m(i, 0, 1)).collect();
            let s = partial(&all, 0, true);
            let from = from % n;
            let older = step(&s, from, Nav::Next);
            let newer = step(&s, from, Nav::Previous);
            prop_assert_eq!(older, if from == 0 { n - 1 } else { from - 1 });
            prop_assert_eq!(newer, if from + 1 == n { 0 } else { from + 1 });
            prop_assert!(older < n && newer < n);
            prop_assert_eq!(step(&s, older, Nav::Previous), from);
        }
    }

    /// `all` as a set with the matches starting in rows 30..40 on the
    /// screen, known from `covered_from` on.
    fn with_screen(all: &[Match], covered_from: AbsRow, complete: bool) -> MatchSet {
        let known: Vec<Match> = all
            .iter()
            .copied()
            .filter(|m| m.start.0 >= covered_from)
            .collect();
        let split = known.partition_point(|m| m.start.0 < 30);
        let mut s = MatchSet::from_matches(
            1,
            known[..split].to_vec(),
            known[split..].to_vec(),
            30..40,
            false,
        );
        s.covered_from = covered_from;
        s.complete = complete;
        s
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// Picks and steps across the move from history to screen matches,
        /// complete or still filling.
        #[test]
        fn pick_and_step_cross_from_history_to_the_screen(
            all in matches_strategy(), covered in 0u64..45, complete in any::<bool>(),
            row in 0u64..45, byte in 0u32..9, below in any::<bool>(), from in 0usize..40,
        ) {
            let covered = if complete { 0 } else { covered };
            let s = with_screen(&all, covered, complete);
            let want = if below { Want::AtOrBelow } else { Want::AtOrAbove };
            let offset = all.iter().filter(|m| m.start.0 < covered).count();
            match pick(&s, (row, byte), want) {
                Target::Index(i) => prop_assert_eq!(Target::Index(i + offset), model_pick(&all, (row, byte), want)),
                Target::Wait => {
                    prop_assert!(!complete, "Wait once complete");
                    // Waiting is right only while older matches could change the answer.
                    let early = match want {
                        Want::AtOrAbove => s.iter().all(|m| m.start > (row, byte)),
                        // Nothing known yet: the fallback (the newest match)
                        // may still be an older one the fill brings.
                        Want::AtOrBelow => covered > row || s.is_empty(),
                    };
                    prop_assert!(early, "waited for nothing");
                }
                Target::NoMatch => prop_assert!(complete && all.is_empty()),
            }
            let n = s.len();
            if n > 0 {
                let at = from.min(n - 1);
                prop_assert_eq!(step(&s, from, Nav::Next), (at + n - 1) % n, "an out-of-range position counts as the newest");
                prop_assert_eq!(step(&s, from, Nav::Previous), (at + 1) % n);
            }
        }
    }

    #[test]
    fn step_on_an_empty_set_stays_at_zero() {
        assert_eq!(step(&MatchSet::new(1), 3, Nav::Next), 0);
        assert_eq!(
            pick(&MatchSet::new(1), (0, 0), Want::AtOrAbove),
            Target::Wait
        );
        let mut done = MatchSet::new(1);
        done.complete = true;
        assert_eq!(pick(&done, (0, 0), Want::AtOrBelow), Target::NoMatch);
    }

    #[test]
    fn a_new_epoch_without_a_restart_is_followed_as_lost() {
        // The set's rows are numbered by another copy than the selection's.
        let s = MatchSet::from_matches(9, vec![m(3, 0, 2)], vec![m(12, 1, 2)], 11..15, false);
        assert_eq!(
            follow(Some((3, 0)), 10..14, 1, &s, None),
            Follow::Clear,
            "not kept on another copy's row 3"
        );
        assert_eq!(
            follow(Some((12, 1)), 10..14, 1, &s, None),
            Follow::Pick {
                anchor: (13, 1),
                want: Want::AtOrAbove
            },
            "a screen match is picked again at its screen position"
        );
        assert_eq!(
            follow(Some((3, 0)), 10..14, 9, &s, None),
            Follow::Keep(0),
            "the same copy"
        );
    }

    #[test]
    fn a_selection_follows_its_key_across_updates() {
        let before = 10..14;
        let s = MatchSet::from_matches(1, vec![m(3, 0, 2)], vec![m(12, 1, 2)], 11..15, false);
        assert_eq!(follow(None, before.clone(), 1, &s, None), Follow::Nothing);
        assert_eq!(
            follow(Some((3, 0)), before.clone(), 1, &s, None),
            Follow::Keep(0),
            "still matches"
        );
        assert_eq!(
            follow(Some((2, 0)), before.clone(), 1, &s, None),
            Follow::Clear,
            "trimmed by the cap or pruned"
        );
        assert_eq!(
            follow(Some((10, 5)), before.clone(), 1, &s, None),
            Follow::Newest,
            "its screen line was rewritten"
        );
        assert_eq!(
            follow(Some((3, 0)), before.clone(), 1, &s, Some(Restart::Open)),
            Follow::Keep(0)
        );
        assert_eq!(
            follow(Some((3, 0)), before.clone(), 1, &s, Some(Restart::Grid)),
            Follow::NearView
        );
        assert_eq!(
            follow(Some((3, 0)), before.clone(), 1, &s, Some(Restart::Lost)),
            Follow::Clear,
            "a history match clears"
        );
        assert_eq!(
            follow(Some((12, 1)), before, 1, &s, Some(Restart::Behind)),
            Follow::Pick {
                anchor: (13, 1),
                want: Want::AtOrAbove
            },
            "a screen match is picked again at its screen position"
        );
    }
}
