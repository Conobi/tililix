//! `clusters` against the reference printer, over random texts: the printer replays and the
//! iterator streams, so equality checks that the two paths of the same rule agree.

use proptest::prelude::*;
use tililix_engine::unicode::{
    clusters, is_lone_narrow, is_simple_width, str_width, ClusterLimits, WidthMode,
};

#[path = "support/mini_printer.rs"]
mod mini_printer;
use mini_printer::{print, Printer, Stored, ALPHABET};

const STORAGE: ClusterLimits = ClusterLimits {
    max_scalars: 65,
    max_bytes: 260,
};

fn alphabet_text() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(ALPHABET.to_vec()), 0..40)
        .prop_map(|cps| cps.into_iter().filter_map(char::from_u32).collect())
}

fn simple_text() -> impl Strategy<Value = String> {
    let simple: Vec<char> = (' '..='~').chain('\u{A0}'..='\u{FF}').collect();
    prop::collection::vec(prop::sample::select(simple), 0..60).prop_map(|c| c.into_iter().collect())
}

fn any_text() -> impl Strategy<Value = String> {
    prop::collection::vec(any::<char>(), 0..40).prop_map(|chars| chars.into_iter().collect())
}

// proptest's `prop_oneof!` expands to `std::sync::Arc`, which the engine lint list bans.
#[allow(clippy::disallowed_types)]
fn any_mode() -> impl Strategy<Value = WidthMode> {
    prop_oneof![Just(WidthMode::Grapheme), Just(WidthMode::Legacy)]
}

/// Storage's caps, or small ones so the cap paths run on short texts.
// proptest's `prop_oneof!` expands to `std::sync::Arc`, which the engine lint list bans.
#[allow(clippy::disallowed_types)]
fn any_limits() -> impl Strategy<Value = ClusterLimits> {
    prop_oneof![
        Just(STORAGE),
        (1_usize..6, 4_usize..24).prop_map(|(max_scalars, max_bytes)| ClusterLimits {
            max_scalars,
            max_bytes
        }),
    ]
}

fn is_subsequence(needle: &[u32], haystack: &[u32]) -> bool {
    let mut rest = haystack.iter();
    needle.iter().all(|n| rest.any(|h| h == n))
}

fn cell_text(cell: &Stored) -> String {
    cell.scalars
        .iter()
        .filter_map(|&s| char::from_u32(s))
        .collect()
}

fn assert_matches_printer(text: &str, mode: WidthMode, limits: ClusterLimits) {
    let cells = print(text, mode, limits);
    let got: Vec<(&str, u8)> = clusters(text, mode, limits).collect();
    assert_eq!(got.len(), cells.len(), "{text:?} {mode:?} {limits:?}");
    for ((slice, width), cell) in got.iter().zip(&cells) {
        assert_eq!(*slice, &text[cell.span.0..cell.span.1], "{text:?} {mode:?}");
        assert_eq!(*width, cell.width, "{text:?} {mode:?}");
        let spanned: Vec<u32> = slice.chars().map(u32::from).collect();
        assert_eq!(spanned.first(), cell.scalars.first());
        assert_eq!(spanned.last(), cell.scalars.last());
        assert!(
            is_subsequence(&cell.scalars, &spanned),
            "the stored scalars are the span's minus the dropped"
        );
    }
}

fn assert_stable(text: &str, mode: WidthMode, limits: ClusterLimits) {
    let cells = print(text, mode, limits);
    let stored: String = cells.iter().map(cell_text).collect();
    let again = print(&stored, mode, limits);
    let key = |cells: &[Stored]| {
        cells
            .iter()
            .map(|c| (c.scalars.clone(), c.width))
            .collect::<Vec<_>>()
    };
    assert_eq!(key(&again), key(&cells), "{text:?} {mode:?} {limits:?}");
    let slices: Vec<&str> = clusters(&stored, mode, limits)
        .map(|(slice, _)| slice)
        .collect();
    let expected: Vec<String> = cells.iter().map(cell_text).collect();
    assert_eq!(slices, expected, "{text:?} {mode:?} {limits:?}");
}

