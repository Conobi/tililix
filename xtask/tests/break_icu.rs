//! `grapheme_break` against ICU4X's grapheme segmenter (Unicode 18 data), step by step.
//!
//! ICU follows UAX #29. The engine deliberately deviates in two places (controls are not
//! segmented; an emoji modifier after a non-base breaks), so the alphabet contains neither
//! Control/CR/LF nor emoji modifiers.

use std::collections::HashSet;

use icu_segmenter::GraphemeClusterSegmenter;
use tililix_engine::unicode::{grapheme_break, props, BreakState, Gb};
use xtask::derive::Gcb;
use xtask::icu::Source;

/// At least one scalar of every class except `EmojiModifier`.
const ALPHABET: &[u32] = &[
    0x61, 0xE9,  // Other, Latin-1
    0x600, // Prepend
    0x1F1E6, 0x1F1E7, // RegionalIndicator
    0x903,   // SpacingMark
    0x1100, 0x1161, 0x11A8, 0xAC00, 0xAC01, // L V T LV LVT
    0x200D, 0x200C, // Zwj, Zwnj
    0x2764, 0x1F600, 0x1F469, // ExtendedPictographic
    0x261D, 0x1F44D, // EmojiModifierBase
    0x300, 0x302, 0xFE0F, 0x20E3, // IndicConjunctBreakExtend
    0x94D,  // IndicConjunctBreakLinkerExtend
    0x1CF5, 0x11A3A, // IndicConjunctBreakLinkerOther
    0x915, 0x924, // IndicConjunctBreakConsonant
];

/// Linkers that Unicode 18 added (GraphemeBreakTest 18 and uucode's own cases cover them).
/// ICU4X 2.4's data predates them, so the boundaries they affect are judged by that file instead.
const UNICODE_18_LINKERS: [u32; 2] = [0x1CF5, 0x11A3A];

/// ICU4X 2.4 still has the pre-18 GB9c, which wants a Consonant before the Linker. True when
/// a Consonant ends a run of Extend/ZWJ/Linker scalars that holds a Linker and no Consonant
/// starts it: the one shape on which the two rules differ (the engine joins, ICU breaks).
fn needs_unicode_18_gb9c(cps: &[u32]) -> bool {
    let classes: Vec<Gb> = cps.iter().map(|&cp| props(cp).gb()).collect();
    let in_run = |g: Gb| {
        matches!(
            g,
            Gb::IndicConjunctBreakExtend
                | Gb::IndicConjunctBreakLinkerExtend
                | Gb::IndicConjunctBreakLinkerOther
                | Gb::Zwj
        )
    };
    let is_linker = |g: Gb| {
        matches!(
            g,
            Gb::IndicConjunctBreakLinkerExtend | Gb::IndicConjunctBreakLinkerOther
        )
    };
    (1..classes.len()).any(|j| {
        if classes[j] != Gb::IndicConjunctBreakConsonant {
            return false;
        }
        let run = classes[..j]
            .iter()
            .rev()
            .take_while(|&&g| in_run(g))
            .count();
        let linked = classes[j - run..j].iter().any(|&g| is_linker(g));
        let anchored = j > run && classes[j - run - 1] == Gb::IndicConjunctBreakConsonant;
        linked && !anchored
    })
}

/// Per boundary (`i` sits between scalar `i` and `i + 1`), whether a Unicode 18 linker can
/// make ICU4X 2.4 decide it wrongly: every boundary from the one before a maximal
/// Extend/ZWJ/Linker run holding such a linker to the one after it. The rest of the
/// sequence stays compared.
fn linker_window(cps: &[u32]) -> Vec<bool> {
    let in_run = |cp: u32| {
        UNICODE_18_LINKERS.contains(&cp)
            || matches!(
                props(cp).gb(),
                Gb::IndicConjunctBreakExtend
                    | Gb::IndicConjunctBreakLinkerExtend
                    | Gb::IndicConjunctBreakLinkerOther
                    | Gb::Zwj
            )
    };
    let mut skip = vec![false; cps.len().saturating_sub(1)];
    let mut i = 0;
    while i < cps.len() {
        if !in_run(cps[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < cps.len() && in_run(cps[i]) {
            i += 1;
        }
        if cps[start..i]
            .iter()
            .any(|cp| UNICODE_18_LINKERS.contains(cp))
        {
            for b in start.saturating_sub(1)..i.min(skip.len()) {
                skip[b] = true;
            }
        }
    }
    skip
}

#[test]
fn the_alphabet_avoids_what_icu_does_not_share_and_covers_every_other_class() {
    let source = Source::new();
    for &cp in ALPHABET {
        let raw = source.raw(cp, false).expect("raw row");
        assert!(
            !matches!(raw.gcb, Gcb::Control | Gcb::Cr | Gcb::Lf),
            "U+{cp:04X} is a control"
        );
        assert!(!raw.emoji_modifier, "U+{cp:04X} is an emoji modifier");
    }
    let classes: HashSet<u8> = ALPHABET.iter().map(|&cp| props(cp).gb() as u8).collect();
    for class in Gb::ALL {
        if class != Gb::EmojiModifier {
            assert!(
                classes.contains(&(class as u8)),
                "no scalar of class {class:?}"
            );
        }
    }
}

/// xorshift64: a fixed pseudo-random stream.
fn next(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

#[test]
fn break_agrees_with_icu_segmenter() {
    let segmenter = GraphemeClusterSegmenter::new();
    let mut rng = 0x9E37_79B9_7F4A_7C15_u64;
    let (mut compared, mut compared_before) = (0_usize, 0_usize);
    for _ in 0..200_000 {
        let len = 2 + (next(&mut rng) % 7) as usize;
        let cps: Vec<u32> = (0..len)
            .map(|_| ALPHABET[(next(&mut rng) % ALPHABET.len() as u64) as usize])
            .collect();
        if needs_unicode_18_gb9c(&cps) {
            continue;
        }
        let window = linker_window(&cps);
        if !cps.iter().any(|cp| UNICODE_18_LINKERS.contains(cp)) {
            compared_before += cps.len() - 1;
        }
        let text: String = cps.iter().filter_map(|&c| char::from_u32(c)).collect();
        let icu_breaks: HashSet<usize> = segmenter.segment_str(&text).collect();
        let mut state = BreakState::default();
        let mut offset = 0;
        for (b, pair) in cps.windows(2).enumerate() {
            offset += char::from_u32(pair[0]).expect("a scalar").len_utf8();
            // The state advances on every boundary; only the comparison is windowed.
            let ours = grapheme_break(props(pair[0]).gb(), props(pair[1]).gb(), &mut state);
            if window[b] {
                continue;
            }
            compared += 1;
            assert_eq!(
                ours,
                icu_breaks.contains(&offset),
                "{:X?} at byte {offset}: classes {:?} {:?}",
                cps,
                props(pair[0]).gb(),
                props(pair[1]).gb()
            );
        }
    }
    eprintln!("boundaries compared: {compared} (whole-sequence skip compared {compared_before})");
    assert!(
        compared > 600_000,
        "the linker window ate the coverage: {compared}"
    );
}
