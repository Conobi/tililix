//! `ClusterScan` and `cluster_width`: the streaming cluster rule the printer drives.

use tililix_engine::storage::{MAX_CLUSTER_BYTES, MAX_CLUSTER_SCALARS};
use tililix_engine::unicode::{
    cluster_width, grapheme_break, props, BreakState, ClusterLimits, ClusterScan, ScanStep,
    WidthEffect,
};

#[path = "support/mini_printer.rs"]
mod mini_printer;
use mini_printer::ALPHABET;

const STORAGE: ClusterLimits = ClusterLimits {
    max_scalars: 65,
    max_bytes: 260,
};

fn scan(first: u32) -> ClusterScan {
    ClusterScan::start(first, STORAGE)
}

#[test]
fn the_limits_are_storages_constants() {
    assert_eq!(STORAGE.max_scalars, MAX_CLUSTER_SCALARS);
    assert_eq!(STORAGE.max_bytes, MAX_CLUSTER_BYTES);
}

/// Deviation 3: a scalar up to U+00FF never joins, whatever the break rules say; a Latin-1
/// first scalar still starts a cluster that later scalars join.
#[test]
fn gate_deviation_cases() {
    // The primitive says "no break" for both pairs...
    let mut state = BreakState::default();
    assert!(
        !grapheme_break(props(0x600).gb(), props(0x61).gb(), &mut state),
        "Prepend x a"
    );
    let mut state = BreakState::default();
    for pair in [[0x1F600, 0x200D], [0x200D, 0xA9]] {
        assert!(!grapheme_break(
            props(pair[0]).gb(),
            props(pair[1]).gb(),
            &mut state
        ));
    }
    // ...and the scan breaks, because the second scalar is Latin-1.
    assert_eq!(scan(0x600).push(0x61), ScanStep::Break, "Prepend then 'a'");
    let mut zwj_chain = scan(0x1F600);
    assert_eq!(
        zwj_chain.push(0x200D),
        ScanStep::Join(WidthEffect::NoChange)
    );
    assert_eq!(
        zwj_chain.push(0xA9),
        ScanStep::Break,
        "ZWJ then the pictographic ©"
    );
    // A Latin-1 first scalar is fine.
    let mut e = scan(0xE9);
    assert_eq!(e.push(0x301), ScanStep::Join(WidthEffect::NoChange));
    assert_eq!(e.width(), 1);
}

#[test]
fn a_latin_1_scalar_never_joins() {
    for first in [0x61, 0x600, 0x200D, 0x1F600, 0x4E00] {
        for second in 0..=0xFF {
            assert_eq!(
                scan(first).push(second),
                ScanStep::Break,
                "{first:X} then {second:X}"
            );
        }
    }
}

#[test]
fn variation_selectors_pick_the_width_and_invalid_ones_are_ignored() {
    let mut heart = scan(0x2764);
    assert_eq!(heart.width(), 1);
    assert_eq!(heart.push(0xFE0F), ScanStep::Join(WidthEffect::Wide));
    assert_eq!(heart.width(), 2);
    // The selector is now the previous scalar and has no variation sequence of its own.
    assert_eq!(heart.push(0xFE0E), ScanStep::Ignore);
    assert_eq!(heart.width(), 2);
    let mut text_style = scan(0x2764);
    assert_eq!(text_style.push(0xFE0E), ScanStep::Join(WidthEffect::Narrow));
    assert_eq!(text_style.width(), 1);

    let mut letter = scan(0x78);
    let before = letter;
    assert_eq!(letter.push(0xFE0F), ScanStep::Ignore);
    assert_eq!(
        letter, before,
        "an ignored selector leaves the scan as it was"
    );
}

/// `EP ZWJ FE0F EP`: the selector after ZWJ is ignored, and the break state must return to
/// what it was so that the next emoji still joins (GB11).
#[test]
fn an_ignored_selector_restores_the_break_state() {
    let mut s = scan(0x1F469);
    assert_eq!(s.push(0x200D), ScanStep::Join(WidthEffect::NoChange));
    assert_eq!(s.push(0xFE0F), ScanStep::Ignore);
    assert_eq!(s.push(0x1F466), ScanStep::Join(WidthEffect::Wide));
}

