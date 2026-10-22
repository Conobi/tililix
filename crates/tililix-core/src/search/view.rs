//! The find card's rules between the worker's posts and the frame: whether
//! a post applies, where the selection goes on typing, on Next and Previous
//! and on each post, and the highlights a frame draws from the match set and
//! that frame's own snapshot. Pure: plain values in, plain values out.

use std::ops::Range;

use tililix_vt::snapshot::{AbsSpan, ScreenKey, SearchHighlights, Snapshot, SpanBasis};

use super::index::AbsRow;
use super::matches::{follow, pick, step, Follow, Match, MatchSet, Nav, Restart, Target, Want};

/// The view in one match set's numbering: abs rows `rows`, screen row
/// `y` being `base + y`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewRows {
    pub base: AbsRow,
    pub rows: Range<AbsRow>,
}

impl ViewRows {
    fn bottom_right(&self) -> (AbsRow, u32) {
        (self.rows.end.saturating_sub(1), u32::MAX)
    }

    fn top_left(&self) -> (AbsRow, u32) {
        (self.rows.start, 0)
    }

    /// The whole match is on screen.
    fn shows(&self, m: &Match) -> bool {
        m.start.0 >= self.rows.start && m.end.0 < self.rows.end
    }
}

/// Where a pick starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickFrom {
    BottomRight,
    TopLeft,
    Key((AbsRow, u32)),
}

/// A typing or nav pick, kept while it gets `Wait` and retried at each post.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingPick {
    pub from: PickFrom,
    pub want: Want,
    /// The user-scroll epoch of the user's command; `None` for a quiet pick.
    /// A command scrolls to an off-screen pick only if the epoch is unchanged.
    pub command: Option<u64>,
}

/// The selection after a post or a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub key: Option<(AbsRow, u32)>,
    pub pending: Option<PendingPick>,
    /// The position of a match to bring into view (a user command's pick).
    pub scroll: Option<usize>,
}

impl Selection {
    fn none() -> Self {
        Self {
            key: None,
            pending: None,
            scroll: None,
        }
    }
}

/// A post for needle `generation` applies while the card is open and it
/// answers the newest needle, `current` (posts never go back, so `≥`).
pub fn applies(open: bool, current: u64, generation: u64) -> bool {
    open && generation >= current
}

/// The pick a new query makes: stay on the current match while it is on
/// screen (it still matches, else the nearest above it), otherwise the
/// newest match at or above the view's bottom-right. A user command.
pub fn typing_pick(
    set: Option<&MatchSet>,
    key: Option<(AbsRow, u32)>,
    view: Option<&ViewRows>,
    epoch: u64,
) -> PendingPick {
    let visible = match (set, key, view) {
        (Some(set), Some(key), Some(view)) => set
            .index_of(key)
            .and_then(|i| set.get(i))
            .is_some_and(|m| view.shows(m)),
        _ => false,
    };
    PendingPick {
        from: match key {
            Some(key) if visible => PickFrom::Key(key),
            _ => PickFrom::BottomRight,
        },
        want: Want::AtOrAbove,
        command: Some(epoch),
    }
}

/// Resolves `pending` against `set`; keeps it while the fill could still
/// change the answer or the view is unknown.
fn resolve(set: &MatchSet, pending: PendingPick, view: Option<&ViewRows>, epoch: u64) -> Selection {
    let anchor = match pending.from {
        PickFrom::Key(key) => Some(key),
        PickFrom::BottomRight => view.map(ViewRows::bottom_right),
        PickFrom::TopLeft => view.map(ViewRows::top_left),
    };
    let Some(anchor) = anchor else {
        return Selection {
            pending: Some(pending),
            ..Selection::none()
        };
    };
    match pick(set, anchor, pending.want) {
        Target::Index(i) => {
            let found = set.get(i);
            let off_screen = view.is_some_and(|v| found.is_some_and(|m| !v.shows(m)));
            Selection {
                key: found.map(|m| m.start),
                pending: None,
                scroll: (pending.command == Some(epoch) && off_screen).then_some(i),
            }
        }
        Target::Wait => Selection {
            pending: Some(pending),
            ..Selection::none()
        },
        Target::NoMatch => Selection::none(),
    }
}

