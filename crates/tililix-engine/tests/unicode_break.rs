//! The grapheme-break step and the width effect: anchors from uucode and Ghostty, an
//! independent whole-prefix reference over every short class sequence, and the state
//! table's closure.

use tililix_engine::unicode::{grapheme_break, props, BreakState, Gb};

/// Runs `cps` through the primitive as a caller does: classes from `props`, one state.
fn breaks(cps: &[u32]) -> Vec<bool> {
    let mut state = BreakState::default();
    cps.windows(2)
        .map(|pair| grapheme_break(props(pair[0]).gb(), props(pair[1]).gb(), &mut state))
        .collect()
}

const T: bool = true;
const F: bool = false;

#[test]
fn gb_all_lists_every_class_in_declaration_order() {
    assert_eq!(Gb::ALL.len(), Gb::COUNT);
    for (index, class) in Gb::ALL.iter().enumerate() {
        assert_eq!(*class as usize, index, "{class:?}");
    }
}

/// uucode's own Unicode 18 test (`grapheme.zig`, "Unicode 18 Indic linker boundaries and
/// overlapping emoji sequences"): the expected break after each scalar of the sequence.
#[test]
fn uucode_unicode_18_cases_hold() {
    let cases: &[(&[u32], &[bool])] = &[
        (&[0x094D, 0x0915], &[F]),
        (&[0x0061, 0x094D, 0x0915], &[F, F]),
        (&[0x094D, 0x0300, 0x200D, 0x0915], &[F, F, F]),
        (&[0x094D, 0x094D, 0x0915], &[F, F]),
        (&[0x0915, 0x0300, 0x0915], &[F, T]),
        (&[0x094D, 0x0915, 0x0300, 0x0915], &[F, F, T]),
        (&[0x094D, 0x200C, 0x0300, 0x0915], &[F, F, T]),
        (&[0x094D, 0x0903, 0x0915], &[F, T]),
        (&[0x094D, 0x1F3FB, 0x0915], &[T, T]),
        (&[0x0061, 0x1CF5, 0x0300, 0x0915], &[T, F, F]),
        (&[0x0061, 0x1CF6, 0x0915], &[T, F]),
        (&[0x0061, 0x11A3A, 0x11A0B], &[T, F]),
        (&[0x11A3A, 0x0061], &[T]),
        (&[0x1F600, 0x094D, 0x0300, 0x200D, 0x1F600], &[F, F, F, F]),
        (&[0x1F600, 0x094D, 0x0300, 0x0915], &[F, F, F]),
        (&[0x1F600, 0x094D, 0x200C, 0x200D, 0x1F600], &[F, F, F, F]),
        (&[0x1F600, 0x094D, 0x200C, 0x0915], &[F, F, T]),
        (&[0x1F44D, 0x1F3FB, 0x094D, 0x0915], &[F, F, F]),
        (&[0x1F600, 0x1CF5, 0x0915], &[T, F]),
    ];
    for &(cps, expected) in cases {
        assert_eq!(breaks(cps), expected, "{cps:X?}");
    }
}

/// Ghostty's `grapheme.zig` tests: emoji modifier, the family sequence.
#[test]
fn ghostty_break_cases_hold() {
    assert_eq!(breaks(&[0x261D, 0x1F3FF]), [F], "a modifier joins its base");
    assert_eq!(
        breaks(&[0x22, 0x1F3FF]),
        [T],
        "a modifier after a non-base breaks"
    );
    assert_eq!(
        breaks(&[0x1F600, 0x1F3FB]),
        [T],
        "so does one after a non-base emoji"
    );
    let family = [
        0x1F469, 0x200D, 0x1F469, 0x200D, 0x1F467, 0x200D, 0x1F466, 0x5F,
    ];
    assert_eq!(breaks(&family), [F, F, F, F, F, F, T]);
}

#[test]
fn regional_indicators_pair_up() {
    let flag = 0x1F1E6;
    assert_eq!(breaks(&[flag; 4]), [F, T, F]);
    assert_eq!(breaks(&[flag; 5]), [F, T, F, T]);
    assert_eq!(breaks(&[flag, 0x41]), [T]);
}

#[test]
fn hangul_sequences_follow_gb6_to_gb8() {
    let (l, v, t, lv, lvt) = (0x1100, 0x1161, 0x11A8, 0xAC00, 0xAC01);
    assert_eq!(breaks(&[l, v, t]), [F, F]);
    assert_eq!(breaks(&[l, l]), [F]);
    assert_eq!(breaks(&[lv, v]), [F]);
    assert_eq!(breaks(&[lv, t]), [F]);
    assert_eq!(breaks(&[lvt, t]), [F]);
    assert_eq!(breaks(&[t, v]), [T]);
    assert_eq!(breaks(&[v, l]), [T]);
    assert_eq!(breaks(&[lv, lv]), [T]);
}