#[test]
fn regional_indicators_pair_into_one_wide_cluster() {
    let mut flag = scan(0x1F1E6);
    assert_eq!(flag.width(), 2);
    assert_eq!(flag.push(0x1F1E7), ScanStep::Join(WidthEffect::Wide));
    assert_eq!(
        flag.push(0x1F1E8),
        ScanStep::Break,
        "the third starts the next flag"
    );
}

#[test]
fn cluster_caps_drop_the_scalar_like_the_printer() {
    let mut s = scan(0x61);
    for _ in 0..64 {
        assert_eq!(s.push(0x301), ScanStep::Join(WidthEffect::NoChange));
    }
    assert_eq!((s.scalars(), s.bytes()), (65, 1 + 64 * 2));
    let before = s;
    assert_eq!(s.push(0x301), ScanStep::Full, "the 66th scalar is dropped");
    assert_eq!(s, before, "and the scan is unchanged");
    assert_eq!(
        s.push(0x302),
        ScanStep::Full,
        "later scalars are judged against the same cluster"
    );
    assert_eq!(
        s.push(0xFE0F),
        ScanStep::Ignore,
        "an ignored selector is not 'full': it is never stored"
    );
    assert_eq!(s.push(0x62), ScanStep::Break);
}

#[test]
fn the_byte_cap_drops_a_scalar_that_would_exceed_it() {
    let limits = ClusterLimits {
        max_scalars: 65,
        max_bytes: 9,
    };
    let mut s = ClusterScan::start(0x61, limits); // 1 byte
    for _ in 0..4 {
        assert_eq!(s.push(0x301), ScanStep::Join(WidthEffect::NoChange)); // 2 bytes each: 9 in all
    }
    assert_eq!(s.bytes(), 9);
    assert_eq!(s.push(0x301), ScanStep::Full);
    // A three-byte scalar does not fit in what is left of an 11-byte cap either.
    let limits = ClusterLimits {
        max_scalars: 65,
        max_bytes: 11,
    };
    let mut s = ClusterScan::start(0x61, limits);
    for _ in 0..4 {
        s.push(0x301);
    }
    assert_eq!(s.push(0x200D), ScanStep::Full, "9 + 3 bytes is over 11");
}

#[test]
fn out_of_range_scalars_end_a_cluster() {
    for cp in [0x11_0000, 0x7FFF_FFFF, u32::MAX] {
        assert_eq!(scan(0x61).push(cp), ScanStep::Break, "{cp:#X}");
        let mut s = scan(0x1F600);
        let before = s;
        s.absorb(cp);
        assert_eq!(s.scalars(), before.scalars() + 1, "absorb still counts it");
        assert_eq!(
            scan(cp).width(),
            1,
            "an out-of-range first scalar is one cell"
        );
    }
    let _ = scan(0xD800).push(0xDC00);
}

/// After `start(first) + push(cp)` joined, the same scan built with `absorb` behaves
/// identically for every continuation (the printer replays stored cells this way).
#[test]
fn absorb_equals_push_on_a_join() {
    for &first in ALPHABET {
        for &cp in ALPHABET {
            let mut pushed = scan(first);
            if !matches!(pushed.push(cp), ScanStep::Join(_)) {
                continue;
            }
            let mut absorbed = scan(first);
            absorbed.absorb(cp);
            assert_eq!(
                (absorbed.scalars(), absorbed.bytes()),
                (pushed.scalars(), pushed.bytes())
            );
            for &a in ALPHABET {
                for &b in ALPHABET {
                    let (mut p, mut q) = (pushed, absorbed);
                    assert_eq!(p.push(a), q.push(a), "{first:X} {cp:X} then {a:X}");
                    assert_eq!(p.push(b), q.push(b), "{first:X} {cp:X} {a:X} then {b:X}");
                }
            }
        }
    }
}

