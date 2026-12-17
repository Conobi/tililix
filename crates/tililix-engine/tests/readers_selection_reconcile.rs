//! `reconcile` over every state of two ends, with the fixed cases that name each rule.

use proptest::prelude::*;
use tililix_engine::readers::selection::{reconcile, EndState, Reconciled};
use tililix_engine::storage::{DropReason, LineId, Pos};

const REASONS: [DropReason; 5] = [
    DropReason::Pruned,
    DropReason::Cleared,
    DropReason::Discarded,
    DropReason::Stale,
    DropReason::RegionChanged,
];

fn pos(line: u64, off: u32) -> Pos {
    Pos {
        line: LineId::ORIGIN.saturating_add(line),
        off,
    }
}

/// Three lines of two offsets: six positions.
fn positions() -> Vec<Pos> {
    (0..3)
        .flat_map(|l| (0..2).map(move |o| pos(l, o)))
        .collect()
}

/// Every state of one end: at a position, or dropped there for each reason (36 states).
fn states() -> Vec<EndState> {
    positions()
        .into_iter()
        .flat_map(|p| {
            std::iter::once(EndState::At(p)).chain(
                REASONS
                    .iter()
                    .map(move |&reason| EndState::Dropped { was: p, reason }),
            )
        })
        .collect()
}

fn known(s: EndState) -> Pos {
    match s {
        EndState::At(p) | EndState::Dropped { was: p, .. } => p,
    }
}

fn dropped(s: EndState) -> bool {
    matches!(s, EndState::Dropped { .. })
}