#[test]
fn indic_conjunct_sequences_are_one_cluster() {
    let (ka, virama, ta, nukta) = (0x0915, 0x094D, 0x0924, 0x0300);
    assert_eq!(breaks(&[ka, virama, ta]), [F, F]);
    assert_eq!(
        breaks(&[ka, virama, nukta, ta]),
        [F, F, F],
        "also with an Extend between"
    );
}

#[test]
fn prepend_and_spacing_marks_never_break_at_the_primitive() {
    assert_eq!(
        breaks(&[0x600, 0x41]),
        [F],
        "GB9b: nothing breaks after a Prepend"
    );
    assert_eq!(
        breaks(&[0x41, 0x903]),
        [F],
        "GB9a: nothing breaks before a SpacingMark"
    );
    // The printer's Latin-1 gate stops the first of these joining; the primitive does not.
    assert_eq!(
        breaks(&[0x1F600, 0x200D, 0xA9]),
        [F, F],
        "GB11 joins a pictographic after ZWJ"
    );
}

#[test]
fn break_table_entries_stay_in_range() {
    for from in BreakState::ALL {
        for g1 in Gb::ALL {
            for g2 in Gb::ALL {
                let mut state = from;
                grapheme_break(g1, g2, &mut state);
                assert!(
                    BreakState::ALL.contains(&state),
                    "{from:?} {g1:?} {g2:?} -> {state:?}"
                );
            }
        }
    }
}
// ---------------------------------------------------------------------------------------
// The independent reference: UAX #29 (Unicode 18) plus the deviations of the spec, decided
// from the whole prefix of classes, with no state machine.
// ---------------------------------------------------------------------------------------

fn extend(g: Gb) -> bool {
    matches!(
        g,
        Gb::Zwnj | Gb::IndicConjunctBreakExtend | Gb::IndicConjunctBreakLinkerExtend
    )
}

fn pictographic(g: Gb) -> bool {
    matches!(g, Gb::ExtendedPictographic | Gb::EmojiModifierBase)
}

fn linker(g: Gb) -> bool {
    matches!(
        g,
        Gb::IndicConjunctBreakLinkerExtend | Gb::IndicConjunctBreakLinkerOther
    )
}

fn incb_run(g: Gb) -> bool {
    linker(g) || matches!(g, Gb::IndicConjunctBreakExtend | Gb::Zwj)
}

/// Whether there is a break between `c[i - 1]` and `c[i]` (`1 <= i < c.len()`).
fn reference_break(c: &[Gb], i: usize) -> bool {
    let (a, b) = (c[i - 1], c[i]);
    // GB6 to GB8: Hangul syllable sequences
    if a == Gb::L && matches!(b, Gb::L | Gb::V | Gb::LV | Gb::LVT) {
        return false;
    }
    if matches!(a, Gb::LV | Gb::V) && matches!(b, Gb::V | Gb::T) {
        return false;
    }
    if matches!(a, Gb::LVT | Gb::T) && b == Gb::T {
        return false;
    }
    // GB9a, GB9b
    if b == Gb::SpacingMark || a == Gb::Prepend {
        return false;
    }
    // GB9c (Unicode 18): a Linker in the run of Extend/ZWJ/Linker scalars that ends at `a`
    if b == Gb::IndicConjunctBreakConsonant
        && c[..i]
            .iter()
            .rev()
            .copied()
            .take_while(|&g| incb_run(g))
            .any(linker)
    {
        return false;
    }
    // GB11: ExtPict Extend* ZWJ x ExtPict. A modifier counts as part of the sequence only
    // right after its base (deviation 4: after anything else it breaks away).
    if a == Gb::Zwj && pictographic(b) {
        let before_zwj = &c[..i - 1];
        if let Some(j) = before_zwj.iter().rposition(|&g| !extend(g)) {
            let joined = pictographic(c[j])
                || (c[j] == Gb::EmojiModifier && j >= 1 && c[j - 1] == Gb::EmojiModifierBase);
            if joined {
                return false;
            }
        }
    }
    // An emoji modifier joins its base (uucode's GB9-like exception)
    if a == Gb::EmojiModifierBase && b == Gb::EmojiModifier {
        return false;
    }
    // GB12, GB13: regional indicators pair up
    if a == Gb::RegionalIndicator && b == Gb::RegionalIndicator {
        let run = c[..i]
            .iter()
            .rev()
            .take_while(|&&g| g == Gb::RegionalIndicator)
            .count();
        return run % 2 == 0;
    }
    // GB9: x (Extend | ZWJ); GB999
    !(extend(b) || b == Gb::Zwj)
}

fn reference_breaks(c: &[Gb]) -> Vec<bool> {
    (1..c.len()).map(|i| reference_break(c, i)).collect()
}

fn check_sequence(seq: &[Gb]) {
    let mut state = BreakState::default();
    let got: Vec<bool> = seq
        .windows(2)
        .map(|p| grapheme_break(p[0], p[1], &mut state))
        .collect();
    assert_eq!(got, reference_breaks(seq), "{seq:?}");
}