fn assert_invariants(text: &str, mode: WidthMode, limits: ClusterLimits) {
    let base = text.as_ptr() as usize;
    let mut end_of_previous = 0;
    for (slice, width) in clusters(text, mode, limits) {
        let offset = (slice.as_ptr() as usize) - base;
        assert!(
            offset >= end_of_previous,
            "slices are in order and do not overlap"
        );
        assert_eq!(
            text.get(offset..offset + slice.len()),
            Some(slice),
            "a subslice of the text"
        );
        end_of_previous = offset + slice.len();
        assert!(matches!(width, 1 | 2), "{slice:?} has width {width}");
        // Under storage's caps a scalar dropped for size is always trailing (65 scalars
        // reach 260 bytes), so every slice is a stored cluster and `str_width` agrees.
        if limits == STORAGE {
            assert_eq!(
                str_width(slice, mode),
                width,
                "str_width of the slice {slice:?} {mode:?}"
            );
        }
    }
    // The caps bound the stored scalars (a span may also hold dropped ones inside).
    for cell in print(text, mode, limits) {
        let bytes: usize = cell
            .scalars
            .iter()
            .map(|&s| char::from_u32(s).map_or(4, char::len_utf8))
            .sum();
        assert!(cell.scalars.len() <= limits.max_scalars.max(1), "{cell:?}");
        assert!(bytes <= limits.max_bytes.max(4), "{cell:?}");
    }
}

/// Every scalar that `is_lone_narrow` accepts is one cell and joins nothing: beside each of a spread
/// of lone neighbours, on either side, in both modes, it stays its own one-cell cluster.
#[test]
fn every_lone_narrow_scalar_joins_nothing() {
    let neighbours = [
        'a',
        ' ',
        '\u{A0}',
        '\u{FF}',
        '\u{23CE}',
        '\u{3A9}',
        '\u{2500}',
        '\u{1D11E}',
    ];
    for c in (0..=0x10_FFFF_u32)
        .filter_map(char::from_u32)
        .filter(|&c| is_lone_narrow(c))
    {
        for n in neighbours {
            for text in [format!("{c}{n}"), format!("{n}{c}"), format!("{c}{c}")] {
                for mode in [WidthMode::Grapheme, WidthMode::Legacy] {
                    let got: Vec<(&str, u8)> = clusters(&text, mode, STORAGE).collect();
                    assert_eq!(got.len(), 2, "{text:?} {mode:?}");
                    assert!(got.iter().all(|&(_, w)| w == 1), "{text:?} {mode:?}");
                }
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(10_000))]

    #[test]
    fn clusters_equal_the_printed_cells(text in alphabet_text(), mode in any_mode(), limits in any_limits()) {
        assert_matches_printer(&text, mode, limits);
    }

    #[test]
    fn clusters_equal_the_printed_cells_for_any_text(text in any_text(), mode in any_mode()) {
        assert_matches_printer(&text, mode, STORAGE);
    }

    #[test]
    fn reparsing_the_stored_text_is_the_identity(text in alphabet_text(), mode in any_mode(), limits in any_limits()) {
        assert_stable(&text, mode, limits);
    }

    #[test]
    fn clusters_are_ordered_capped_and_measured_by_str_width(text in any_text(), alpha in alphabet_text(), mode in any_mode(), limits in any_limits()) {
        assert_invariants(&text, mode, limits);
        assert_invariants(&alpha, mode, limits);
    }

    #[test]
    fn simple_text_is_one_cell_per_scalar_in_both_modes(text in simple_text()) {
        prop_assert!(is_simple_width(&text));
        for mode in [WidthMode::Grapheme, WidthMode::Legacy] {
            let got: Vec<(&str, u8)> = clusters(&text, mode, STORAGE).collect();
            prop_assert_eq!(got.len(), text.chars().count());
            prop_assert!(got.iter().all(|&(_, w)| w == 1));
            let joined: String = got.iter().map(|&(s, _)| s).collect();
            prop_assert_eq!(joined, text.clone());
        }
    }

    #[test]
    fn lone_narrow_text_is_one_cell_per_scalar_in_both_modes(
        scalars in proptest::collection::vec(any::<char>(), 0..24),
    ) {
        let text: String = scalars.into_iter().filter(|&c| is_lone_narrow(c)).collect();
        prop_assert!(is_simple_width(&text));
        for mode in [WidthMode::Grapheme, WidthMode::Legacy] {
            let got: Vec<(&str, u8)> = clusters(&text, mode, STORAGE).collect();
            prop_assert_eq!(got.len(), text.chars().count(), "{:?}", text);
            prop_assert!(got.iter().all(|&(_, w)| w == 1), "{:?}", text);
        }
    }

    #[test]
    fn a_split_between_feeds_changes_nothing(text in alphabet_text(), cut in 0_usize..41, mode in any_mode(), limits in any_limits()) {
        let at = text.char_indices().map(|(i, _)| i).nth(cut).unwrap_or(text.len());
        let mut split = Printer::new(mode, limits);
        split.feed(&text[..at]);
        split.feed(&text[at..]);
        prop_assert_eq!(split.cells(), &print(&text, mode, limits)[..]);
    }
}
