//! Pure scrollback-search logic for the find card. No I/O, no time source,
//! no threads, no FFI; every function is total. `index` holds the copy of
//! the pane's text, `matcher` finds matches in it, `matches` holds them and
//! the navigation rules, `sync` plans how the copy follows the terminal,
//! `schedule` holds the time constants, and `view` the find card's rules
//! between the worker's posts and the frame.

pub mod index;
pub mod matcher;
pub mod matches;
pub mod schedule;
pub mod sync;
pub mod view;

use tililix_vt::snapshot::Viewport;

/// Longest query searched for, in bytes.
pub const MAX_QUERY_BYTES: usize = 1024;

/// History matches a search keeps, newest first; past it the scan stops
/// looking further back and the counter shows "+". Screen matches count on
/// top.
pub const HISTORY_CAP: usize = 10_000;

/// Most scrollbar marks drawn; more matches are sampled by index.
pub const MAX_MARKS: usize = 1024;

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

/// The card's counter and whether the box shows the error style:
/// `""` for an empty query, `"0/0"` with nothing found (error once the
/// search is complete), else `"{selected + 1, or 0}/{total}"` with `"+"` when
/// capped. `selected` counts from the newest (0 = newest). Numbers of five
/// digits or more are grouped by three with U+202F ("1/10 214+").
pub fn counter_label(
    query_empty: bool,
    selected: Option<usize>,
    total: usize,
    complete: bool,
    capped: bool,
) -> (String, bool) {
    if query_empty {
        return (String::new(), false);
    }
    if total == 0 {
        return ("0/0".to_owned(), complete);
    }
    let k = selected.map_or(0, |i| i.saturating_add(1));
    let plus = if capped { "+" } else { "" };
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

/// The viewport row to scroll to so a match spanning absolute rows
/// `span_rows` shows its start a third of the way down; `None` when the span
/// is already fully visible. Clamped to `[0, total − len]`, so the start is
/// visible afterwards (for a start inside the scrollback). Rows are screen
/// rows (the scrollbar offset's space).
pub fn scroll_target(span_rows: (usize, usize), view: Viewport) -> Option<u64> {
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

/// Indices of a match list to mark: all of them up to `max`, else `max`
/// evenly spaced ones including the first and the last. Strictly increasing.
pub fn mark_picks(total: usize, max: usize) -> Vec<usize> {
    if total <= max {
        return (0..total).collect();
    }
    match max {
        0 => Vec::new(),
        1 => vec![0],
        _ => (0..max)
            .map(|i| ((i as u128 * (total - 1) as u128) / (max - 1) as u128) as usize)
            .collect(),
    }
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
    fn counter_label_states() {
        assert_eq!(
            counter_label(true, None, 5, true, false),
            (String::new(), false)
        );
        assert_eq!(
            counter_label(false, None, 0, false, false),
            ("0/0".to_owned(), false)
        );
        assert_eq!(
            counter_label(false, None, 0, true, false),
            ("0/0".to_owned(), true),
            "red once complete"
        );
        assert_eq!(
            counter_label(false, Some(2), 120, false, false),
            ("3/120".to_owned(), false)
        );
        assert_eq!(
            counter_label(false, None, 120, true, false),
            ("0/120".to_owned(), false)
        );
        assert_eq!(
            counter_label(false, Some(0), 9_999, true, true),
            ("1/9999+".to_owned(), false)
        );
    }

    #[test]
    fn counter_label_groups_thousands_with_a_narrow_space() {
        assert_eq!(
            counter_label(false, Some(0), 10_214, true, true).0,
            "1/10\u{202F}214+"
        );
        assert_eq!(
            counter_label(false, Some(12_344), 1_234_567, false, false).0,
            "12\u{202F}345/1\u{202F}234\u{202F}567"
        );
    }

    use tililix_vt::snapshot::Viewport;

    #[test]
    fn scroll_target_none_when_fully_visible() {
        let view = Viewport {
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
                Viewport {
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
            let view = Viewport { total, offset, len };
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
        let view = Viewport {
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
        assert_eq!(MAX_MARKS, 1024);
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

        #[test]
        fn mark_picks_keep_ends_and_never_exceed_max(total in 0usize..20_000, max in 0usize..2_000) {
            let picks = mark_picks(total, max);
            prop_assert_eq!(picks.len(), total.min(max));
            prop_assert!(picks.windows(2).all(|w| w[0] < w[1]), "strictly increasing");
            prop_assert!(picks.iter().all(|&i| i < total));
            if !picks.is_empty() {
                prop_assert_eq!(picks[0], 0);
            }
            if picks.len() >= 2 {
                prop_assert_eq!(picks[picks.len() - 1], total - 1);
            }
        }
    }

    #[test]
    fn counter_label_groups_six_digit_numbers_without_a_leading_space() {
        let label = counter_label(false, Some(123_455), 205_000, true, false).0;
        assert_eq!(label, "123\u{202F}456/205\u{202F}000");
    }

    // Kills the deleted `0` and `1` arms: fewer than two marks need no spacing.
    #[test]
    fn mark_picks_with_room_for_zero_or_one_mark() {
        assert_eq!(mark_picks(5, 0), Vec::<usize>::new());
        assert_eq!(mark_picks(5, 1), vec![0]);
    }

    // Kills `total_rows - 1` → `+ 1` / `/ 1`: a row past the end marks the last row.
    #[test]
    fn mark_buckets_clamps_a_row_past_the_end_to_the_last_row() {
        assert_eq!(mark_buckets(&[5], 2, 100), vec![50]);
        assert_eq!(mark_buckets(&[2], 2, 100), vec![50]);
    }
}