/// Catches: any rule written for one end order only, or a clamp for a reason that is not
/// `Pruned` or `Cleared`. The three statements are the ones the rule is defined by.
#[test]
fn the_rule_holds_over_every_pair_of_states_and_every_oldest() {
    let mut cases = 0_u32;
    for a in states() {
        for b in states() {
            for oldest in positions() {
                let got = reconcile([a, b], oldest);
                let (fi, first, last) = if known(b) < known(a) {
                    (1, b, a)
                } else {
                    (0, a, b)
                };
                let both_at = !dropped(a) && !dropped(b);
                let clamp = !dropped(last)
                    && matches!(
                        first,
                        EndState::Dropped {
                            reason: DropReason::Pruned | DropReason::Cleared,
                            ..
                        }
                    );
                assert_eq!(got == Reconciled::Keep, both_at, "{a:?} {b:?}");
                assert_eq!(
                    got == Reconciled::ClampFirst {
                        end: fi,
                        to: oldest
                    },
                    clamp,
                    "{a:?} {b:?} {oldest:?}"
                );
                assert_eq!(got == Reconciled::Clear, !both_at && !clamp, "{a:?} {b:?}");
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 36 * 36 * 6);
}

/// Catches: judging by the order the ends were set in. An upward selection (end 0 is the later
/// one) whose later end is dropped clears whatever the first end does.
#[test]
fn reconcile_picks_the_reading_order_last_end() {
    let early = pos(0, 0);
    let late = pos(2, 0);
    let dropped_late = EndState::Dropped {
        was: late,
        reason: DropReason::Pruned,
    };
    let survivor = EndState::At(early);
    for ends in [[survivor, dropped_late], [dropped_late, survivor]] {
        assert_eq!(reconcile(ends, early), Reconciled::Clear, "{ends:?}");
    }
    let dropped_early = EndState::Dropped {
        was: early,
        reason: DropReason::Pruned,
    };
    let kept_late = EndState::At(late);
    assert_eq!(
        reconcile([dropped_early, kept_late], early),
        Reconciled::ClampFirst { end: 0, to: early }
    );
    assert_eq!(
        reconcile([kept_late, dropped_early], early),
        Reconciled::ClampFirst { end: 1, to: early }
    );
}

#[test]
fn a_dropped_first_end_with_a_pruned_or_cleared_reason_clamps_to_the_oldest_line() {
    let oldest = pos(1, 0);
    for reason in [DropReason::Pruned, DropReason::Cleared] {
        let first = EndState::Dropped {
            was: pos(0, 3),
            reason,
        };
        assert_eq!(
            reconcile([first, EndState::At(pos(4, 1))], oldest),
            Reconciled::ClampFirst { end: 0, to: oldest }
        );
    }
}

/// Catches: a clamp for `Discarded`: rows deleted in the middle of the screen leave a hole in
/// the selection, and a hole has no honest clamp.
#[test]
fn a_dropped_first_end_with_any_other_reason_clears() {
    for reason in [
        DropReason::Discarded,
        DropReason::Stale,
        DropReason::RegionChanged,
    ] {
        let first = EndState::Dropped {
            was: pos(0, 0),
            reason,
        };
        assert_eq!(
            reconcile([first, EndState::At(pos(4, 1))], pos(0, 0)),
            Reconciled::Clear,
            "{reason:?}"
        );
    }
}

#[test]
fn mixed_reasons_fall_under_the_last_dropped_rule() {
    let first = EndState::Dropped {
        was: pos(0, 0),
        reason: DropReason::Cleared,
    };
    let last = EndState::Dropped {
        was: pos(3, 0),
        reason: DropReason::Discarded,
    };
    assert_eq!(reconcile([first, last], pos(0, 0)), Reconciled::Clear);
}

/// Catches: a clamp that leaves the pair out of reading order, or one a second `reconcile`
/// would clamp again.
#[test]
fn a_clamp_keeps_reading_order_and_is_idempotent() {
    for a in states() {
        for b in states() {
            for oldest in positions() {
                let Reconciled::ClampFirst { end, to } = reconcile([a, b], oldest) else {
                    continue;
                };
                assert_eq!(to, oldest);
                let mut after = [a, b];
                after[end] = EndState::At(to);
                let other = known(after[1 - end]);
                if oldest <= other {
                    assert!(to <= other, "reading order after the clamp");
                    assert_eq!(reconcile(after, oldest), Reconciled::Keep);
                }
            }
        }
    }
}

/// The exhaustive `match` is the pin: a new `DropReason` variant fails to compile here until
/// someone decides whether it clamps.
#[test]
fn every_drop_reason_is_decided() {
    for reason in REASONS {
        let verdict = reconcile(
            [
                EndState::Dropped {
                    was: pos(0, 0),
                    reason,
                },
                EndState::At(pos(1, 0)),
            ],
            pos(0, 0),
        );
        let want = match reason {
            DropReason::Pruned | DropReason::Cleared => Reconciled::ClampFirst {
                end: 0,
                to: pos(0, 0),
            },
            DropReason::Discarded | DropReason::Stale | DropReason::RegionChanged => {
                Reconciled::Clear
            }
        };
        assert_eq!(verdict, want, "{reason:?}");
    }
}

#[test]
fn extreme_positions_never_panic() {
    let top = Pos {
        line: LineId::ORIGIN.saturating_add(u64::MAX),
        off: u32::MAX,
    };
    let low = Pos {
        line: LineId::ORIGIN,
        off: 0,
    };
    for a in [
        EndState::At(top),
        EndState::Dropped {
            was: top,
            reason: DropReason::Pruned,
        },
    ] {
        for b in [
            EndState::At(low),
            EndState::Dropped {
                was: low,
                reason: DropReason::Cleared,
            },
        ] {
            let _ = reconcile([a, b], low);
            let _ = reconcile([b, a], top);
        }
    }
}

fn any_state() -> impl Strategy<Value = EndState> {
    (0_u64..4, 0_u32..4, 0_usize..6).prop_map(|(l, o, k)| {
        let p = pos(l, o);
        match REASONS.get(k) {
            Some(&reason) => EndState::Dropped { was: p, reason },
            None => EndState::At(p),
        }
    })
}

proptest! {
    /// Swapping the array swaps the index in a clamp and changes nothing else, off ties.
    #[test]
    fn swapping_the_ends_swaps_the_verdict(a in any_state(), b in any_state(), o in 0_u64..4) {
        prop_assume!(known(a) != known(b));
        let oldest = pos(o, 0);
        let want = match reconcile([a, b], oldest) {
            Reconciled::ClampFirst { end, to } => Reconciled::ClampFirst { end: 1 - end, to },
            other => other,
        };
        prop_assert_eq!(reconcile([b, a], oldest), want);
    }
}
