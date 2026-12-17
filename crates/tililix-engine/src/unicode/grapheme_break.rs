//! The grapheme-break step: uucode's `computeGraphemeBreakNoControl` as a compile-time table.
//!
//! Control, CR and LF are class `Other` (the printer never feeds C0 here), so there is no
//! GB3 to GB5. The rule is written once as a `const fn`; the 18 x 18 x 6 table is built from
//! it at compile time, so the lookup is one array read.

use super::props::{props, Gb, Props};

/// What a regional-indicator pair or an emoji sequence has seen so far.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Base {
    #[default]
    Default,
    ExtendedPictographic,
    RegionalIndicator,
}

/// What the break step remembers between two scalars of one cluster. `default()` is the
/// state at the start of a cluster; nothing is kept across prints.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct BreakState {
    after_linker: bool,
    base: Base,
}

/// States the table has a row for.
const STATES: usize = 6;
/// Table side lengths, padded to powers of two so an index built from masked fields can
/// never leave the table (the compiler then drops the bounds check).
const STATE_SLOTS: usize = 8;
const CLASS_SLOTS: usize = 32;
/// Entries: every padded state against every pair of padded classes.
const TABLE_LEN: usize = STATE_SLOTS * CLASS_SLOTS * CLASS_SLOTS;
/// What `grapheme_break` answers if the index were ever out of range: break, start state.
const FALLBACK_ENTRY: u8 = 1;

impl BreakState {
    /// Every state, reachable or not, in table-index order (`base * 2 + after_linker`).
    /// The sixth (regional-indicator base with `after_linker`) can never occur; the table
    /// still has a row for it.
    pub const ALL: [BreakState; STATES] = [
        BreakState {
            after_linker: false,
            base: Base::Default,
        },
        BreakState {
            after_linker: true,
            base: Base::Default,
        },
        BreakState {
            after_linker: false,
            base: Base::ExtendedPictographic,
        },
        BreakState {
            after_linker: true,
            base: Base::ExtendedPictographic,
        },
        BreakState {
            after_linker: false,
            base: Base::RegionalIndicator,
        },
        BreakState {
            after_linker: true,
            base: Base::RegionalIndicator,
        },
    ];

    /// Position in [`BreakState::ALL`].
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "base is 0..=2 and after_linker 0..=1, the result is at most 5"
    )]
    const fn index(self) -> usize {
        (self.base as usize) * 2 + self.after_linker as usize
    }
}

impl Gb {
    /// Every class, in declaration order: `ALL[i] as usize == i`.
    pub const ALL: [Gb; Gb::COUNT] = [
        Gb::Other,
        Gb::Prepend,
        Gb::RegionalIndicator,
        Gb::SpacingMark,
        Gb::L,
        Gb::V,
        Gb::T,
        Gb::LV,
        Gb::LVT,
        Gb::Zwj,
        Gb::Zwnj,
        Gb::ExtendedPictographic,
        Gb::EmojiModifierBase,
        Gb::EmojiModifier,
        Gb::IndicConjunctBreakExtend,
        Gb::IndicConjunctBreakLinkerExtend,
        Gb::IndicConjunctBreakLinkerOther,
        Gb::IndicConjunctBreakConsonant,
    ];
}

const fn is_incb_extend(gb: Gb) -> bool {
    matches!(gb, Gb::IndicConjunctBreakExtend | Gb::Zwj)
}

const fn is_linker(gb: Gb) -> bool {
    matches!(
        gb,
        Gb::IndicConjunctBreakLinkerExtend | Gb::IndicConjunctBreakLinkerOther
    )
}

/// uucode's `isExtendNoControl`: ZWNJ and the two InCB Extend classes. A modifier is not
/// an Extend here.
const fn is_extend(gb: Gb) -> bool {
    matches!(
        gb,
        Gb::Zwnj | Gb::IndicConjunctBreakExtend | Gb::IndicConjunctBreakLinkerExtend
    )
}

