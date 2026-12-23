//! The text layer: widths and cluster boundaries of whole strings, by the printer's rules.

use std::hint::black_box;
use std::time::{Duration, Instant};

use tililix_engine::unicode::{
    clusters, is_simple_width, legacy_attaches, str_width, ClusterLimits, WidthMode,
};

const STORAGE: ClusterLimits = ClusterLimits {
    max_scalars: 65,
    max_bytes: 260,
};
const G: WidthMode = WidthMode::Grapheme;
const L: WidthMode = WidthMode::Legacy;

fn cl(text: &str, mode: WidthMode) -> Vec<(&str, u8)> {
    clusters(text, mode, STORAGE).collect()
}

#[test]
fn clusters_on_empty_text_yield_nothing() {
    assert!(cl("", G).is_empty());
    assert!(cl("", L).is_empty());
}

#[test]
fn ascii_and_latin_1_text_is_one_cluster_per_scalar_in_both_modes() {
    let expected = [("a", 1), ("b", 1), ("c", 1), (" ", 1), ("é", 1)];
    assert_eq!(cl("abc é", G), expected);
    assert_eq!(cl("abc é", L), expected);
}

#[test]
fn grapheme_mode_joins_marks_emoji_sequences_and_conjuncts() {
    assert_eq!(cl("e\u{301}x", G), [("e\u{301}", 1), ("x", 1)]);
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    assert_eq!(cl(family, G), [(family, 2)]);
    assert_eq!(
        cl("\u{1F1EB}\u{1F1F7}\u{1F1E9}\u{1F1EA}", G),
        [("\u{1F1EB}\u{1F1F7}", 2), ("\u{1F1E9}\u{1F1EA}", 2)]
    );
    assert_eq!(
        cl("#\u{FE0F}\u{20E3}", G),
        [("#\u{FE0F}\u{20E3}", 2)],
        "a keycap"
    );
    assert_eq!(cl("\u{2764}\u{FE0F}", G), [("\u{2764}\u{FE0F}", 2)]);
    assert_eq!(cl("\u{2764}\u{FE0E}", G), [("\u{2764}\u{FE0E}", 1)]);
    assert_eq!(
        cl("\u{1100}\u{1161}\u{11A8}", G),
        [("\u{1100}\u{1161}\u{11A8}", 2)]
    );
    // क्त: the second consonant adds width of its own, so the conjunct is two cells wide.
    assert_eq!(
        cl("\u{915}\u{94D}\u{924}", G),
        [("\u{915}\u{94D}\u{924}", 2)]
    );
}

/// Deviation 2: a zero-width scalar that would start a cluster is dropped and the next scalar
/// is judged against the previous kept cluster. The span of a cluster contains such a scalar
/// when it sits between two stored ones.
#[test]
fn a_zero_width_scalar_that_starts_a_cluster_is_dropped() {
    assert_eq!(cl("a\u{200B}\u{301}", G), [("a\u{200B}\u{301}", 1)]);
    assert_eq!(
        cl("\u{301}a", G),
        [("a", 1)],
        "no predecessor: dropped, leaving a gap"
    );
    assert!(cl("\u{200B}", G).is_empty());
    assert!(cl("\u{FE0F}", G).is_empty());
}

#[test]
fn a_selector_on_a_base_without_a_variation_sequence_is_dropped() {
    assert_eq!(cl("a\u{FE0F}b", G), [("a", 1), ("b", 1)]);
    assert_eq!(
        cl("a\u{FE0F}\u{301}", G),
        [("a\u{FE0F}\u{301}", 1)],
        "a span around an ignored scalar"
    );
}

#[test]
fn legacy_attaches_zero_width_scalars_to_the_previous_cluster() {
    assert_eq!(cl("x\u{301}", L), [("x\u{301}", 1)]);
    assert_eq!(
        cl("\u{301}x", L),
        [("x", 1)],
        "at the start of text a zero-width scalar is dropped"
    );
    assert_eq!(
        cl("a\u{200B}b", L),
        [("a\u{200B}", 1), ("b", 1)],
        "zero-width space attaches in Legacy"
    );
    assert_eq!(cl("\u{3042}\u{301}", L), [("\u{3042}\u{301}", 2)]);
    assert_eq!(
        cl("\u{1F469}\u{200D}\u{1F469}", L),
        [("\u{1F469}\u{200D}", 2), ("\u{1F469}", 2)]
    );
    assert_eq!(
        cl("\u{2764}\u{FE0F}", L),
        [("\u{2764}\u{FE0F}", 1)],
        "selectors never change a Legacy width"
    );
}

