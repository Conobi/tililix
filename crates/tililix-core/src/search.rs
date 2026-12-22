//! Pure scrollback-search logic for the find card. No I/O, no time source,
//! no threads, no FFI; every function is total. `store` holds the copy of
//! the pane's text as logical lines, `matcher` finds matches in it, `matches`
//! holds them and the navigation rules, `sync` plans how the copy follows the
//! terminal, `progress` and `schedule` hold the build's state and time
//! constants, and `select` the selected match's rules between the
//! maintainer's posts and the frame.

pub mod matcher;
pub mod matches;
pub mod progress;
pub mod schedule;
pub mod select;
pub mod store;
pub mod sync;
#[cfg(test)]
mod testing;

/// Longest needle the scan can be asked for: 256 chars of 4 bytes. Sizes the
/// seam window kept between chunks.
pub const MAX_NEEDLE_BYTES: usize = 256 * 4;

/// Longest query searched for, in bytes.
pub const MAX_QUERY_BYTES: usize = 1024;

/// History matches a search keeps, newest first; past it the scan stops
/// looking further back and the counter shows "+". Screen matches count on
/// top.
pub const HISTORY_CAP: usize = 10_000;

/// The query as searched for: its first line, each tab as one space,
/// every other control character (C0, DEL, C1) removed, cut to
/// [`MAX_QUERY_BYTES`] on a char boundary. Idempotent. The entry's own text is
/// never rewritten with it.
pub fn normalize_query(raw: &str) -> String {
    let line = raw.split(['\r', '\n']).next().unwrap_or_default();
    let mut out = String::with_capacity(line.len().min(MAX_QUERY_BYTES));
    for c in line.chars() {
        let c = if c == '\t' { ' ' } else { c };
        if c.is_control() {
            continue;
        }
        if out.len() + c.len_utf8() > MAX_QUERY_BYTES {
            break;
        }
        out.push(c);
    }
    out
}

/// What the find card shows for a search in a given state.
#[derive(Debug, PartialEq, Eq)]
pub struct CardState {
    /// The counter's text, `""` while nothing is claimed.
    pub label: String,
    /// The entry shows its error style: the search finished and found nothing.
    pub error: bool,
    /// What screen readers get for the counter.
    pub words: CounterWords,
    /// The busy spinner.
    pub spinner: Spinner,
}

/// The counter's meaning in words, for the UI to translate.
#[derive(Debug, PartialEq, Eq)]
pub enum CounterWords {
    /// Nothing is said: no query, or a search still building with nothing
    /// found ("no matches" would claim a history nobody searched yet).
    Silent,
    NoMatches,
    /// "`k` of `n` matches"; `k` is 0 when none is selected, `capped` says
    /// the search stopped counting at a limit.
    Of {
        k: usize,
        n: usize,
        capped: bool,
    },
}

/// The busy spinner's state.
#[derive(Debug, PartialEq, Eq)]
pub enum Spinner {
    Hidden,
    /// Building, but not for [`progress::SPINNER_DELAY`] yet: a quick answer
    /// never flashes it. Shows after this long.
    After(std::time::Duration),
    /// Shows, worded with the share of the history searched when known.
    Shown(Option<u32>),
}

/// The card's state for a query (`query_empty`, and the `needle_len` it is
/// searched as: past [`MAX_NEEDLE_BYTES`] nothing is searched, so the card
/// stays as quiet as for an empty query), the current match (`selected`
/// counts from 0), the set (`total` matches, `capped`), the search's
/// `progress` and how long it has been building (`building_for`).
///
/// The counter is `""` for an empty query, and while the search is still
/// building with nothing found (only the spinner shows). `"0/0"` with the
/// error style only when the search is complete and found nothing. A `"+"`
/// ends the number only for the cap or when the search cannot complete
/// (memory ceiling, a given-up chunk, search off); being incomplete never
/// adds one.
pub fn card_state(
    query_empty: bool,
    needle_len: usize,
    selected: Option<usize>,
    total: usize,
    capped: bool,
    progress: &progress::Progress,
    building_for: std::time::Duration,
) -> CardState {
    let query_empty = query_empty || needle_len > MAX_NEEDLE_BYTES;
    let building = matches!(progress, progress::Progress::Building { .. });
    let (label, error) = progress_counter_label(query_empty, selected, total, progress, capped);
    let words = match (query_empty, total) {
        (true, _) => CounterWords::Silent,
        (false, 0) if building => CounterWords::Silent,
        (false, 0) => CounterWords::NoMatches,
        (false, n) => CounterWords::Of {
            k: selected.map_or(0, |i| i + 1),
            n,
            capped,
        },
    };
    let spinner = match (building && !query_empty, building_for) {
        (false, _) => Spinner::Hidden,
        (true, waited) if waited < progress::SPINNER_DELAY => {
            Spinner::After(progress::SPINNER_DELAY - waited)
        }
        (true, _) => Spinner::Shown(progress.percent()),
    };
    CardState {
        label,
        error,
        words,
        spinner,
    }
}