const fn is_pictographic(gb: Gb) -> bool {
    matches!(gb, Gb::ExtendedPictographic | Gb::EmojiModifierBase)
}

const fn is_zwj(gb: Gb) -> bool {
    matches!(gb, Gb::Zwj)
}

const fn is_regional(gb: Gb) -> bool {
    matches!(gb, Gb::RegionalIndicator)
}

/// Classes that keep an emoji sequence alive between two scalars.
const fn keeps_emoji_sequence(gb: Gb) -> bool {
    matches!(
        gb,
        Gb::IndicConjunctBreakExtend
            | Gb::IndicConjunctBreakLinkerExtend
            | Gb::Zwnj
            | Gb::Zwj
            | Gb::ExtendedPictographic
            | Gb::EmojiModifierBase
            | Gb::EmojiModifier
    )
}

/// Whether there is a break between `gb1` and `gb2`, and the state afterwards.
/// GB6, GB7, GB8, GB9, GB9a, GB9b, GB9c (Unicode 18: no consonant needed before the
/// linker), GB11 (emoji ZWJ and modifier sequences), GB12 and GB13.
const fn rule(gb1: Gb, gb2: Gb, mut state: BreakState) -> (bool, BreakState) {
    // Whether the flag is set afterwards depends only on the two classes and the old flag.
    let after_linker = is_linker(gb1) || (state.after_linker && is_incb_extend(gb1));
    state.after_linker = after_linker && is_incb_extend(gb2);

    state.base = match state.base {
        Base::RegionalIndicator if !(is_regional(gb1) && is_regional(gb2)) => Base::Default,
        Base::ExtendedPictographic if !(keeps_emoji_sequence(gb1) && keeps_emoji_sequence(gb2)) => {
            Base::Default
        }
        base => base,
    };

    // GB6: L x (L | V | LV | LVT)
    if matches!(gb1, Gb::L) && matches!(gb2, Gb::L | Gb::V | Gb::LV | Gb::LVT) {
        return (false, state);
    }
    // GB7: (LV | V) x (V | T)
    if matches!(gb1, Gb::LV | Gb::V) && matches!(gb2, Gb::V | Gb::T) {
        return (false, state);
    }
    // GB8: (LVT | T) x T
    if matches!(gb1, Gb::LVT | Gb::T) && matches!(gb2, Gb::T) {
        return (false, state);
    }
    // GB9a: x SpacingMark, GB9b: Prepend x
    if matches!(gb2, Gb::SpacingMark) || matches!(gb1, Gb::Prepend) {
        return (false, state);
    }
    // GB9c: Linker Extend* x Consonant
    if after_linker && matches!(gb2, Gb::IndicConjunctBreakConsonant) {
        state.base = Base::Default;
        return (false, state);
    }
    // GB11: emoji ZWJ sequences and emoji modifier sequences
    if is_pictographic(gb1) {
        if is_extend(gb2) || is_zwj(gb2) {
            state.base = Base::ExtendedPictographic;
            return (false, state);
        }
        if matches!(gb1, Gb::EmojiModifierBase) && matches!(gb2, Gb::EmojiModifier) {
            state.base = Base::ExtendedPictographic;
            return (false, state);
        }
    } else if matches!(state.base, Base::ExtendedPictographic) {
        if (is_extend(gb1) || matches!(gb1, Gb::EmojiModifier)) && (is_extend(gb2) || is_zwj(gb2)) {
            return (false, state);
        } else if is_zwj(gb1) && is_pictographic(gb2) {
            state.base = Base::Default;
            return (false, state);
        }
        state.base = Base::Default;
    }
    // GB12 and GB13: regional indicators pair up
    if is_regional(gb1) && is_regional(gb2) {
        return match state.base {
            Base::Default => {
                state.base = Base::RegionalIndicator;
                (false, state)
            }
            _ => {
                state.base = Base::Default;
                (true, state)
            }
        };
    }
    // GB9: x (Extend | ZWJ); GB999: break everywhere else
    (!(is_extend(gb2) || is_zwj(gb2)), state)
}