#[test]
fn legacy_zero_width_attach_rules() {
    assert!(legacy_attaches(0x78, 0x301), "a mark after a base");
    assert!(
        legacy_attaches(0x78, 0x200B),
        "zero-width space is zero-width"
    );
    assert!(
        !legacy_attaches(0x78, 0x79),
        "a width-1 scalar starts a cluster"
    );
    assert!(
        !legacy_attaches(0x78, 0x4E00),
        "a width-2 scalar starts a cluster"
    );
    assert!(
        legacy_attaches(0x2764, 0xFE0F),
        "VS16 after an Extended_Pictographic"
    );
    assert!(
        legacy_attaches(0x2764, 0xFE0E),
        "VS15 after an Extended_Pictographic"
    );
    assert!(
        !legacy_attaches(0x78, 0xFE0F),
        "VS16 after anything else is dropped"
    );
    assert!(
        !legacy_attaches(0x23, 0xFE0F),
        "'#' has a variation sequence but is not pictographic: the rule reads the class"
    );
    assert!(legacy_attaches(0x1F600, 0x200D));
}

#[test]
fn str_width_of_a_stored_cluster() {
    assert_eq!(str_width("", G), 0);
    assert_eq!(str_width("", L), 0);
    assert_eq!(str_width("e\u{301}", G), 1);
    assert_eq!(str_width("\u{1F1EB}\u{1F1F7}", G), 2);
    assert_eq!(str_width("\u{2764}\u{FE0F}", G), 2);
    assert_eq!(str_width("\u{2764}\u{FE0F}", L), 1);
    assert_eq!(str_width("\u{3042}", L), 2);
    assert_eq!(str_width("e\u{301}", L), 1);
}

/// A string that is not one cluster is measured as its first cluster: a following spacing
/// mark must not widen it through the scalar that broke the cluster.
#[test]
fn str_width_measures_only_the_first_cluster() {
    assert_eq!(str_width("ab", G), 1);
    assert_eq!(str_width("ab\u{903}", G), 1);
    assert_eq!(str_width("\u{3042}\u{3044}", G), 2);
}

#[test]
fn is_simple_width_accepts_only_lone_one_cell_scalars() {
    for yes in [
        "",
        "abc é",
        "aé",
        "\u{A0}",
        "\u{FF}",
        " ~",
        "\u{100}",
        "\u{23CE}",
        "\u{2500}\u{3A9}\u{44F}",
    ] {
        assert!(is_simple_width(yes), "{yes:?}");
    }
    for no in [
        "a\u{301}",
        "\u{3042}",
        "\u{85}",
        "\u{7F}",
        "a\tb",
        "a\nb",
        "\u{1F600}",
        "\u{1100}",
        "\u{1F1FA}",
        "\u{94D}",
        "\u{200D}",
        "\u{FE0F}",
        "\u{200B}",
    ] {
        assert!(!is_simple_width(no), "{no:?}");
    }
    assert!(
        is_simple_width("\u{AD}"),
        "the soft hyphen is Latin-1 and one cell"
    );
}

#[test]
fn a_combining_flood_yields_one_capped_cluster_in_both_modes() {
    let text = format!("a{}", "\u{301}".repeat(199));
    for mode in [G, L] {
        let got = cl(&text, mode);
        assert_eq!(got.len(), 1, "{mode:?}");
        assert_eq!(got[0].0.chars().count(), 65, "{mode:?}");
        assert_eq!(got[0].1, 1);
    }
}

#[test]
fn a_zwj_chain_is_cut_at_the_caps() {
    let text = format!("\u{1F469}{}", "\u{200D}\u{1F469}".repeat(100));
    let got = cl(&text, G);
    assert!(got.len() > 1);
    assert_eq!(got[0].0.chars().count(), 65, "the first cluster is full");
    for (slice, width) in &got {
        assert!(
            slice.chars().count() <= 65 && slice.len() <= 260,
            "{} scalars",
            slice.chars().count()
        );
        assert_eq!(*width, 2);
    }
}

