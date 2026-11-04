//! Finding a needle in the copy with `memchr::memmem::Finder` (forward,
//! SIMD; `FinderRev` has no SIMD and is never used). Matches overlap, as in
//! Ghostty: after a hit at `p` the next search starts at `p + 1`. No needle
//! holds `\n`, so no match crosses a hard line end; a match across a soft
//! wrap or a chunk cut is found through a seam window.

use std::ops::Range;

use memchr::memmem;

use super::index::{AbsRow, Index};
use super::matches::{Match, MatchSet};
use super::MAX_QUERY_BYTES;

/// Bytes scanned between two `live()` checks (plus a needle's overlap).
pub const WINDOW: usize = 64 * 1024;

/// A lowercased, normalised needle (1..=1024 bytes, no `\n`) and its
/// forward finder.
pub struct Needle {
    bytes: Vec<u8>,
    finder: memmem::Finder<'static>,
}

impl std::fmt::Debug for Needle {
    /// Never shows the needle: it is the user's query.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // i18n-ignore: Debug output for logs and tests
        write!(f, "Needle({} bytes)", self.bytes.len())
    }
}

impl Needle {
    /// `None` when empty, longer than [`MAX_QUERY_BYTES`] or holding `\n`.
    pub fn new(normalised: &str) -> Option<Self> {
        let mut bytes = normalised.as_bytes().to_vec();
        if bytes.is_empty() || bytes.len() > MAX_QUERY_BYTES || bytes.contains(&b'\n') {
            return None;
        }
        bytes.make_ascii_lowercase();
        let finder = memmem::Finder::new(&bytes).into_owned();
        Some(Self { bytes, finder })
    }

    /// Bytes searched for, at most [`MAX_QUERY_BYTES`].
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Always false: an empty needle is never built.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The lowercased bytes searched for.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// How far a scan got: all of it, or stopped by `live()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scan {
    Done,
    Cancelled,
}

/// What changed in the copy since its last match pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    /// Rows before this one were pruned.
    pub first_live: AbsRow,
    /// History rows appended at the end.
    pub appended: Range<AbsRow>,
    /// History rows filled in at the front.
    pub prepended: Range<AbsRow>,
    /// The screen rows were replaced.
    pub tail: bool,
}

/// Calls `hit` with the start of every overlapping match in `hay`, ascending.
fn overlapping(finder: &memmem::Finder<'_>, hay: &[u8], mut hit: impl FnMut(usize)) {
    let mut at = 0;
    while at < hay.len() {
        let Some(p) = finder.find(&hay[at..]) else {
            break;
        };
        hit(at + p);
        at += p + 1;
    }
}

/// Appends up to `k` bytes that follow chunk `ci`, walking on while each
/// chunk continues.
fn bytes_after(index: &Index, ci: usize, k: usize, out: &mut Vec<u8>) {
    let mut c = ci + 1;
    let mut left = k;
    while left > 0 {
        let Some(chunk) = index.chunk(c) else {
            return;
        };
        let text = &chunk.text()[chunk.live_start()..];
        let take = left.min(text.len());
        out.extend_from_slice(&text[..take]);
        left -= take;
        if !chunk.continues() {
            return;
        }
        c += 1;
    }
}

/// Calls `hit` with every match start in chunk `ci` at a byte in `range`
/// (ascending). A match may end in a later chunk when this one continues:
/// those are found in a seam of the last `n − 1` bytes and the next `n − 1`,
/// keeping only hits that cross, so none counts twice.
fn starts_in(
    index: &Index,
    needle: &Needle,
    ci: usize,
    range: Range<usize>,
    hit: &mut dyn FnMut(usize),
) {
    let Some(chunk) = index.chunk(ci) else {
        return;
    };
    let text = chunk.text();
    let n = needle.len();
    let range = range.start.min(text.len())..range.end.min(text.len());
    if range.is_empty() {
        return;
    }
    let inner_end = (range.end + n - 1).min(text.len());
    overlapping(&needle.finder, &text[range.start..inner_end], |p| {
        hit(range.start + p)
    });
    if chunk.continues() && range.end + n - 1 > text.len() {
        let from = range.start.max(text.len().saturating_sub(n - 1));
        let mut seam = text[from..].to_vec();
        let left = seam.len();
        bytes_after(index, ci, n - 1, &mut seam);
        overlapping(&needle.finder, &seam, |p| {
            if p < left && p + n > left && from + p < range.end {
                hit(from + p);
            }
        });
    }
}