/// Index of the entry for a state and a pair of class numbers; each field is masked, so the
/// result is always below `TABLE_LEN`.
const fn slot(state: usize, gb1: usize, gb2: usize) -> usize {
    ((state & (STATE_SLOTS - 1)) << 10)
        | ((gb1 & (CLASS_SLOTS - 1)) << 5)
        | (gb2 & (CLASS_SLOTS - 1))
}

/// Every entry: bit 0 is "break", the bits above are the next state's index.
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "constant evaluation: an out-of-range index or an overflow is a compile error"
)]
const fn build_table() -> [u8; TABLE_LEN] {
    // Padding entries (a state or class that does not exist) answer the fallback.
    let mut table = [FALLBACK_ENTRY; TABLE_LEN];
    let mut state = 0;
    while state < STATES {
        let mut gb1 = 0;
        while gb1 < Gb::COUNT {
            let mut gb2 = 0;
            while gb2 < Gb::COUNT {
                let (is_break, next) = rule(Gb::ALL[gb1], Gb::ALL[gb2], BreakState::ALL[state]);
                table[slot(state, gb1, gb2)] = ((next.index() as u8) << 1) | is_break as u8;
                gb2 += 1;
            }
            gb1 += 1;
        }
        state += 1;
    }
    table
}

static TABLE: [u8; TABLE_LEN] = build_table();

/// Size of the break table, for the size budget test.
#[cfg(test)]
pub(crate) const TABLE_BYTES: usize = std::mem::size_of::<[u8; TABLE_LEN]>();

/// Whether there is a grapheme break between a scalar of class `gb1` and the next of class
/// `gb2`, advancing `state`. Call it in sequence with one state per cluster; it expects no
/// C0 controls (they are class `Other`). The Latin-1 gate of the printer is not applied
/// here: see [`ClusterScan::push`](super::ClusterScan::push).
pub fn grapheme_break(gb1: Gb, gb2: Gb, state: &mut BreakState) -> bool {
    let entry = entry(state.index() as u8, gb1 as usize, gb2 as usize);
    *state = BreakState::ALL
        .get(usize::from(entry >> 1))
        .copied()
        .unwrap_or_default();
    entry & 1 == 1
}

/// The table entry for a state number and two raw class numbers (as `Props::gb_bits`
/// reads them): bit 0 is "break", the bits above are the next state number. The start state
/// is 0.
#[inline]
#[allow(
    clippy::indexing_slicing,
    reason = "`slot` masks every field, so the index is below TABLE_LEN"
)]
pub(super) fn entry(state: u8, gb1: usize, gb2: usize) -> u8 {
    TABLE[slot(usize::from(state), gb1, gb2)]
}

/// What a scalar that continues a cluster does to the cluster's width.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WidthEffect {
    /// Do not store the scalar; the previous scalar and the break state stay as they were.
    Ignore,
    /// Store the scalar; the width stays.
    NoChange,
    /// Store the scalar; the cluster takes two cells.
    Wide,
    /// Store the scalar; the cluster takes one cell.
    Narrow,
}

/// The effect of appending `cp` after `prev` in one cluster. Valid only after
/// [`grapheme_break`] said there is no break between them. `U+FE0F` and `U+FE0E` act only on
/// a base that has a variation sequence; any other scalar widens the cluster unless it is
/// zero-width inside one.
pub fn width_effect(prev: u32, cp: u32) -> WidthEffect {
    effect(props(prev), cp, props(cp))
}

/// [`width_effect`] with both lookups done by the caller.
#[inline]
pub(super) fn effect(prev: Props, cp: u32, cp_props: Props) -> WidthEffect {
    match cp {
        0xFE0E | 0xFE0F if !prev.emoji_vs_base() => WidthEffect::Ignore,
        0xFE0F => WidthEffect::Wide,
        0xFE0E => WidthEffect::Narrow,
        _ if cp_props.zero_in_grapheme() => WidthEffect::NoChange,
        _ => WidthEffect::Wide,
    }
}