/// Next (older) or Previous (newer): a step from the current match, or,
/// with none, `AtOrAbove` from the view's bottom-right (Next) or
/// `AtOrBelow` from its top-left (Previous). Scrolls when the match is off
/// screen (a user command, now).
pub fn navigate(
    set: &MatchSet,
    key: Option<(AbsRow, u32)>,
    nav: Nav,
    view: Option<&ViewRows>,
    epoch: u64,
) -> Selection {
    match key.and_then(|k| set.index_of(k)) {
        Some(i) => {
            let j = step(set, i, nav);
            let found = set.get(j);
            Selection {
                key: found.map(|m| m.start),
                pending: None,
                scroll: view
                    .is_some_and(|v| found.is_some_and(|m| !v.shows(m)))
                    .then_some(j),
            }
        }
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

/// The selection after a post: a waiting pick is resolved first (a key
/// from before a restart, or from a set of another epoch, falls back to the
/// view's bottom-right); otherwise
/// the old selection follows the rules of `follow` (kept, re-picked near the
/// view after a resize, re-picked at its screen position after a restart,
/// the newest when its screen line was rewritten, cleared when its row is
/// gone), with no scroll. With no key (as on entering the alternate screen,
/// whose first post the widget hands over without the primary selection)
/// nothing is selected: the counter shows "0/N" until Next or Previous.
pub fn after_update(
    set: &MatchSet,
    before: Option<&MatchSet>,
    key: Option<(AbsRow, u32)>,
    restart: Option<Restart>,
    pending: Option<PendingPick>,
    view: Option<&ViewRows>,
    epoch: u64,
) -> Selection {
    if let Some(mut pending) = pending {
        // A key from another copy numbers other rows: pick from the view.
        let renumbered = restart.is_some() || before.is_some_and(|b| b.epoch() != set.epoch());
        if renumbered && matches!(pending.from, PickFrom::Key(_)) {
            pending.from = PickFrom::BottomRight;
        }
        return resolve(set, pending, view, epoch);
    }
    let quiet = |from: PickFrom, want: Want| {
        resolve(
            set,
            PendingPick {
                from,
                want,
                command: None,
            },
            view,
            epoch,
        )
    };
    let before_rows = before.map_or(0..0, MatchSet::screen_rows);
    let before_epoch = before.map_or(set.epoch(), MatchSet::epoch);
    match follow(key, before_rows, before_epoch, set, restart) {
        Follow::Keep(_) => Selection {
            key,
            ..Selection::none()
        },
        Follow::NearView => quiet(PickFrom::BottomRight, Want::AtOrAbove),
        Follow::Pick { anchor, want } => quiet(PickFrom::Key(anchor), want),
        Follow::Newest => Selection {
            key: set
                .len()
                .checked_sub(1)
                .and_then(|i| set.get(i))
                .map(|m| m.start),
            ..Selection::none()
        },
        Follow::Clear | Follow::Nothing => Selection::none(),
    }
}

/// The highlights a copied frame draws from `results` (the screen the set
/// was found on, and the set): the matches touching its view, mapped to
/// screen rows with the frame's own origin (base 0 on the alternate screen)
/// and to columns with `row_byte_columns`, the selected one also as
/// `selected`. None when the frame shows another screen, has no origin of
/// the set's epoch, or a byte has no column. A match starting above the view
/// (even on a row pruned since the post, below the base) is drawn from the
/// view's first cell. O(log n + visible matches + cells of the rows with
/// matches).
pub fn highlights_for(
    results: Option<(ScreenKey, &MatchSet)>,
    key: Option<(AbsRow, u32)>,
    snap: &Snapshot,
) -> SearchHighlights {
    let Some((found_on, set)) = results else {
        return SearchHighlights::default();
    };
    let screen = snap.screen_key();
    if found_on != screen || snap.rows() == 0 || snap.cols() == 0 {
        return SearchHighlights::default();
    }
    let base = match screen {
        ScreenKey::Alternate => 0,
        ScreenKey::Primary => match snap.origin() {
            Some(origin) if origin.epoch == set.epoch() => origin.base,
            _ => return SearchHighlights::default(),
        },
    };
    let vp = snap.viewport();
    let top = base + vp.offset;
    let rows = top..top + snap.rows() as u64;
    let mut maps: Vec<Option<(bool, Vec<u16>)>> = vec![None; snap.rows()];
    let mut column = |row: AbsRow, byte: u32| -> Option<usize> {
        let vr = usize::try_from(row.checked_sub(top)?)
            .ok()
            .filter(|&r| r < snap.rows())?;
        let (mapped, map) = maps[vr].get_or_insert_with(|| {
            let mut map = Vec::new();
            (snap.row_byte_columns(vr, &mut map), map)
        });
        let b = byte as usize;
        if *mapped {
            map.get(b).map(|&c| usize::from(c))
        } else {
            (b < snap.cols()).then_some(b)
        }
    };
    let (mut matches, mut selected) = (Vec::new(), None);
    for m in set.in_rows(rows.clone()) {
        // Rows as screen rows; `checked_sub` keeps every conversion total.
        let start = if m.start.0 < top {
            Some((vp.offset, 0))
        } else {
            m.start
                .0
                .checked_sub(base)
                .zip(column(m.start.0, m.start.1))
        };
        let end = if m.end.0 >= rows.end {
            m.end.0.checked_sub(base).map(|r| (r, snap.cols() - 1))
        } else {
            m.end.0.checked_sub(base).zip(column(m.end.0, m.end.1))
        };
        let (Some((sr, sc)), Some((er, ec))) = (start, end) else {
            continue;
        };
        let (Ok(sr), Ok(er)) = (usize::try_from(sr), usize::try_from(er)) else {
            continue;
        };
        let span: AbsSpan = ((sr, sc), (er, ec));
        if key == Some(m.start) {
            selected = Some(span);
        }
        matches.push(span);
    }
    SearchHighlights {
        matches,
        selected,
        basis: SpanBasis {
            total: vp.total,
            origin: snap.origin(),
            screen,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::counter_label;
    use std::time::Duration;
    use tililix_vt::reader::AnchorMark;
    use tililix_vt::Terminal;

    fn m(row: AbsRow, byte: u32, len: u32) -> Match {
        Match {
            start: (row, byte),
            end: (row, byte + len - 1),
        }
    }

    fn view(rows: std::ops::Range<AbsRow>) -> ViewRows {
        ViewRows { base: 0, rows }
    }

    #[test]
    fn an_update_for_an_older_generation_is_dropped() {
        assert!(!applies(true, 5, 4), "an older needle's answer");
        assert!(applies(true, 4, 4));
        assert!(!applies(false, 4, 4), "the card closed");
    }

    #[test]
    fn the_selection_follows_its_key_across_updates() {
        let before = MatchSet::from_matches(1, vec![m(3, 0, 2)], vec![m(12, 1, 2)], 10..14, false);
        let after = MatchSet::from_matches(
            1,
            vec![m(3, 0, 2), m(8, 0, 2)],
            vec![m(13, 0, 2)],
            11..15,
            false,
        );
        let v = view(11..15);
        let kept = after_update(&after, Some(&before), Some((3, 0)), None, None, Some(&v), 0);
        assert_eq!(
            (kept.key, kept.scroll),
            (Some((3, 0)), None),
            "still matches: kept, no scroll"
        );
        let rewritten = after_update(
            &after,
            Some(&before),
            Some((12, 1)),
            None,
            None,
            Some(&v),
            0,
        );
        assert_eq!(
            rewritten.key,
            Some((13, 0)),
            "its screen line was rewritten: the newest"
        );
        let gone = after_update(&after, Some(&before), Some((2, 0)), None, None, Some(&v), 0);
        assert_eq!(gone.key, None, "trimmed by the cap or pruned: 0/N");
    }

    #[test]
    fn a_restart_reselects_the_nearest_match_without_scrolling() {
        let set = MatchSet::from_matches(
            9,
            vec![m(2, 0, 2), m(40, 0, 2)],
            vec![m(51, 0, 2)],
            50..55,
            false,
        );
        let v = view(30..35);
        let s = after_update(
            &set,
            None,
            Some((7, 7)),
            Some(Restart::Grid),
            None,
            Some(&v),
            0,
        );
        assert_eq!(
            s.key,
            Some((2, 0)),
            "AtOrAbove from the view's bottom-right"
        );
        assert_eq!(s.scroll, None, "quietly");
        let lost = after_update(
            &set,
            None,
            Some((7, 7)),
            Some(Restart::Lost),
            None,
            Some(&v),
            0,
        );
        assert_eq!(
            lost.key, None,
            "a history selection clears after ED3 or a flood restart"
        );
    }

    #[test]
    fn the_alternate_screen_selects_nothing_until_next() {
        // The widget saves the primary selection on the switch and passes no
        // key and no `before` for the alternate screen's first post.
        let alt = MatchSet::from_matches(5, vec![], vec![m(0, 0, 6), m(3, 2, 6)], 0..24, false);
        let first = after_update(
            &alt,
            None,
            None,
            Some(Restart::Open),
            None,
            Some(&view(0..24)),
            0,
        );
        assert_eq!(
            first,
            Selection {
                key: None,
                pending: None,
                scroll: None
            },
            "nothing selected"
        );
        let k = first
            .key
            .and_then(|key| alt.index_of(key))
            .map(|i| alt.k_of(i));
        assert_eq!(
            counter_label(false, k, alt.len(), alt.complete(), alt.capped()).0,
            "0/2"
        );
        let next = navigate(&alt, first.key, Nav::Next, Some(&view(0..24)), 0);
        assert_eq!(
            next.key,
            Some((3, 2)),
            "Next selects the newest at or above the view's bottom"
        );
        let later = after_update(
            &alt,
            Some(&alt),
            next.key,
            None,
            None,
            Some(&view(0..24)),
            0,
        );
        assert_eq!(
            later.key,
            Some((3, 2)),
            "and the selection then follows its key"
        );
    }

    #[test]
    fn typing_stays_on_a_visible_match_and_otherwise_picks_near_the_bottom() {
        let set = MatchSet::from_matches(1, vec![m(5, 0, 2), m(21, 3, 2)], vec![], 30..34, false);
        let on = typing_pick(Some(&set), Some((21, 3)), Some(&view(20..25)), 7);
        assert_eq!(
            on,
            PendingPick {
                from: PickFrom::Key((21, 3)),
                want: Want::AtOrAbove,
                command: Some(7)
            }
        );
        let off = typing_pick(Some(&set), Some((5, 0)), Some(&view(20..25)), 7);
        assert_eq!(off.from, PickFrom::BottomRight);
        // The answer for the new needle: the visible match still matches.
        let answer =
            MatchSet::from_matches(1, vec![m(5, 0, 3), m(21, 3, 3)], vec![], 30..34, false);
        let s = after_update(
            &answer,
            Some(&set),
            None,
            None,
            Some(on),
            Some(&view(20..25)),
            7,
        );
        assert_eq!((s.key, s.scroll, s.pending), (Some((21, 3)), None, None));
        let s = after_update(
            &answer,
            Some(&set),
            None,
            None,
            Some(off),
            Some(&view(30..33)),
            7,
        );
        assert_eq!(
            s.key,
            Some((21, 3)),
            "the newest at or above the bottom-right of the view"
        );
        assert_eq!(
            s.scroll,
            Some(1),
            "off screen: the user's command scrolls to it"
        );
        let s = after_update(
            &answer,
            Some(&set),
            None,
            None,
            Some(off),
            Some(&view(30..33)),
            8,
        );
        assert_eq!(s.scroll, None, "the user scrolled since: no scroll");
    }

    #[test]
    fn a_typing_pick_keyed_in_an_older_copy_picks_from_the_view() {
        let older = MatchSet::from_matches(1, vec![m(5, 0, 2), m(21, 3, 2)], vec![], 30..34, false);
        let pick = typing_pick(Some(&older), Some((21, 3)), Some(&view(20..25)), 7);
        assert_eq!(pick.from, PickFrom::Key((21, 3)));
        // The new copy numbers rows differently: row 21 is another line now.
        let newer =
            MatchSet::from_matches(2, vec![m(21, 9, 2), m(40, 0, 2)], vec![], 50..54, false);
        let s = after_update(
            &newer,
            Some(&older),
            None,
            None,
            Some(pick),
            Some(&view(40..45)),
            7,
        );
        assert_eq!(
            s.key,
            Some((40, 0)),
            "from the view's bottom-right, not old row 21"
        );
    }

    #[test]
    fn next_without_a_selection_picks_above_the_view_and_waits_while_the_fill_runs() {
        let mut partial = MatchSet::new(1);
        let set = MatchSet::from_matches(1, vec![m(5, 0, 2), m(21, 3, 2)], vec![], 30..34, false);
        let s = navigate(&set, None, Nav::Next, Some(&view(10..15)), 0);
        assert_eq!(s.key, Some((5, 0)));
        assert_eq!(s.scroll, Some(0), "off screen");
        let s = navigate(&set, Some((21, 3)), Nav::Next, Some(&view(20..25)), 0);
        assert_eq!(
            (s.key, s.scroll),
            (Some((5, 0)), Some(0)),
            "older, off screen"
        );
        let s = navigate(&set, Some((5, 0)), Nav::Next, Some(&view(0..25)), 0);
        assert_eq!((s.key, s.scroll), (Some((21, 3)), None), "wraps; visible");
        let s = navigate(&set, None, Nav::Previous, Some(&view(10..15)), 0);
        assert_eq!(s.key, Some((21, 3)), "AtOrBelow from the top-left");
        let waiting = navigate(&partial, None, Nav::Next, Some(&view(10..15)), 0);
        assert!(
            waiting.pending.is_some() && waiting.key.is_none(),
            "nothing known yet"
        );
        partial = set;
        let s = after_update(
            &partial,
            None,
            None,
            None,
            waiting.pending,
            Some(&view(10..15)),
            0,
        );
        assert_eq!(s.key, Some((5, 0)), "the pick resolves on the next post");
    }

    /// A 5×20 terminal with 40 lines, its tracked row naming `abs` at screen row 30.
    fn anchored(abs: u64, epoch: u32) -> Terminal {
        let mut t = Terminal::new(5, 20, 1000).expect("terminal");
        for i in 0..40 {
            t.feed(format!("line {i:02} here\r\n").as_bytes());
        }
        t.set_row_anchor(30, AnchorMark { abs, epoch })
            .expect("anchor");
        t
    }

    #[test]
    fn highlights_are_built_from_the_frame_s_own_origin() {
        let mut t = anchored(130, 4);
        let snap = t.snapshot();
        let top = snap.viewport().offset;
        // base 100: the view's second row is abs 100 + top + 1.
        let row = 100 + top + 1;
        let set = MatchSet::from_matches(4, vec![], vec![m(row, 5, 2)], row - 1..row + 4, false);
        let h = highlights_for(Some((ScreenKey::Primary, &set)), Some((row, 5)), &snap);
        let span = ((top as usize + 1, 5), (top as usize + 1, 6));
        assert_eq!(h.matches, vec![span]);
        assert_eq!(h.selected, Some(span));
        assert_eq!(h.basis.origin, snap.origin());
        assert_eq!(
            snap.visible_search().len(),
            0,
            "the snapshot draws nothing until it gets them"
        );
        // A later frame numbers rows from base 110: the same match is ten
        // screen rows higher, out of this view.
        t.set_row_anchor(30, AnchorMark { abs: 140, epoch: 4 })
            .expect("anchor");
        let later = t.snapshot();
        assert!(
            highlights_for(Some((ScreenKey::Primary, &set)), None, &later)
                .matches
                .is_empty()
        );
        // Another epoch's frame draws nothing.
        t.set_row_anchor(30, AnchorMark { abs: 130, epoch: 5 })
            .expect("anchor");
        assert_eq!(
            highlights_for(Some((ScreenKey::Primary, &set)), None, &t.snapshot()),
            SearchHighlights::default()
        );
    }

    #[test]
    fn a_match_starting_on_a_pruned_row_is_drawn_from_the_view_s_first_cell() {
        // base 100 and the view at the top of the scrollback: its first row is
        // abs 100. A soft-wrapped match from abs 99 (pruned since the worker's
        // post) into abs 100 must not take a row number below the base.
        let mut t = anchored(130, 4);
        t.scroll_viewport_to_row(0);
        let snap = t.snapshot();
        assert_eq!(
            snap.viewport().offset,
            0,
            "precondition: the view shows the oldest rows"
        );
        let set = MatchSet::from_matches(
            4,
            vec![
                Match {
                    start: (99, 15),
                    end: (100, 2),
                },
                m(100, 5, 2),
            ],
            vec![],
            130..135,
            false,
        );
        let h = highlights_for(Some((ScreenKey::Primary, &set)), Some((99, 15)), &snap);
        assert_eq!(
            h.matches,
            vec![((0, 0), (0, 2)), ((0, 5), (0, 6))],
            "clamped to the first visible row"
        );
        assert_eq!(h.selected, Some(((0, 0), (0, 2))));
        // Entirely below the base: not drawn (and not touching the view anyway).
        let gone = MatchSet::from_matches(4, vec![m(98, 0, 2)], vec![], 130..135, false);
        assert!(
            highlights_for(Some((ScreenKey::Primary, &gone)), None, &snap)
                .matches
                .is_empty()
        );
    }

    #[test]
    fn a_frame_without_origin_has_no_highlights() {
        let mut t = Terminal::new(5, 20, 1000).expect("terminal");
        t.feed(b"needle\r\n");
        let snap = t.snapshot();
        let set = MatchSet::from_matches(4, vec![], vec![m(0, 0, 6)], 0..5, false);
        assert_eq!(
            highlights_for(Some((ScreenKey::Primary, &set)), None, &snap),
            SearchHighlights::default()
        );
        assert_eq!(
            highlights_for(None, None, &snap),
            SearchHighlights::default(),
            "no results"
        );
        // The alternate screen's copy is numbered from 0: no origin needed.
        t.feed(b"\x1b[?1049hneedle");
        let alt = t.snapshot();
        assert_eq!(
            highlights_for(Some((ScreenKey::Alternate, &set)), None, &alt).matches,
            vec![((0, 0), (0, 5))]
        );
    }

    /// On-CPU time of this thread from `/proc/thread-self/schedstat`. Stale
    /// by up to a scheduler tick, so the cost tests average many calls.
    fn thread_cpu() -> Duration {
        let stat = std::fs::read_to_string("/proc/thread-self/schedstat").expect("schedstat");
        let ns: u64 = stat
            .split_whitespace()
            .next()
            .and_then(|field| field.parse().ok())
            .expect("schedstat on-CPU nanoseconds");
        Duration::from_nanos(ns)
    }

    /// The main thread's work per post with 10 001 matches: `applies`, the
    /// selection rules and the counter. The widget adds an `Arc` swap and a
    /// label update, both constant.
    #[test]
    #[ignore = "measurement: cargo test --release -p tililix-core --lib -- --ignored search::view::tests::cost"]
    fn cost_of_applying_a_post_with_10k_matches_is_at_most_100_us() {
        let history: Vec<Match> = (0..10_000).map(|i| m(i, 4, 6)).collect();
        let before = MatchSet::from_matches(
            1,
            history.clone(),
            vec![m(10_010, 0, 6)],
            10_005..10_045,
            true,
        );
        let after = MatchSet::from_matches(1, history, vec![m(10_011, 0, 6)], 10_006..10_046, true);
        let v = view(10_006..10_046);
        let runs = 10_000u32;
        let start = thread_cpu();
        for i in 0..runs {
            assert!(applies(true, 3, 3));
            let s = after_update(
                &after,
                Some(&before),
                Some((u64::from(i) % 10_000, 4)),
                None,
                None,
                Some(&v),
                0,
            );
            let k = s
                .key
                .and_then(|key| after.index_of(key))
                .map(|j| after.k_of(j));
            std::hint::black_box(counter_label(
                false,
                k,
                after.len(),
                after.complete(),
                after.capped(),
            ));
        }
        let each = (thread_cpu() - start) / runs;
        println!("a post with {} matches: {each:?} CPU", after.len());
        assert!(each <= Duration::from_micros(100), "{each:?} CPU per post");
    }

    /// One copied frame's highlights at 200×60 with matches on every visible
    /// row, each row holding a two-byte character so every row needs its
    /// byte → column map (the dearest case).
    #[test]
    #[ignore = "measurement: cargo test --release -p tililix-core --lib -- --ignored search::view::tests::cost"]
    fn cost_of_a_200x60_frame_s_highlights_is_at_most_100_us() {
        let mut t = Terminal::new(60, 200, 1000).expect("terminal");
        for i in 0..200 {
            t.feed(format!("é row {i:03} {}\r\n", "ab ".repeat(60)).as_bytes());
        }
        let history = t.scrollback_rows();
        t.set_row_anchor(
            history - 1,
            AnchorMark {
                abs: history - 1,
                epoch: 1,
            },
        )
        .expect("anchor");
        let snap = t.snapshot();
        // "é row 000 " is 11 bytes; each "ab " after it starts at 11 + 3k.
        let all: Vec<Match> = (0..history + 60)
            .flat_map(|row| (0..20).map(move |k| m(row, 11 + 3 * k, 2)))
            .collect();
        let split = all.partition_point(|x| x.start.0 < history);
        let set = MatchSet::from_matches(
            1,
            all[..split].to_vec(),
            all[split..].to_vec(),
            history..history + 60,
            false,
        );
        let key = Some((history + 30, 11));
        let built = highlights_for(Some((ScreenKey::Primary, &set)), key, &snap);
        assert!(
            built.matches.len() >= 59 * 20,
            "matches on every visible row: {}",
            built.matches.len()
        );
        let runs = 1_000u32;
        let start = thread_cpu();
        for _ in 0..runs {
            std::hint::black_box(highlights_for(Some((ScreenKey::Primary, &set)), key, &snap));
        }
        let each = (thread_cpu() - start) / runs;
        println!(
            "highlights for a 200×60 frame, {} spans: {each:?} CPU",
            built.matches.len()
        );
        assert!(each <= Duration::from_micros(100), "{each:?} CPU per frame");
    }
}