#[test]
fn the_byte_cap_drops_a_scalar_that_would_exceed_it() {
    let limits = ClusterLimits {
        max_scalars: 65,
        max_bytes: 9,
    };
    let text = format!("a{}", "\u{301}".repeat(8));
    for mode in [G, L] {
        let got: Vec<_> = clusters(&text, mode, limits).collect();
        assert_eq!(got.len(), 1, "{mode:?}");
        assert_eq!(
            got[0].0.chars().count(),
            5,
            "1 + 4 * 2 bytes fits in 9, the next does not"
        );
    }
}

#[test]
fn a_megabyte_of_marks_is_one_cluster() {
    let text = format!("a{}", "\u{301}".repeat(1_000_000));
    for mode in [G, L] {
        let got = cl(&text, mode);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0.chars().count(), 65);
    }
}

#[test]
fn ignored_and_zero_width_scalars_store_nothing() {
    for flood in ["\u{FE0F}", "\u{200B}", "\u{301}", "\u{200D}"] {
        let text = flood.repeat(100_000);
        assert!(cl(&text, G).is_empty(), "{flood:?}");
        assert!(cl(&text, L).is_empty(), "{flood:?}");
    }
}

#[test]
fn clusters_is_fused_and_clonable() {
    let mut it = clusters("ab", G, STORAGE);
    let copy = it.clone();
    assert_eq!(it.by_ref().count(), 2);
    assert_eq!(it.next(), None);
    assert_eq!(it.next(), None);
    assert_eq!(copy.count(), 2);
}

/// Fastest of three runs of `f`, so a scheduler hiccup does not fail the ratio check.
fn best_of_three(mut f: impl FnMut()) -> Duration {
    (0..3)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .min()
        .expect("three runs")
}

/// Ten times the input must cost under fifteen times the time; quadratic work would cost a hundred.
fn assert_linear(small: Duration, large: Duration) {
    let small = small.max(Duration::from_millis(2));
    assert!(large < small * 15, "{small:?} for n, {large:?} for 10n");
}

#[test]
fn a_regional_indicator_flood_pairs_into_flags_and_leaves_an_odd_one_alone() {
    let flood = |n: usize| "\u{1F1E6}".repeat(n);
    for n in [100_000, 100_001] {
        let text = flood(n);
        let got = cl(&text, G);
        // Pairs form flags; the cap of 65 scalars never cuts one (65 is odd, so a pair
        // would be split only if the cluster were not already closed at 2).
        assert_eq!(got.len(), n / 2 + n % 2, "{n}");
        assert!(got[..n / 2]
            .iter()
            .all(|(s, w)| s.chars().count() == 2 && *w == 2));
        if n % 2 == 1 {
            assert_eq!(got[n / 2].0.chars().count(), 1, "the odd one stands alone");
        }
    }
    let (small, large) = (flood(10_000), flood(100_000));
    assert_linear(
        best_of_three(|| {
            black_box(clusters(&small, G, STORAGE).count());
        }),
        best_of_three(|| {
            black_box(clusters(&large, G, STORAGE).count());
        }),
    );
}

#[test]
fn ten_thousand_zwj_in_a_row_stay_within_the_caps() {
    let text = format!("a{}b", "\u{200D}".repeat(10_000));
    let got = cl(&text, G);
    assert_eq!(
        got.len(),
        2,
        "a ZWJ chain after a plain base is one cluster, then b"
    );
    assert!(got[0].0.chars().count() <= 65 && got[0].0.starts_with('a'));
    assert_eq!(got[1], ("b", 1));
    let (small, large) = ("\u{200D}".repeat(100_000), "\u{200D}".repeat(1_000_000));
    assert_linear(
        best_of_three(|| {
            black_box(clusters(&small, G, STORAGE).count());
        }),
        best_of_three(|| {
            black_box(clusters(&large, G, STORAGE).count());
        }),
    );
}

#[test]
fn str_width_over_a_megabyte_of_combining_marks_is_zero_and_linear() {
    let marks = |n: usize| "\u{301}".repeat(n);
    let (small, large) = (marks(50_000), marks(500_000)); // 2 bytes each: 1 MB
    for mode in [G, L] {
        assert_eq!(str_width(&small, mode), 0, "{mode:?}");
        assert_eq!(str_width(&large, mode), 0, "{mode:?}");
    }
    let with_base = format!("a{large}");
    assert_eq!(str_width(&with_base, G), 1);
    for mode in [G, L] {
        assert_linear(
            best_of_three(|| {
                black_box(str_width(&small, mode));
            }),
            best_of_three(|| {
                black_box(str_width(&large, mode));
            }),
        );
    }
}