/// Replaying a stored selector that the effect would ignore restores the state and keeps
/// the previous scalar, as `push` does.
#[test]
fn absorb_after_ignore_keeps_state() {
    for &first in ALPHABET {
        let mut probe = scan(first);
        if probe.push(0xFE0F) != ScanStep::Ignore {
            continue;
        }
        let mut absorbed = scan(first);
        absorbed.absorb(0xFE0F);
        assert_eq!(absorbed.scalars(), 2, "it still counts against the caps");
        for &next in ALPHABET {
            let mut replayed = absorbed;
            assert_eq!(
                scan(first).push(next),
                replayed.push(next),
                "{first:X} FE0F then {next:X}"
            );
        }
    }
}

/// `absorb` counts past the caps, never reports `Full`, and the next `push` is refused.
#[test]
fn absorb_caps_saturate() {
    let limits = ClusterLimits {
        max_scalars: 2,
        max_bytes: 5,
    };
    let mut s = ClusterScan::start(0x61, limits);
    for _ in 0..10 {
        s.absorb(0x301);
    }
    assert_eq!((s.scalars(), s.bytes()), (11, 1 + 10 * 2));
    assert_eq!(s.push(0x302), ScanStep::Full);
}

fn width_of(cps: &[u32]) -> (usize, u8) {
    let w = cluster_width(cps);
    (w.len, w.width)
}

/// Ghostty's `grapheme.zig` tests for `graphemeWidth`, on `u32` input.
#[test]
fn cluster_width_matches_ghosttys_grapheme_width() {
    assert_eq!(width_of(&[0x2764, 0xFE0F]), (2, 2));
    assert_eq!(width_of(&[0x23, 0xFE0F]), (2, 2));
    assert_eq!(width_of(&[0x78, 0xFE0F]), (2, 1));
    assert_eq!(width_of(&[0x78, 0xFE0F, 0xFE0F]), (3, 1));
    assert_eq!(width_of(&[0x23, 0xFE0E]), (2, 1));
    assert_eq!(width_of(&[0x231A, 0xFE0E]), (2, 1));
    assert_eq!(width_of(&[0x231A, 0xFE0E, 0xFE0F]), (3, 1));
    assert_eq!(width_of(&[0x1F3F4, 0x200D, 0x2620, 0xFE0F]), (4, 2));
    assert_eq!(
        width_of(&[0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467]),
        (5, 2)
    );
    assert_eq!(width_of(&[0x23, 0xFE0F, 0x20E3]), (3, 2));
    assert_eq!(width_of(&[0x31, 0x20E3]), (2, 1));
    assert_eq!(width_of(&[0x1F44B, 0x1F3FF]), (2, 2));
    assert_eq!(
        width_of(&[0x61, 0x903]),
        (2, 2),
        "a spacing mark widens a narrow cluster"
    );
    assert_eq!(width_of(&[0x61]), (1, 1));
    assert_eq!(width_of(&[0x61, 0x62]), (1, 1));
    assert_eq!(width_of(&[0x1F1E6, 0x1F1E7, 0x1F1E8]), (2, 2));
    assert_eq!(width_of(&[0x1F1E8]), (1, 2));
    assert_eq!(width_of(&[]), (0, 0));
    assert_eq!(width_of(&[0x301, 0x302]), (2, 0));
    assert_eq!(
        width_of(&[0x11_0000, 0x301]),
        (1, 1),
        "an invalid scalar stands alone"
    );
    assert_eq!(width_of(&[0x61, 0x11_0000]), (1, 1), "and ends a cluster");
}

/// Our `cluster_width` is built on `ClusterScan`, so it keeps the printer's Latin-1 gate;
/// Ghostty's `graphemeWidth` has none (it would join `Prepend a`).
#[test]
fn cluster_width_keeps_the_latin_1_gate() {
    assert_eq!(width_of(&[0x600, 0x61]), (1, 1));
}