/// The match of `needle` starting at byte `at` of chunk `ci`; its last byte
/// may lie in a later chunk, counted from that chunk's live start (as
/// `bytes_after` reads it).
fn match_at(index: &Index, needle: &Needle, ci: usize, at: usize) -> Option<Match> {
    let start = index.chunk(ci)?.locate(at);
    let mut c = ci;
    let mut last = at + needle.len() - 1;
    loop {
        let chunk = index.chunk(c)?;
        if last < chunk.text().len() {
            return Some(Match {
                start,
                end: chunk.locate(last),
            });
        }
        last -= chunk.text().len();
        c += 1;
        last += index.chunk(c)?.live_start();
    }
}

/// Matches starting in chunk `ci`'s bytes `range`, ascending.
fn found_in(index: &Index, needle: &Needle, ci: usize, range: Range<usize>) -> Vec<Match> {
    let mut found = Vec::new();
    starts_in(index, needle, ci, range, &mut |p| {
        if let Some(m) = match_at(index, needle, ci, p) {
            found.push(m);
        }
    });
    found
}

/// Newest-first scan of the whole copy into `out` (reset to the copy's
/// epoch): every screen match, then history matches newest first until `cap`
/// (the set is then capped). Each chunk is walked in windows of [`WINDOW`]
/// bytes from its end, each window scanned forward; `live` sees the partial
/// set before each window and returns false to stop.
pub fn scan_all(
    index: &Index,
    needle: &Needle,
    cap: usize,
    live: &mut dyn FnMut(&MatchSet) -> bool,
    out: &mut MatchSet,
) -> Scan {
    *out = MatchSet::new(index.epoch());
    let tail = index.chunk_count() - 1;
    if let Some(chunk) = index.chunk(tail) {
        let screen = found_in(index, needle, tail, chunk.live_start()..chunk.text().len());
        out.replace_screen(screen, index.tail_rows());
    }
    for ci in (0..tail).rev() {
        let Some(chunk) = index.chunk(ci) else {
            continue;
        };
        let lo = chunk.live_start();
        let mut hi = chunk.text().len();
        while hi > lo {
            if !live(out) {
                return Scan::Cancelled;
            }
            // Windows start on a row, so coverage is a whole row.
            let mut from = chunk.row_start(chunk.locate(hi.saturating_sub(WINDOW).max(lo)).0);
            if from >= hi {
                from = chunk.row_start(chunk.locate(hi - 1).0);
            }
            let from = from.max(lo);
            let found = found_in(index, needle, ci, from..hi);
            if !out.push_older_history(found, cap) {
                return Scan::Done;
            }
            out.cover_from(chunk.locate(from).0);
            hi = from;
        }
    }
    out.cover_from(index.history_rows().start);
    Scan::Done
}