/// Calls `f` with every sequence of exactly `len` classes (an odometer over `Gb::ALL`).
fn for_each_sequence(len: usize, f: &mut impl FnMut(&[Gb])) {
    let mut digits = vec![0_usize; len];
    let mut seq = vec![Gb::Other; len];
    loop {
        for (slot, &digit) in seq.iter_mut().zip(&digits) {
            *slot = Gb::ALL[digit];
        }
        f(&seq);
        let mut pos = len;
        loop {
            if pos == 0 {
                return;
            }
            pos -= 1;
            digits[pos] += 1;
            if digits[pos] < Gb::COUNT {
                break;
            }
            digits[pos] = 0;
        }
    }
}

#[test]
fn break_agrees_with_the_sequence_reference_up_to_length_four() {
    for len in 2..=4 {
        for_each_sequence(len, &mut |seq| check_sequence(seq));
    }
}

/// Every sequence of 5 and 6 classes (about 36 million): the long job.
#[test]
#[ignore = "long: about 36 million sequences; run in release"]
fn break_agrees_with_the_sequence_reference_long() {
    for len in 5..=6 {
        for_each_sequence(len, &mut |seq| check_sequence(seq));
    }
}

/// BFS from the start state over every class pair: which states can ever occur.
#[test]
fn break_state_space_is_closed() {
    let mut seen = vec![BreakState::default()];
    let mut next = 0;
    while next < seen.len() {
        let from = seen[next];
        for g1 in Gb::ALL {
            for g2 in Gb::ALL {
                let mut state = from;
                grapheme_break(g1, g2, &mut state);
                if !seen.contains(&state) {
                    seen.push(state);
                }
            }
        }
        next += 1;
    }
    assert_eq!(seen.len(), 5, "reachable states: {seen:?}");
    let unreachable: Vec<_> = BreakState::ALL
        .iter()
        .filter(|s| !seen.contains(s))
        .collect();
    assert_eq!(
        unreachable,
        [&BreakState::ALL[5]],
        "the sixth state is regional indicator + after_linker"
    );
}
use tililix_engine::unicode::{emoji_vs, width_effect, WidthEffect};

#[test]
fn variation_selector_anchors_from_ghosttys_tests() {
    assert_eq!(width_effect(0x2764, 0xFE0F), WidthEffect::Wide);
    assert_eq!(width_effect(0x23, 0xFE0E), WidthEffect::Narrow);
    assert_eq!(width_effect(u32::from('x'), 0xFE0F), WidthEffect::Ignore);
    assert_eq!(width_effect(0x41, 0xFE0F), WidthEffect::Ignore);
    assert_eq!(
        width_effect(0x231A, 0xFE0E),
        WidthEffect::Narrow,
        "emoji presentation with a text variant"
    );
}

#[test]
fn a_scalar_that_adds_no_width_in_a_cluster_changes_nothing() {
    let none = WidthEffect::NoChange;
    assert_eq!(width_effect(0x61, 0x301), none, "a combining mark");
    assert_eq!(width_effect(0x1F469, 0x200D), none, "ZWJ");
    assert_eq!(
        width_effect(0x1F44B, 0x1F3FF),
        none,
        "an emoji modifier keeps the base's width"
    );
    assert_eq!(width_effect(0x1100, 0x1161), none, "a Hangul vowel jamo");
    assert_eq!(width_effect(0x23, 0x20E3), none, "the keycap");
}

#[test]
fn a_scalar_that_adds_width_makes_the_cluster_wide() {
    let wide = WidthEffect::Wide;
    assert_eq!(width_effect(0x200D, 0x1F469), wide, "an emoji after ZWJ");
    assert_eq!(
        width_effect(0x61, 0x903),
        wide,
        "a spacing mark has width 1 of its own"
    );
    assert_eq!(
        width_effect(0x1F1E6, 0x1F1E7),
        wide,
        "the second regional indicator"
    );
}

#[test]
fn variation_selector_pairs_match_ghostty() {
    for cp in 0..0x11_0000_u32 {
        assert_eq!(
            props(cp).emoji_vs_base(),
            emoji_vs::contains(cp),
            "U+{cp:04X}"
        );
        let wanted = if emoji_vs::contains(cp) {
            WidthEffect::Wide
        } else {
            WidthEffect::Ignore
        };
        assert_eq!(width_effect(cp, 0xFE0F), wanted, "U+{cp:04X} FE0F");
        let wanted = if emoji_vs::contains(cp) {
            WidthEffect::Narrow
        } else {
            WidthEffect::Ignore
        };
        assert_eq!(width_effect(cp, 0xFE0E), wanted, "U+{cp:04X} FE0E");
    }
}

#[test]
fn width_effect_is_total() {
    for (prev, cp) in [
        (0, 0),
        (u32::MAX, u32::MAX),
        (0x110000, 0xFE0F),
        (0xD800, 0x301),
        (0x61, 0x110000),
    ] {
        let _ = width_effect(prev, cp);
    }
    assert_eq!(
        width_effect(0x110000, 0xFE0F),
        WidthEffect::Ignore,
        "out of range is not a variation base"
    );
}