/// The counter's text and whether the box shows the error style: see
/// [`card_state`].
fn progress_counter_label(
    query_empty: bool,
    selected: Option<usize>,
    total: usize,
    progress: &progress::Progress,
    capped: bool,
) -> (String, bool) {
    use progress::Progress;
    if query_empty || (total == 0 && matches!(progress, Progress::Building { .. })) {
        return (String::new(), false);
    }
    let cannot = matches!(progress, Progress::CannotComplete(_));
    let plus = if capped || cannot { "+" } else { "" };
    if total == 0 {
        let error = matches!(progress, Progress::Complete);
        return (format!("0/0{plus}"), error);
    }
    let k = selected.map_or(0, |i| i.saturating_add(1));
    (format!("{}/{}{plus}", grouped(k), grouped(total)), false)
}

/// `n` in decimal, grouped by three with a narrow no-break space from five digits.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    if digits.len() < 5 {
        return digits;
    }
    let mut out = String::with_capacity(digits.len() * 2);
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{202F}');
        }
        out.push(d);
    }
    out
}

/// The numbers of a scrollbar: all rows, the first visible row, the rows shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewNumbers {
    /// Rows of the whole history and the grid.
    pub total: u64,
    /// Rows above the first visible one.
    pub offset: u64,
    /// Rows in the window.
    pub len: u64,
}

/// The viewport row to scroll to so a match spanning absolute rows
/// `span_rows` shows its start a third of the way down; `None` when the span
/// is already fully visible. Clamped to `[0, total − len]`, so the start is
/// visible afterwards (for a start inside the scrollback). Rows are screen
/// rows (the scrollbar offset's space).
pub fn scroll_target(span_rows: (usize, usize), view: ViewNumbers) -> Option<u64> {
    let start = u64::try_from(span_rows.0).unwrap_or(u64::MAX);
    let end = u64::try_from(span_rows.1).unwrap_or(u64::MAX);
    if view.len == 0 {
        return None;
    }
    if start >= view.offset && end < view.offset.saturating_add(view.len) {
        return None;
    }
    let highest = view.total.saturating_sub(view.len);
    Some(start.saturating_sub(view.len / 3).min(highest))
}

/// The pane corner the find card sits in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Corner {
    TopStart,
    #[default]
    TopEnd,
    BottomStart,
    BottomEnd,
}

/// The quadrant of a `pane_size` pane holding `card_centre` (x from the start
/// edge); ties, and NaN, go to top and end.
// NaN must go to top and end, which the negated comparisons give.
#[allow(clippy::neg_cmp_op_on_partial_ord)]
pub fn snap_corner(card_centre: (f64, f64), pane_size: (f64, f64)) -> Corner {
    let end = !(card_centre.0 < pane_size.0 / 2.0);
    let top = !(card_centre.1 > pane_size.1 / 2.0);
    match (top, end) {
        (true, true) => Corner::TopEnd,
        (true, false) => Corner::TopStart,
        (false, true) => Corner::BottomEnd,
        (false, false) => Corner::BottomStart,
    }
}

/// What a frame saw of the terminal, which the marks strip follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkView {
    /// Rows removed from the top for good.
    pub pruned: u64,
    /// Rows of the scrollback and the screen.
    pub total: u64,
    /// Rows the view shows.
    pub len: u64,
    /// The terminal's layout generation: rows move when it changes.
    pub layout: u64,
}

/// The screen rows of the marks at absolute rows `abs`, computed for layout
/// `marks_layout`: less the pruned rows, so a prune shifts them without a
/// recompute. Marks of another layout than the view's are empty: a resize or
/// reflow moved their rows.
pub fn marks_on_screen(abs: &[u64], marks_layout: u64, view: MarkView) -> Vec<usize> {
    if marks_layout != view.layout {
        return Vec::new();
    }
    abs.iter()
        .filter_map(|&row| usize::try_from(row.checked_sub(view.pruned)?).ok())
        .filter(|&row| (row as u64) < view.total)
        .collect()
}