/// Matches starting no earlier than `back` bytes before row `rows.start` and
/// in a row before `rows.end`, ascending, kept by `keep`. The lookback
/// crosses into earlier chunks only through soft wraps (`continues`).
fn scan_rows(
    index: &Index,
    needle: &Needle,
    rows: Range<AbsRow>,
    back: usize,
    keep: &dyn Fn(&Match) -> bool,
) -> Vec<Match> {
    let mut out = Vec::new();
    let Some((ci, at)) = index.position(rows.start) else {
        return out;
    };
    // The lookback, oldest piece first.
    let mut pieces = Vec::new();
    let (mut c, mut end, mut need) = (ci, at, back);
    while need > 0 {
        let Some(chunk) = index.chunk(c) else {
            break;
        };
        let from = end.saturating_sub(need).max(chunk.live_start());
        if from < end {
            pieces.push((c, from..end));
            need -= end - from;
        }
        if need == 0
            || c == 0
            || !index.chunk(c - 1).is_some_and(|p| p.continues())
            || from > chunk.live_start()
        {
            break;
        }
        c -= 1;
        end = index.chunk(c).map_or(0, |p| p.text().len());
    }
    for (c, range) in pieces.into_iter().rev() {
        out.extend(
            found_in(index, needle, c, range)
                .into_iter()
                .filter(|m| keep(m)),
        );
    }
    // The rows themselves.
    let (mut c, mut from) = (ci, at);
    if !rows.is_empty() {
        while let Some(chunk) = index.chunk(c) {
            let to = chunk.row_start(rows.end);
            out.extend(
                found_in(index, needle, c, from..to)
                    .into_iter()
                    .filter(|m| keep(m)),
            );
            if chunk.end_row() >= rows.end {
                break;
            }
            c += 1;
            from = index.chunk(c).map_or(0, |next| next.live_start());
        }
    }
    out
}

/// Matches only what `change` describes into `out`, which matched the copy
/// before it: pruned rows leave, filled rows add older history matches
/// while under `cap`, appended rows (and the seam before them) add newer
/// history matches, a new tail replaces the screen matches (and the history
/// matches that ran into it); without a new tail, screen matches on rows
/// that became history leave. A set from another epoch is rebuilt in full.
pub fn scan_update(
    index: &Index,
    needle: &Needle,
    cap: usize,
    change: &Change,
    out: &mut MatchSet,
) {
    if out.epoch() != index.epoch() {
        let _ = scan_all(index, needle, cap, &mut |_| true, out);
        return;
    }
    let n = needle.len();
    out.trim_before(change.first_live);
    // Filled rows first. When the copy had no history before (a rebuild
    // turn), a match starting in the newest filled row may run into the
    // appended rows or the screen; the steps below drop such a match
    // (`drop_history_ending_from`) and find it once again, so it never
    // counts twice.
    if !change.prepended.is_empty() && !out.capped() {
        let p = change.prepended.clone();
        let found = scan_rows(index, needle, p.clone(), 0, &|m| m.start.0 < p.end);
        if out.push_older_history(found, cap) {
            out.cover_from(p.start);
        }
    }
    if !change.appended.is_empty() {
        let a = change.appended.start;
        out.drop_history_ending_from(a);
        let found = scan_rows(index, needle, change.appended.clone(), n - 1, &|m| {
            m.end.0 >= a
        });
        out.push_newer_history(found, cap);
        // The appended rows may have been screen rows the set still holds
        // matches for; the copy dropped them from its tail.
        out.keep_screen_in(index.tail_rows());
    }
    if change.tail {
        let t = index.tail_rows().start;
        out.drop_history_ending_from(t);
        let crossing = scan_rows(index, needle, t..t, n - 1, &|m| {
            m.start.0 < t && m.end.0 >= t
        });
        out.push_newer_history(crossing, cap);
        let screen = scan_rows(index, needle, index.tail_rows(), 0, &|m| m.start.0 >= t);
        out.replace_screen(screen, index.tail_rows());
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::search::index::tests::{dump, text};
    use crate::search::index::{AbsRow, Index};
    use crate::search::matches::{Match, MatchSet};
    use proptest::prelude::*;

    fn needle(s: &str) -> Needle {
        Needle::new(s).expect("a needle")
    }

    fn all(index: &Index, n: &Needle, cap: usize) -> MatchSet {
        let mut out = MatchSet::new(index.epoch());
        assert!(matches!(
            scan_all(index, n, cap, &mut |_| true, &mut out),
            Scan::Done
        ));
        out
    }

    fn starts(set: &MatchSet) -> Vec<(AbsRow, u32)> {
        set.iter().map(|m| m.start).collect()
    }

    /// History `rows` from row 0 and an empty tail after them.
    fn history(rows: &[(&str, bool)]) -> Index {
        let mut index = Index::new(1, 10, 2);
        index.append_history(0, &text(rows));
        index.set_tail(rows.len() as u64, &text(&[]));
        index
    }

    /// Every overlapping match of `n` in the copy, found naively over the
    /// joined text, split into (history, screen) like the set.
    pub(crate) fn naive(index: &Index, n: &[u8], cap: usize) -> (Vec<Match>, Vec<Match>, bool) {
        let rows = dump(index);
        let (mut joined, mut at) = (Vec::new(), Vec::new());
        for (row, t, wrapped) in &rows {
            for (b, byte) in t.bytes().enumerate() {
                joined.push(byte);
                at.push((*row, b as u32));
            }
            if !wrapped {
                joined.push(b'\n');
                at.push((*row, t.len() as u32));
            }
        }
        let tail = index.tail_rows().start;
        let (mut hist, mut screen) = (Vec::new(), Vec::new());
        for p in 0..joined.len().saturating_sub(n.len() - 1) {
            if &joined[p..p + n.len()] == n {
                let found = Match {
                    start: at[p],
                    end: at[p + n.len() - 1],
                };
                if found.start.0 >= tail {
                    screen.push(found)
                } else {
                    hist.push(found)
                }
            }
        }
        let capped = hist.len() > cap;
        let hist = hist.split_off(hist.len().saturating_sub(cap));
        (hist, screen, capped)
    }

    #[test]
    fn overlapping_matches_all_count() {
        let index = history(&[("aaaa", false)]);
        assert_eq!(
            starts(&all(&index, &needle("aa"), 100)),
            vec![(0, 0), (0, 1), (0, 2)]
        );
    }

    #[test]
    fn a_match_across_a_soft_wrap_is_found() {
        let index = history(&[("the fox ju", true), ("mps over", false)]);
        let set = all(&index, &needle("fox jumps"), 100);
        assert_eq!(
            set.iter().copied().collect::<Vec<_>>(),
            vec![Match {
                start: (0, 4),
                end: (1, 2)
            }]
        );
        let index = history(&[("abcdefgh  ", true), ("ij", false)]);
        assert_eq!(
            all(&index, &needle("h  i"), 100).len(),
            1,
            "spaces at the wrap point included"
        );
    }

    #[test]
    fn no_match_crosses_a_hard_line_end() {
        let index = history(&[("the fox", false), ("jumps", false)]);
        assert!(all(&index, &needle("foxjumps"), 100).is_empty());
        assert!(Needle::new("a\nb").is_none());
        assert!(Needle::new("").is_none());
        assert_eq!(all(&index, &needle("FOX"), 100).len(), 1, "A-Z ignore case");
    }

    #[test]
    fn a_match_across_a_chunk_cut_is_found_once() {
        // One 3000-row line of 100 bytes: cut at 256 KiB inside the line.
        let row = "b".repeat(99) + "x";
        let rows: Vec<(&str, bool)> = (0..3000).map(|i| (row.as_str(), i < 2999)).collect();
        let index = history(&rows);
        assert!(index.chunk_count() > 2, "precondition: the line is cut");
        let set = all(&index, &needle("xbbb"), usize::MAX);
        assert_eq!(set.len(), 2999, "one per row seam, each once");
        let (h, s, _) = naive(&index, b"xbbb", usize::MAX);
        assert_eq!(set.iter().copied().collect::<Vec<_>>(), [h, s].concat());
    }

    #[test]
    fn a_match_across_three_chunks_is_found() {
        // One-byte chunks, each cut and continuing into the next.
        let mut index = Index::new(1, 1, 2).with_chunk_limits(1, 1);
        index.append_history(
            0,
            &text(&[("a", true), ("b", true), ("c", true), ("d", false)]),
        );
        index.set_tail(4, &text(&[]));
        assert!(index.chunk_count() >= 4, "precondition: one chunk a row");
        let set = all(&index, &needle("abcd"), 100);
        assert_eq!(
            set.iter().copied().collect::<Vec<_>>(),
            vec![Match {
                start: (0, 0),
                end: (3, 0)
            }]
        );
        assert!(
            all(&index, &needle("abcd "), 100).is_empty(),
            "the line ends after d"
        );
    }

    #[test]
    fn a_match_across_the_history_and_screen_seam_is_found() {
        let mut index = Index::new(1, 5, 2);
        index.append_history(0, &text(&[("hello", true)]));
        index.set_tail(1, &text(&[("world", false), ("x", false)]));
        let set = all(&index, &needle("lowo"), 100);
        assert_eq!(set.history_len(), 1, "it starts in history");
        assert_eq!(set.get(0).map(|m| (m.start, m.end)), Some(((0, 3), (1, 1))));
    }

    #[test]
    fn a_dense_needle_stops_scanning_at_the_cap() {
        let row = "a".repeat(80);
        let rows: Vec<(&str, bool)> = (0..20_000).map(|_| (row.as_str(), false)).collect();
        let index = history(&rows);
        let mut windows = 0;
        let mut out = MatchSet::new(1);
        let _ = scan_all(
            &index,
            &needle("a"),
            10_000,
            &mut |_| {
                windows += 1;
                true
            },
            &mut out,
        );
        assert_eq!(out.history_len(), 10_000);
        assert!(out.capped());
        assert!(
            windows <= 3,
            "about 10k matches fit in one or two 64 KiB windows: {windows}"
        );
        assert_eq!(
            out.get(out.len() - 1).map(|m| m.start.0),
            Some(19_999),
            "the newest kept"
        );
    }

    #[test]
    fn a_huge_single_line_is_scanned_in_windows() {
        let row = "q".repeat(100);
        let rows: Vec<(&str, bool)> = (0..20_000).map(|i| (row.as_str(), i < 19_999)).collect();
        let index = history(&rows);
        let mut windows = 0;
        let mut out = MatchSet::new(1);
        let _ = scan_all(
            &index,
            &needle("zz"),
            10_000,
            &mut |_| {
                windows += 1;
                true
            },
            &mut out,
        );
        assert!(out.is_empty());
        let bytes: usize = (0..index.chunk_count())
            .filter_map(|i| index.chunk(i))
            .map(|c| c.text().len())
            .sum();
        assert!(
            windows >= bytes / WINDOW,
            "one live() call per 64 KiB window: {windows}"
        );
        assert!(index.largest_chunk() <= crate::search::index::CHUNK_MAX + 100);
    }

    #[test]
    fn a_bumped_generation_stops_the_scan_within_one_window() {
        let row = "c".repeat(80);
        let rows: Vec<(&str, bool)> = (0..20_000).map(|_| (row.as_str(), false)).collect();
        let index = history(&rows);
        let mut calls = 0;
        let mut out = MatchSet::new(1);
        let scan = scan_all(
            &index,
            &needle("zz"),
            10_000,
            &mut |_| {
                calls += 1;
                calls < 3
            },
            &mut out,
        );
        assert!(matches!(scan, Scan::Cancelled));
        assert_eq!(calls, 3, "no window is scanned after live() says stop");
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn matches_equal_a_naive_overlapping_search(
            rows in proptest::collection::vec(("[ab ]{0,6}", any::<bool>()), 1..50),
            split in 0usize..50,
            fill in 0usize..50,
            trim in 0u64..10,
            n in "[ab ]{1,4}",
        ) {
            let rows: Vec<(String, bool)> = rows.into_iter().map(|(t, w)| { let w = w && !t.is_empty(); (t, w) }).collect();
            let split = split.min(rows.len());
            let (hist, tail) = rows.split_at(split);
            let fill = fill.min(hist.len());
            let as_text = |r: &[(String, bool)]| tililix_vt::reader::RowText::from_rows(r.iter().map(|(t, w)| (t.as_bytes(), *w)));
            // Newer history appended, older history filled in afterwards.
            let mut index = Index::new(1, 6, 3);
            index.set_tail(hist.len() as u64, &as_text(&[]));
            index.append_history(fill as u64, &as_text(&hist[fill..]));
            index.prepend_history(0, &as_text(&hist[..fill]));
            index.set_tail(hist.len() as u64, &as_text(tail));
            index.trim_front(trim.min(hist.len() as u64));
            let needle = needle(&n);
            for cap in [3usize, usize::MAX] {
                let set = all(&index, &needle, cap);
                let (h, s, capped) = naive(&index, needle.bytes(), cap);
                prop_assert_eq!(set.iter().copied().collect::<Vec<_>>(), [h, s].concat(), "cap {}", cap);
                prop_assert_eq!(set.capped(), capped);
            }
        }

        /// Chunks of a few bytes, cut inside lines so most of them continue,
        /// filled in several slices, with needles longer than a chunk: every
        /// match crosses seams, through `bytes_after`'s walk and the lookback.
        #[test]
        fn matches_across_small_chunks_equal_a_naive_search(
            rows in proptest::collection::vec(("[ab ]{0,3}", 0u8..4), 1..40),
            split in 0usize..40,
            fill in 0usize..40,
            slice in 1usize..6,
            trim in 0u64..8,
            target in 1usize..4,
            extra in 0usize..3,
            n in "[ab ]{1,7}",
        ) {
            // Three in four rows wrap: long lines, so chunks are cut and continue.
            let rows: Vec<(String, bool)> = rows.into_iter().map(|(t, w)| { let w = w > 0 && !t.is_empty(); (t, w) }).collect();
            let split = split.min(rows.len());
            let (hist, tail) = rows.split_at(split);
            let fill = fill.min(hist.len());
            let as_text = |r: &[(String, bool)]| tililix_vt::reader::RowText::from_rows(r.iter().map(|(t, w)| (t.as_bytes(), *w)));
            let mut index = Index::new(1, 6, 3).with_chunk_limits(target, target + extra);
            index.set_tail(hist.len() as u64, &as_text(&[]));
            index.append_history(fill as u64, &as_text(&hist[fill..]));
            // The fill in slices, newest first, each its own chunks.
            let mut end = fill;
            while end > 0 {
                let start = end.saturating_sub(slice);
                index.prepend_history(start as u64, &as_text(&hist[start..end]));
                end = start;
            }
            index.set_tail(hist.len() as u64, &as_text(tail));
            index.trim_front(trim.min(hist.len() as u64));
            let needle = needle(&n);
            for cap in [3usize, usize::MAX] {
                let set = all(&index, &needle, cap);
                let (h, s, capped) = naive(&index, needle.bytes(), cap);
                prop_assert_eq!(set.iter().copied().collect::<Vec<_>>(), [h, s].concat(), "cap {}", cap);
                prop_assert_eq!(set.capped(), capped);
            }
        }

        #[test]
        fn the_cap_keeps_the_newest_history_matches_and_all_screen_matches(
            hist_rows in 1usize..60, screen_rows in 1usize..6, cap in 1usize..40,
        ) {
            let row = "ab".repeat(3);
            let mut index = Index::new(1, 6, 3);
            index.append_history(0, &text(&vec![(row.as_str(), false); hist_rows]));
            index.set_tail(hist_rows as u64, &text(&vec![(row.as_str(), false); screen_rows]));
            let set = all(&index, &needle("ab"), cap);
            prop_assert_eq!(set.history_len(), (hist_rows * 3).min(cap));
            prop_assert_eq!(set.len() - set.history_len(), screen_rows * 3);
            prop_assert_eq!(set.capped(), hist_rows * 3 > cap);
            let (h, _, _) = naive(&index, b"ab", cap);
            prop_assert_eq!(set.iter().take(set.history_len()).copied().collect::<Vec<_>>(), h);
        }
    }

    /// One change to the copy and the `Change` that describes it.
    #[derive(Debug, Clone)]
    enum Step {
        Append(Vec<(String, bool)>),
        /// History appended over the old screen rows, the screen not read
        /// again (a turn cut short after its new rows).
        AppendOnly(Vec<(String, bool)>),
        Fill(Vec<(String, bool)>),
        Screen(Vec<(String, bool)>),
        Trim(u64),
    }

    fn rows_of(chars: &'static str) -> impl Strategy<Value = Vec<(String, bool)>> {
        proptest::collection::vec((chars, any::<bool>()), 0..6).prop_map(|rows| {
            rows.into_iter()
                .map(|(t, w)| {
                    let w = w && !t.is_empty();
                    (t, w)
                })
                .collect()
        })
    }

    fn step_strategy() -> impl Strategy<Value = Step> {
        prop_oneof![
            3 => rows_of("[ab ]{0,5}").prop_map(Step::Append),
            2 => rows_of("[ab ]{0,5}").prop_map(Step::AppendOnly),
            2 => rows_of("[ab ]{0,5}").prop_map(Step::Fill),
            3 => rows_of("[ab ]{0,5}").prop_map(Step::Screen),
            1 => (0u64..4).prop_map(Step::Trim),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn incremental_matching_equals_a_full_rescan(
            steps in proptest::collection::vec(step_strategy(), 1..25),
            n in "[ab ]{1,5}",
            small in any::<bool>(),
        ) {
            let as_text = |r: &[(String, bool)]| tililix_vt::reader::RowText::from_rows(r.iter().map(|(t, w)| (t.as_bytes(), *w)));
            let needle = needle(&n);
            for cap in [usize::MAX, 4] {
                // Small chunks put seams and continuing chunks inside every
                // change, so the lookbacks cross chunks.
                let mut index = Index::new(1, 5, 3);
                if small {
                    index = index.with_chunk_limits(3, 6);
                }
                index.set_tail(1000, &as_text(&[]));
                let mut set = MatchSet::new(1);
                let _ = scan_all(&index, &needle, cap, &mut |_| true, &mut set);
                for step in &steps {
                    let mut change = Change { first_live: index.history_rows().start, ..Change::default() };
                    match step {
                        Step::Append(rows) => {
                            let at = index.history_rows().end;
                            index.append_history(at, &as_text(rows));
                            change.appended = at..index.history_rows().end;
                            let tail: Vec<(String, bool)> = index.rows().filter(|r| r.row >= index.history_rows().end).map(|r| (String::from_utf8_lossy(r.text).into_owned(), r.wrapped)).collect();
                            index.set_tail(index.history_rows().end, &as_text(&tail));
                            change.tail = true;
                        }
                        Step::AppendOnly(rows) => {
                            let at = index.history_rows().end;
                            index.append_history(at, &as_text(rows));
                            change.appended = at..index.history_rows().end;
                        }
                        Step::Fill(rows) => {
                            let start = index.history_rows().start;
                            let k = (rows.len() as u64).min(start);
                            index.prepend_history(start - k, &as_text(&rows[..k as usize]));
                            change.prepended = index.history_rows().start..start;
                        }
                        Step::Screen(rows) => {
                            index.set_tail(index.history_rows().end, &as_text(rows));
                            change.tail = true;
                        }
                        Step::Trim(k) => {
                            let first = index.history_rows().start + k;
                            index.trim_front(first.min(index.history_rows().end));
                            change.first_live = index.history_rows().start;
                        }
                    }
                    scan_update(&index, &needle, cap, &change, &mut set);
                    let mut full = MatchSet::new(1);
                    let _ = scan_all(&index, &needle, cap, &mut |_| true, &mut full);
                    let got: Vec<Match> = set.iter().copied().collect();
                    let want: Vec<Match> = full.iter().copied().collect();
                    if cap == usize::MAX {
                        prop_assert_eq!(got, want);
                    } else {
                        // Capped: the screen matches agree, and the kept history
                        // matches are the newest of the full rescan's.
                        prop_assert_eq!(set.len() - set.history_len(), full.len() - full.history_len());
                        let kept = set.history_len();
                        prop_assert!(kept <= cap);
                        let full_hist: Vec<Match> = full.iter().take(full.history_len()).copied().collect();
                        let set_hist: Vec<Match> = set.iter().take(kept).copied().collect();
                        prop_assert!(full_hist.ends_with(&set_hist) || set.capped(), "kept {:?} full {:?}", set_hist, full_hist);
                    }
                }
            }
        }
    }
}