/// Pixel rows of a `track_px` scrollbar track for absolute `rows` of a
/// `total_rows` scrollback, sorted and unique.
pub fn mark_buckets(rows: &[usize], total_rows: usize, track_px: u32) -> Vec<u32> {
    if total_rows == 0 || track_px == 0 {
        return Vec::new();
    }
    let mut px: Vec<u32> = rows
        .iter()
        .map(|&row| {
            let row = row.min(total_rows - 1) as u128;
            let y = row * u128::from(track_px) / total_rows as u128;
            u32::try_from(y).unwrap_or(u32::MAX).min(track_px - 1)
        })
        .collect();
    px.sort_unstable();
    px.dedup();
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    use progress::{Progress, Why};

    const BUILDING: Progress = Progress::Building {
        scanned: 1,
        backlog: 10,
    };

    fn card(total: usize, progress: &Progress, building_for_ms: u64) -> CardState {
        let waited = std::time::Duration::from_millis(building_for_ms);
        card_state(
            false,
            1,
            (total > 0).then_some(0),
            total,
            false,
            progress,
            waited,
        )
    }

    #[test]
    fn while_building_with_no_match_only_the_spinner_shows() {
        let quick = card(0, &BUILDING, 150);
        assert_eq!((quick.label.as_str(), quick.error), ("", false));
        assert_eq!(
            quick.words,
            CounterWords::Silent,
            "no claim about unsearched history"
        );
        assert_eq!(
            quick.spinner,
            Spinner::After(std::time::Duration::from_millis(50)),
            "not yet: a quick answer never flashes it"
        );
        assert_eq!(card(0, &BUILDING, 250).spinner, Spinner::Shown(Some(10)));
        assert_eq!(
            card(
                0,
                &Progress::Building {
                    scanned: 0,
                    backlog: 0
                },
                250
            )
            .spinner,
            Spinner::Shown(None),
            "no numbers yet"
        );
        assert_eq!(
            card(0, &BUILDING, 0).spinner,
            Spinner::After(progress::SPINNER_DELAY)
        );
    }

    #[test]
    fn matches_found_while_building_show_a_count_and_keep_the_spinner() {
        let found = card(1, &BUILDING, 250);
        assert_eq!(
            found.label, "1/1",
            "no plus: building is not incomplete for good"
        );
        assert_eq!(
            found.words,
            CounterWords::Of {
                k: 1,
                n: 1,
                capped: false
            }
        );
        assert_eq!(found.spinner, Spinner::Shown(Some(10)));
    }

    #[test]
    fn zero_zero_and_error_only_when_complete() {
        let done = card(0, &Progress::Complete, 999);
        assert_eq!((done.label.as_str(), done.error), ("0/0", true));
        assert_eq!(done.words, CounterWords::NoMatches);
        assert_eq!(done.spinner, Spinner::Hidden);
        let waiting = card(0, &BUILDING, 999);
        assert!(waiting.label.is_empty() && !waiting.error);
    }

    #[test]
    fn a_search_that_cannot_complete_drops_the_spinner_and_adds_a_plus() {
        let state = card(1, &Progress::CannotComplete(Why::CeilingStopped), 999);
        assert_eq!(state.label, "1/1+");
        assert_eq!(state.spinner, Spinner::Hidden);
    }

    #[test]
    fn an_empty_query_says_and_shows_nothing() {
        let idle = card_state(true, 0, None, 0, false, &BUILDING, std::time::Duration::MAX);
        assert_eq!(idle.label, "");
        assert_eq!(
            (idle.words, idle.spinner),
            (CounterWords::Silent, Spinner::Hidden)
        );
    }

    #[test]
    fn a_needle_too_long_to_search_shows_no_counter_and_no_error() {
        let long = card_state(
            false,
            MAX_NEEDLE_BYTES + 1,
            None,
            0,
            false,
            &Progress::Complete,
            std::time::Duration::ZERO,
        );
        assert_eq!((long.label.as_str(), long.error), ("", false));
        assert_eq!(
            (long.words, long.spinner),
            (CounterWords::Silent, Spinner::Hidden)
        );
    }

    #[test]
    fn the_words_follow_the_cap_and_the_selection() {
        let capped = card_state(
            false,
            1,
            Some(2),
            120,
            true,
            &Progress::Complete,
            std::time::Duration::ZERO,
        );
        assert_eq!(
            capped.words,
            CounterWords::Of {
                k: 3,
                n: 120,
                capped: true
            }
        );
        let none = card_state(
            false,
            1,
            None,
            120,
            false,
            &Progress::Complete,
            std::time::Duration::ZERO,
        );
        assert_eq!(
            none.words,
            CounterWords::Of {
                k: 0,
                n: 120,
                capped: false
            }
        );
    }

    fn view(pruned: u64, total: u64) -> MarkView {
        MarkView {
            pruned,
            total,
            len: 24,
            layout: 7,
        }
    }

    #[test]
    fn marks_sit_on_absolute_rows_so_a_prune_shifts_them() {
        let abs = [100, 200, 300];
        assert_eq!(marks_on_screen(&abs, 7, view(0, 1_000)), [100, 200, 300]);
        assert_eq!(marks_on_screen(&abs, 7, view(40, 960)), [60, 160, 260]);
        assert_eq!(marks_on_screen(&abs, 7, view(150, 850)), [50, 150]);
        assert_eq!(
            marks_on_screen(&abs, 7, view(0, 250)),
            [100, 200],
            "past the end"
        );
    }

    #[test]
    fn marks_of_a_replaced_layout_are_hidden() {
        assert!(marks_on_screen(&[100, 200], 6, view(0, 1_000)).is_empty());
    }

    #[test]
    fn counter_label_never_shows_0_0_while_building() {
        let building = Progress::Building {
            scanned: 3,
            backlog: 10,
        };
        assert_eq!(
            progress_counter_label(false, None, 0, &building, false),
            (String::new(), false),
            "only the spinner shows"
        );
        assert_eq!(
            progress_counter_label(false, Some(2), 120, &building, false),
            ("3/120".to_owned(), false),
            "matches show, with no \"+\" for being incomplete"
        );
        assert_eq!(
            progress_counter_label(false, None, 0, &Progress::Complete, false),
            ("0/0".to_owned(), true),
            "0/0 and the error style only once complete"
        );
        assert_eq!(
            progress_counter_label(true, None, 0, &building, false).0,
            ""
        );
    }

    #[test]
    fn counter_label_plus_only_for_cap_ceiling_cannot_complete() {
        let building = Progress::Building {
            scanned: 3,
            backlog: 10,
        };
        assert_eq!(
            progress_counter_label(false, Some(0), 9_999, &Progress::Complete, true).0,
            "1/9999+"
        );
        assert_eq!(
            progress_counter_label(false, Some(1), 12, &Progress::Complete, false).0,
            "2/12"
        );
        for why in [
            Why::CeilingStopped,
            Why::ChunkGivenUp,
            Why::LineCut,
            Why::MaintainerDisabled,
        ] {
            let state = Progress::CannotComplete(why);
            assert_eq!(
                progress_counter_label(false, Some(1), 12, &state, false).0,
                "2/12+"
            );
            assert_eq!(
                progress_counter_label(false, None, 0, &state, false),
                ("0/0+".to_owned(), false),
                "never the error style when matches may be missing"
            );
        }
        assert_eq!(
            progress_counter_label(false, Some(1), 12, &building, true).0,
            "2/12+"
        );
    }
    use proptest::prelude::*;

    #[test]
    fn normalize_keeps_first_line_only() {
        assert_eq!(normalize_query("first\nsecond"), "first");
        assert_eq!(normalize_query("first\r\nsecond"), "first");
        assert_eq!(normalize_query("\nsecond"), "");
    }

    #[test]
    fn normalize_maps_tab_to_space_and_strips_controls() {
        assert_eq!(normalize_query("a\tb"), "a b");
        assert_eq!(
            normalize_query("a\u{1b}[31mb\u{7f}c\u{85}d\u{0}"),
            "a[31mbcd"
        );
    }

    #[test]
    fn normalize_caps_at_1024_bytes_on_a_char_boundary() {
        let even = normalize_query(&"é".repeat(600));
        assert_eq!(even.len(), 1024);
        assert!(even.chars().all(|c| c == 'é'));
        assert_eq!(
            normalize_query(&format!("a{}", "é".repeat(600))).len(),
            1023
        );
    }

    /// Text rich in what the normaliser removes or cuts.
    fn raw_query() -> impl Strategy<Value = String> {
        prop_oneof![
            any::<String>(),
            proptest::collection::vec(
                prop_oneof![
                    Just('\t'),
                    Just('\r'),
                    Just('\n'),
                    Just('\u{1b}'),
                    Just('\u{7f}'),
                    Just('\u{85}'),
                    Just('a'),
                    Just('é'),
                    Just('中'),
                    Just('😀'),
                ],
                0..1200,
            )
            .prop_map(|chars| chars.into_iter().collect()),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn normalize_is_idempotent(raw in raw_query()) {
            let once = normalize_query(&raw);
            prop_assert!(once.len() <= MAX_QUERY_BYTES);
            prop_assert!(!once.chars().any(char::is_control), "{:?}", once);
            prop_assert_eq!(normalize_query(&once), once.clone());
        }
    }

    #[test]
    fn counts_group_thousands_with_a_narrow_space() {
        assert_eq!(
            progress_counter_label(false, Some(0), 10_214, &Progress::Complete, true).0,
            "1/10\u{202F}214+"
        );
        assert_eq!(
            progress_counter_label(false, Some(12_344), 1_234_567, &Progress::Complete, false).0,
            "12\u{202F}345/1\u{202F}234\u{202F}567"
        );
    }

    #[test]
    fn scroll_target_none_when_fully_visible() {
        let view = ViewNumbers {
            total: 100,
            offset: 40,
            len: 30,
        };
        assert_eq!(scroll_target((40, 69), view), None);
        assert_eq!(scroll_target((50, 50), view), None);
        assert_eq!(
            scroll_target((39, 41), view),
            Some(29),
            "a start above the view"
        );
        assert_eq!(
            scroll_target((60, 75), view),
            Some(50),
            "an end below the view"
        );
        assert_eq!(
            scroll_target(
                (99, 99),
                ViewNumbers {
                    total: 100,
                    offset: 0,
                    len: 30
                }
            ),
            Some(70),
            "clamped"
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn scroll_target_places_start_a_third_down_and_clamps(
            total in 1u64..500, len in 1u64..60, offset in 0u64..500, start in 0u64..500, extent in 0u64..80,
        ) {
            let len = len.min(total);
            let offset = offset % (total - len + 1);
            let start = start % total;
            let end = start + extent;
            let view = ViewNumbers { total, offset, len };
            match scroll_target((start as usize, end as usize), view) {
                None => prop_assert!(start >= offset && end < offset + len),
                Some(row) => {
                    prop_assert!(row <= total - len);
                    prop_assert!(row <= start && start < row + len, "start {} not visible from {}", start, row);
                    prop_assert_eq!(row, start.saturating_sub(len / 3).min(total - len));
                }
            }
        }
    }

    #[test]
    fn scroll_target_scrolls_for_an_end_one_row_below_the_view() {
        let view = ViewNumbers {
            total: 100,
            offset: 40,
            len: 30,
        };
        assert_eq!(scroll_target((40, 69), view), None, "the last visible row");
        assert_eq!(scroll_target((40, 70), view), Some(30), "one row below");
    }

    #[test]
    fn snap_corner_ties_go_to_top_and_end() {
        let pane = (100.0, 100.0);
        assert_eq!(snap_corner((50.0, 50.0), pane), Corner::TopEnd);
        assert_eq!(snap_corner((10.0, 90.0), pane), Corner::BottomStart);
        assert_eq!(snap_corner((f64::NAN, f64::NAN), pane), Corner::TopEnd);
        assert_eq!(Corner::default(), Corner::TopEnd);
    }

    #[test]
    fn mark_buckets_are_sorted_unique_pixel_rows() {
        assert_eq!(
            mark_buckets(&[99, 0, 1, 50, 99, 500], 100, 10),
            vec![0, 5, 9]
        );
        assert!(mark_buckets(&[1, 2], 0, 10).is_empty());
        assert!(mark_buckets(&[1, 2], 10, 0).is_empty());
        assert_eq!(HISTORY_CAP, 10_000);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn snap_corner_picks_the_quadrant(x in 0.0f64..200.0, y in 0.0f64..200.0, w in 1.0f64..200.0, h in 1.0f64..200.0) {
            let corner = snap_corner((x, y), (w, h));
            let end = x >= w / 2.0;
            let top = y <= h / 2.0;
            let want = match (top, end) {
                (true, true) => Corner::TopEnd,
                (true, false) => Corner::TopStart,
                (false, true) => Corner::BottomEnd,
                (false, false) => Corner::BottomStart,
            };
            prop_assert_eq!(corner, want);
        }
    }

    #[test]
    fn counts_group_six_digit_numbers_without_a_leading_space() {
        let label =
            progress_counter_label(false, Some(123_455), 205_000, &Progress::Complete, false).0;
        assert_eq!(label, "123\u{202F}456/205\u{202F}000");
    }

    // Kills `total_rows - 1` → `+ 1` / `/ 1`: a row past the end marks the last row.
    #[test]
    fn mark_buckets_clamps_a_row_past_the_end_to_the_last_row() {
        assert_eq!(mark_buckets(&[5], 2, 100), vec![50]);
        assert_eq!(mark_buckets(&[2], 2, 100), vec![50]);
    }
}
